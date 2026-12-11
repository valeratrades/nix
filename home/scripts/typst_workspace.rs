#!/home/v/nix/home/scripts/nix-run-cached
---cargo

[package]
edition = "2024"

[dependencies]
miette = { version = "7", features = ["fancy"] }
serde_json = "1.0"
---

//! Builds the sway layout for a typst writing session out of a `.typst_workspace.nix`
//! sitting in the current directory (an undotted `typst_workspace.nix` gets renamed to it):
//!
//! ```text
//! workspace (splith)
//! ├── T  nvim -p <srcs>, Watch on each .typ    60%
//! └── C0 splitv                                      40%
//!     ├── C1 tabbed  ← docs[0..n]                    50%
//!     │   └── (grouped docs) tabbed per group
//!     └── P  tabbed  ← typst-out viewer per .typ src 50%
//! ```
//!
//! Either section may be omitted: the other then takes C0's full height, and T and C0 split 50/50.
//! Without srcs T stays the shell it was.
//!
//! `srcs.focus` / `docs.focus` (0-based, as nix's `elemAt`) pick the tab each lands on;
//! sectioned docs carry a `focus` per section, the first in `docs.order` landing on top.
//!
//! Every step anchors on a leaf con_id, never on a container: `move to mark` inserts
//! as a sibling of the marked container, and on a container the insert-as-child vs
//! insert-as-sibling choice would not be ours to make.
//!
//! Nothing in the sequence reads the focused container, so switching workspaces
//! while it runs cannot misplace anything.

use std::{
	collections::HashSet,
	io::{BufRead, BufReader},
	os::unix::process::CommandExt,
	path::{Path, PathBuf},
	process::{Child, Command, Stdio},
	sync::mpsc,
	time::{Duration, Instant},
};

use miette::{Result, miette};
use serde_json::Value;

const CONFIG: &str = ".typst_workspace.nix";
const MARK: &str = "_typst_workspace";

/// ponytail: hardcoded split ratios, add config knobs when one is actually wanted
const DOCS_WIDTH_PPT: u32 = 40;
const LONE_WIDTH_PPT: u32 = 50;

const KILL_TIMEOUT: Duration = Duration::from_secs(5);
const SPAWN_TIMEOUT: Duration = Duration::from_secs(15);
/// A doc that does not compile means no viewer ever arrives.
const PLACE_TIMEOUT: Duration = Duration::from_secs(120);

const EXAMPLE: &str = r#"{
  # either of srcs / docs may be omitted, not both
  srcs = [ ./main.typ ./appendix.typ ]; # shorthand for `srcs.files`
  docs = {
    files = [ ../refs/stoch_1.pdf /abs/path/other.pdf ];
    focus = 1;  # 0-based; omitted means the first
  };
  # or, one nested tab per section:
  # docs = {
  #   tds = [ ./td1.pdf ./td2.pdf ];
  #   course = { files = [ ./cm.pdf ./chap3.pdf ]; focus = 1; };
  #   order = [ "course" "tds" ];  # names every section, first on top; omitted means by name
  # };
}"#;

struct Scope {
	files: Vec<PathBuf>,
	focus: usize,
}

fn main() -> Result<()> {
	let args: Vec<String> = std::env::args().skip(1).collect();
	match args.as_slice() {
		[] => build(None),
		[flag, ws] if flag == "--tab" => build(Some(ws)),
		[flag, t, ws, sel, slots @ ..] if flag == "--_place" => place(id_arg(t)?, ws, id_arg(sel)?, slots),
		_ => Err(miette!("typst_workspace takes no arguments but `--tab <workspace>`, which builds in a new top-level tab there")),
	}
}

fn id_arg(s: &str) -> Result<i64> { s.parse().map_err(|e| miette!("`{s}` is not a con_id: {e}")) }

// --- swaymsg -----------------------------------------------------------------

fn swaymsg(args: &[&str]) -> Result<Vec<u8>> {
	let out = Command::new("swaymsg").args(args).output().map_err(|e| miette!("failed to run swaymsg: {e}"))?;
	if !out.status.success() {
		return Err(miette!(
			help = String::from_utf8_lossy(&out.stderr).trim().to_owned(),
			"`swaymsg {}` failed",
			args.join(" ")
		));
	}
	Ok(out.stdout)
}

fn cmd(c: &str) -> Result<()> {
	let reply: Value = serde_json::from_slice(&swaymsg(&[c])?).map_err(|e| miette!("swaymsg reply is not JSON: {e}"))?;
	let results = reply.as_array().ok_or_else(|| miette!("swaymsg reply is not an array: {reply}"))?;
	for r in results {
		if r["success"] != true {
			return Err(miette!("sway rejected `{c}`: {}", r["error"]));
		}
	}
	Ok(())
}

fn tree() -> Result<Value> {
	serde_json::from_slice(&swaymsg(&["-t", "get_tree"])?).map_err(|e| miette!("get_tree is not JSON: {e}"))
}

fn children(n: &Value) -> Vec<&Value> {
	["nodes", "floating_nodes"].iter().filter_map(|k| n[*k].as_array()).flatten().collect()
}

// --- window watch ------------------------------------------------------------

enum Event {
	Subscribed,
	Window { id: i64, pid: i64, name: String, new: bool },
}

/// A live `window` + `tick` subscription. `tick` is subscribed only for its
/// `"first": true` event, which sway emits on subscribe and which is the only
/// signal that the subscription is up — every spawn below races it.
struct Watch {
	proc: Child,
	rx: mpsc::Receiver<Event>,
}

impl Watch {
	fn start() -> Result<Self> {
		let mut proc = Command::new("swaymsg")
			.args(["-t", "subscribe", "-m", r#"["window","tick"]"#])
			.stdout(Stdio::piped())
			.stderr(Stdio::null())
			.spawn()
			.map_err(|e| miette!("failed to run swaymsg: {e}"))?;
		let out = proc.stdout.take().expect("piped just above");
		let (tx, rx) = mpsc::channel();
		std::thread::spawn(move || {
			for line in BufReader::new(out).lines().map_while(std::io::Result::ok) {
				let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
				let ev = if v["change"] == "new" || v["change"] == "title" {
					let (Some(id), Some(pid)) = (v["container"]["id"].as_i64(), v["container"]["pid"].as_i64()) else { continue };
					let name = v["container"]["name"].as_str().unwrap_or_default().to_owned(); // untitled yet; a `title` event follows
					Event::Window { id, pid, name, new: v["change"] == "new" }
				} else if v.get("first").is_some() {
					Event::Subscribed
				} else {
					continue;
				};
				if tx.send(ev).is_err() {
					break;
				}
			}
		});
		let watch = Self { proc, rx };
		loop {
			match watch.rx.recv_timeout(Duration::from_secs(5)) {
				Ok(Event::Subscribed) => return Ok(watch),
				Ok(Event::Window { .. }) => continue,
				Err(_) => return Err(miette!("`swaymsg -t subscribe` never acknowledged")),
			}
		}
	}

	/// Launches via `swaymsg exec` so sway owns the process: spawning it ourselves
	/// would leave it parented to the nvim we are about to exec into, holding that
	/// terminal's stdio and its controlling tty.
	///
	/// sway drops a new window wherever focus happens to be, so the window is placed
	/// afterwards by `move to mark` rather than by focusing `anchor` beforehand — a
	/// workspace switch mid-run then costs a flicker instead of the whole layout.
	///
	/// The window is told apart by pid: any app mapping meanwhile (a browser at boot) would otherwise be taken for it.
	fn open(&self, anchor: i64, target: &str) -> Result<i64> {
		mark(anchor)?;
		let pid_file = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| miette!("XDG_RUNTIME_DIR is unset"))?).join(format!("typst_workspace.{}.pid", std::process::id()));
		match std::fs::remove_file(&pid_file) {
			Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(miette!("cannot clear {}: {e}", pid_file.display())),
			_ => {}
		}
		// sway runs it under `sh -c`, whose pid the `exec` hands to the window; sway unescapes `$$$$` to `$$`, and `;` would end its command
		cmd(&format!("exec echo $$$$ >{} && exec {target}", sh_quote(&pid_file)))?;
		let deadline = Instant::now() + SPAWN_TIMEOUT;
		let id = loop {
			match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
				// unreadable: our sh has not run yet, so the window is someone else's
				Ok(Event::Window { id, pid, new: true, .. }) if std::fs::read_to_string(&pid_file).is_ok_and(|s| s.trim() == pid.to_string()) => break id,
				Ok(_) => continue,
				Err(_) => return Err(miette!("no window appeared for `{target}` within {}s", SPAWN_TIMEOUT.as_secs())),
			}
		};
		std::fs::remove_file(&pid_file).map_err(|e| miette!("cannot remove {}: {e}", pid_file.display()))?;
		cmd(&format!("[con_id={id}] move container to mark {MARK}"))?;
		Ok(id)
	}
}

fn mark(id: i64) -> Result<()> {
	cmd(&format!("unmark {MARK}"))?;
	cmd(&format!("[con_id={id}] mark --add {MARK}"))
}

fn workspace<'a>(n: &'a Value, name: &str) -> Option<&'a Value> {
	if n["type"] == "workspace" && n["name"] == name {
		return Some(n);
	}
	children(n).into_iter().find_map(|c| workspace(c, name))
}

/// Moves `term` onto workspace `name` as a new top-level tab, first wrapping what is there into a tab.
fn new_tab(term: i64, name: &str) -> Result<()> {
	let to_ws = format!("[con_id={term}] move container to workspace \"{}\"", name.replace('"', "\\\""));
	for _ in 0..3 {
		let root = tree()?;
		let Some(ws) = workspace(&root, name) else { return cmd(&to_ws) };
		let mut node = ws;
		loop {
			let at_ws = node["type"] == "workspace";
			if node["layout"] == "tabbed" || node["layout"] == "stacked" {
				if at_ws {
					return cmd(&to_ws);
				}
				mark(node["id"].as_i64().expect("sway gives every con an id"))?;
				cmd(&format!("[con_id={term}] move container to mark {MARK}"))?;
				return cmd(&format!("unmark {MARK}"));
			}
			let kids: Vec<&Value> = node["nodes"].as_array().expect("sway gives every node a nodes list").iter().filter(|k| k["id"] != term).collect();
			match kids.as_slice() {
				[] if at_ws => return cmd(&to_ws),
				[only] => node = only,
				// `layout` on a workspace's child wraps all its children into a new con of that layout, so `tabbed` would tab each apart
				[first, ..] if at_ws => {
					let layout = node["layout"].as_str().expect("sway gives every node a layout");
					let flipped = if layout == "splith" { "splitv" } else { "splith" };
					cmd(&format!("[con_id={}] layout {flipped}", first["id"]))?;
					cmd(&format!("[con_id={}] layout {layout}", first["id"]))?;
					break;
				}
				_ => {
					cmd(&format!("[con_id={}] layout tabbed", node["id"]))?; // sets the parent's, or on a workspace's lone child wraps it
					break;
				}
			}
		}
	}
	Err(miette!("workspace `{name}` grew no top-level tabs to join"))
}

fn focused_workspace() -> Result<String> {
	let v: Value = serde_json::from_slice(&swaymsg(&["-t", "get_workspaces"])?)
		.map_err(|e| miette!("get_workspaces is not JSON: {e}"))?;
	v.as_array()
		.ok_or_else(|| miette!("get_workspaces is not an array"))?
		.iter()
		.find(|w| w["focused"] == true)
		.and_then(|w| w["name"].as_str())
		.map(str::to_owned)
		.ok_or_else(|| miette!("no focused workspace"))
}

impl Drop for Watch {
	fn drop(&mut self) {
		let _ = self.proc.kill(); // already-exited swaymsg is not a failure worth reporting
	}
}

fn sh_quote(p: &Path) -> String { format!("'{}'", p.to_string_lossy().replace('\'', r"'\''")) }

fn xdg_dir(var: &str, fallback: &str) -> Result<PathBuf> {
	if let Some(v) = std::env::var_os(var) {
		return Ok(PathBuf::from(v));
	}
	let home = std::env::var_os("HOME").ok_or_else(|| miette!("neither {var} nor HOME is set"))?;
	Ok(PathBuf::from(home).join(fallback))
}

/// zathura takes no per-invocation `set`, so the only way to read the refs on white
/// while keeping the real keymap is a config dir that includes it and flips recolor back.
fn zathura_light_dir() -> Result<PathBuf> {
	let rc = xdg_dir("XDG_CONFIG_HOME", ".config")?.join("zathura/zathurarc");
	let dir = xdg_dir("XDG_CACHE_HOME", ".cache")?.join("typst_workspace/zathura-light");
	std::fs::create_dir_all(&dir).map_err(|e| miette!("cannot create {}: {e}", dir.display()))?;
	let contents = format!("include {}\nset recolor false\n", rc.display());
	std::fs::write(dir.join("zathurarc"), contents).map_err(|e| miette!("cannot write {}/zathurarc: {e}", dir.display()))?;
	Ok(dir)
}

// --- locating the terminal we were launched from -----------------------------

fn add_ancestor_pids(mut pid: i64, pids: &mut HashSet<i64>) -> Result<()> {
	while pid > 1 {
		pids.insert(pid);
		let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|e| miette!("/proc/{pid}/stat: {e}"))?;
		let tail = stat.rsplit_once(')').ok_or_else(|| miette!("/proc/{pid}/stat: no comm field"))?.1;
		pid = tail.split_whitespace().nth(1).and_then(|s| s.parse().ok())
			.ok_or_else(|| miette!("/proc/{pid}/stat: no ppid field"))?;
	}
	Ok(())
}

fn ancestor_pids() -> Result<HashSet<i64>> {
	let mut pids = HashSet::new();
	add_ancestor_pids(i64::from(std::process::id()), &mut pids)?;
	if let Some(pane) = std::env::var_os("TMUX_PANE") {
		let pane = pane.to_string_lossy();
		let output = Command::new("tmux")
			.args(["display-message", "-p", "-t", &pane, "#{client_pid}"])
			.output()
			.map_err(|e| miette!("failed to identify the invoking terminal: {e}"))?;
		if output.status.success() {
			let pid = String::from_utf8_lossy(&output.stdout).trim().parse()
			.map_err(|e| miette!("tmux returned an invalid terminal pid: {e}"))?;
			add_ancestor_pids(pid, &mut pids)?;
		}
	}
	Ok(pids)
}

fn locate<'a>(node: &'a Value, ws: Option<&'a Value>, pids: &HashSet<i64>) -> Option<(i64, &'a Value)> {
	let ws = if node["type"] == "workspace" { Some(node) } else { ws };
	if node["pid"].as_i64().is_some_and(|pid| pids.contains(&pid)) {
		return Some((node["id"].as_i64()?, ws?));
	}
	children(node).into_iter().find_map(|c| locate(c, ws, pids))
}

/// The tab holding `term`, when the workspace's top level (past single-child wrappers) is tabbed or stacked;
/// the other tabs and floating windows are then not ours to clear.
fn own_tab(ws: &Value, term: i64) -> Option<&Value> {
	let mut node = ws;
	loop {
		let kids = node["nodes"].as_array().expect("sway gives every node a nodes list");
		if node["layout"] == "tabbed" || node["layout"] == "stacked" {
			return Some(kids.iter().find(|k| {
				let mut ids = Vec::new();
				leaf_ids(k, &mut ids);
				ids.contains(&term)
			}).expect("term was located under this workspace"));
		}
		match kids.as_slice() {
			[only] => node = only,
			_ => return None,
		}
	}
}

fn leaf_ids(node: &Value, out: &mut Vec<i64>) {
	let kids = children(node);
	if kids.is_empty() {
		if node["type"] == "con" || node["type"] == "floating_con" {
			out.push(node["id"].as_i64().expect("sway gives every con an id"));
		}
		return;
	}
	for k in kids {
		leaf_ids(k, out);
	}
}

/// `save_sessions` records a tmux session's typst_workspace for `restore_sessions` to rebuild it with the session, so a session holds at most one.
fn one_per_session(pane: &std::ffi::OsStr) -> Result<()> {
	let out = Command::new("tmux").args(["list-panes", "-s", "-F", "#{pane_id}", "-t"]).arg(pane).output().map_err(|e| miette!("failed to run tmux: {e}"))?;
	if !out.status.success() {
		return Err(miette!(help = String::from_utf8_lossy(&out.stderr).trim().to_owned(), "cannot list the panes of our tmux session"));
	}
	let ours: Vec<&[u8]> = out.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty()).collect();
	for d in std::fs::read_dir("/proc").map_err(|e| miette!("/proc: {e}"))? {
		let Ok(pid) = d.map_err(|e| miette!("/proc: {e}"))?.file_name().to_string_lossy().parse::<u64>() else { continue }; // not a process
		let read = |f: &str| match std::fs::read(format!("/proc/{pid}/{f}")) {
			Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None), // exited since listed
			r => r.map(Some).map_err(|e| miette!("/proc/{pid}/{f}: {e}")),
		};
		let watch = b"typst#Watch()";
		let Some(c) = read("cmdline")? else { continue };
		if c.split(|&b| b == 0).next() != Some(b"fish") || !c.windows(watch.len()).any(|w| w == watch) {
			continue;
		}
		let Some(environ) = read("environ")? else { continue };
		if environ.split(|&b| b == 0).filter_map(|kv| kv.strip_prefix(b"TMUX_PANE=")).any(|p| ours.contains(&p)) {
			let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).map_or_else(|e| format!("? ({e})"), |p| p.display().to_string()); // only feeds the message
			return Err(miette!("this tmux session already runs a typst_workspace, in {cwd}; one per session"));
		}
	}
	Ok(())
}

// --- config ------------------------------------------------------------------

/// docs come back as sections in display order; the flat form is a single section
fn read_config(cwd: &Path) -> Result<(Option<Scope>, Vec<Scope>)> {
	let path = cwd.join(CONFIG);
	let undotted = cwd.join(&CONFIG[1..]);
	if undotted.is_file() {
		if path.exists() {
			return Err(miette!("both {CONFIG} and {} in {}; keep one", &CONFIG[1..], cwd.display()));
		}
		std::fs::rename(&undotted, &path).map_err(|e| miette!("cannot rename {} to {CONFIG}: {e}", undotted.display()))?;
		eprintln!("renamed {} to {CONFIG}", &CONFIG[1..]);
	}
	if !path.is_file() {
		return Err(miette!(help = EXAMPLE, "no {CONFIG} in {}", cwd.display()));
	}

	let out = Command::new("nix")
		.args(["eval", "--json", "--file"])
		.arg(&path)
		// `toString` of a path literal is its absolute path, no store copy
		.args(["--apply", "let scope = s: if builtins.isList s then { files = map toString s; } else s // { files = map toString s.files; }; in builtins.mapAttrs (k: s: if k == \"docs\" && builtins.isAttrs s && !(s ? files) then builtins.mapAttrs (n: g: if n == \"order\" then g else scope g) s else scope s)"])
		.output()
		.map_err(|e| miette!("failed to run nix: {e}"))?;
	if !out.status.success() {
		return Err(miette!(help = String::from_utf8_lossy(&out.stderr).trim().to_owned(), "`nix eval` on {CONFIG} failed"));
	}

	let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| miette!("`nix eval` output is not JSON: {e}"))?;
	let obj = v.as_object().ok_or_else(|| miette!(help = EXAMPLE, "{CONFIG} must evaluate to an attrset, got {v}"))?;
	if let Some(k) = obj.keys().find(|k| *k != "srcs" && *k != "docs") {
		return Err(miette!(help = EXAMPLE, "unknown key `{k}` in {CONFIG}"));
	}

	let scope = |key: &str, v: &Value| -> Result<Scope> {
		let scope = v.as_object().ok_or_else(|| miette!(help = EXAMPLE, "{CONFIG}: `{key}` = {v} is not a list or an attrset"))?;
		if let Some(k) = scope.keys().find(|k| *k != "files" && *k != "focus") {
			return Err(miette!(help = EXAMPLE, "unknown key `{key}.{k}` in {CONFIG}"));
		}
		let files = scope["files"]
			.as_array()
			.ok_or_else(|| miette!(help = EXAMPLE, "{CONFIG}: `{key}.files` is not a list"))?
			.iter()
			.map(|d| d.as_str().map(|s| cwd.join(s)).ok_or_else(|| miette!("{CONFIG}: {key} entry {d} is not a string")))
			.collect::<Result<Vec<_>>>()?;
		if files.is_empty() {
			return Err(miette!(help = EXAMPLE, "{CONFIG}: `{key}` is empty"));
		}
		let focus = match scope.get("focus") {
			None => 0,
			Some(v) => v
				.as_u64()
				.and_then(|i| usize::try_from(i).ok())
				.filter(|i| *i < files.len())
				.ok_or_else(|| miette!("{CONFIG}: `{key}.focus` = {v} is not an index into its {} files", files.len()))?,
		};
		Ok(Scope { files, focus })
	};
	let srcs = obj.get("srcs").map(|v| scope("srcs", v)).transpose()?;
	let docs = match obj.get("docs") {
		None => Vec::new(),
		Some(Value::Object(d)) if !d.contains_key("files") => {
			let names: Vec<&str> = d.keys().map(String::as_str).filter(|k| *k != "order").collect();
			if names.is_empty() {
				return Err(miette!(help = EXAMPLE, "{CONFIG}: `docs` has no sections"));
			}
			let order: Vec<&str> = match d.get("order") {
				None => names.clone(),
				Some(v) => v
					.as_array()
					.and_then(|o| o.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
					.filter(|o| o.len() == names.len() && names.iter().all(|n| o.contains(n)))
					.ok_or_else(|| miette!("{CONFIG}: `docs.order` = {v} must name each of the sections {names:?} once"))?,
			};
			order.into_iter().map(|g| scope(&format!("docs.{g}"), &d[g])).collect::<Result<Vec<_>>>()?
		}
		Some(d) => vec![scope("docs", d)?],
	};
	if srcs.is_none() && docs.is_empty() {
		return Err(miette!(help = EXAMPLE, "{CONFIG}: neither `srcs` nor `docs` is given"));
	}

	let src_files = srcs.iter().flat_map(|s| &s.files);
	if srcs.is_some() && !src_files.clone().any(|s| is_typ(s)) {
		return Err(miette!(help = EXAMPLE, "{CONFIG}: no `.typ` among srcs"));
	}

	let missing: Vec<String> = src_files
		.chain(docs.iter().flat_map(|g| &g.files))
		.filter(|p| !p.exists())
		.map(|p| p.display().to_string())
		.collect();
	if !missing.is_empty() {
		return Err(miette!("{CONFIG} points at files that do not exist:\n{}", missing.join("\n")));
	}

	Ok((srcs, docs))
}

fn is_typ(p: &Path) -> bool {
	p.extension().is_some_and(|e| e == "typ")
}

// --- build -------------------------------------------------------------------

fn build(tab: Option<&str>) -> Result<()> {
	if std::env::var_os("SWAYSOCK").is_none() {
		return Err(miette!("SWAYSOCK is unset — typst_workspace drives sway over its IPC socket"));
	}
	let cwd = std::env::current_dir().map_err(|e| miette!("cannot read cwd: {e}"))?;
	let (srcs, docs) = read_config(&cwd)?;
	if let Some(pane) = std::env::var_os("TMUX_PANE") {
		one_per_session(&pane)?;
	}

	// two runs' window watches would take each other's windows; the `--_place` child inherits it as stdin, holding it until the viewers are in
	let lock_path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| miette!("XDG_RUNTIME_DIR is unset"))?).join("typst_workspace.lock");
	let lock = std::fs::File::create(&lock_path).map_err(|e| miette!("cannot open {}: {e}", lock_path.display()))?;
	if let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
		eprintln!("waiting for another typst_workspace to place its windows…");
		lock.lock().map_err(|e| miette!("cannot lock {}: {e}", lock_path.display()))?;
	}

	let pids = ancestor_pids()?;
	let no_term = || miette!("none of our parent processes owns a sway window");
	if let Some(name) = tab {
		new_tab(locate(&tree()?, None, &pids).ok_or_else(no_term)?.0, name)?;
	}
	let root = tree()?;
	let (term, ws) = locate(&root, None, &pids).ok_or_else(no_term)?;
	let ws_name = ws["name"].as_str().unwrap_or("?").to_owned();
	if let Some(pane) = std::env::var_os("TMUX_PANE") {
		// where `save_sessions` records it; `sway_mv` keeps it current
		let out = Command::new("tmux").args(["set-option", "-t"]).arg(pane).args(["@typst_workspace", &ws_name]).output().map_err(|e| miette!("failed to run tmux: {e}"))?;
		if !out.status.success() {
			return Err(miette!(help = String::from_utf8_lossy(&out.stderr).trim().to_owned(), "cannot record the workspace on our tmux session"));
		}
	}

	let own = own_tab(ws, term);
	let mut others = Vec::new();
	leaf_ids(own.unwrap_or(ws), &mut others);
	others.retain(|id| *id != term);
	if let Some(name) = tab
		&& (ws_name != name || !others.is_empty())
	{
		return Err(miette!("the terminal did not end up in a tab of its own on `{name}` (it is on `{ws_name}` beside {others:?}), so nothing was cleared"));
	}
	for id in &others {
		cmd(&format!("[con_id={id}] kill"))?;
	}
	// `kill` only asks; laying out next to a window that is still closing would nest into its container
	let deadline = Instant::now() + KILL_TIMEOUT;
	loop {
		let mut alive = Vec::new();
		leaf_ids(&tree()?, &mut alive);
		alive.retain(|id| others.contains(id));
		if alive.is_empty() {
			break;
		}
		if Instant::now() > deadline {
			return Err(miette!("windows {alive:?} on `{ws_name}` ignored `kill` for {}s", KILL_TIMEOUT.as_secs()));
		}
		std::thread::sleep(Duration::from_millis(50));
	}

	let watch = Watch::start()?;

	// normalises a workspace left in splitv by whatever was there before; inside a tab, `layout` on a term
	// that is the tab itself would untab its parent, while `splith` wraps it instead
	let split = if own.is_some() { "splith" } else { "layout splith" };
	cmd(&format!("[con_id={term}] {split}"))?;

	let light = zathura_light_dir()?;
	let doc_cmd = |d: &Path| format!("zathura -c {} {}", sh_quote(&light), sh_quote(d));

	let c0 = watch.open(term, &docs.first().map_or_else(|| "zathura".to_owned(), |g| doc_cmd(&g.files[0])))?;
	let width = if srcs.is_some() && !docs.is_empty() { DOCS_WIDTH_PPT } else { LONE_WIDTH_PPT };
	cmd(&format!("[con_id={c0}] resize set width {width} ppt"))?;

	// Typst viewers are spawned by `typst watch --open` from inside nvim, seconds
	// after we are gone, and land next to whatever has focus then. A throwaway window
	// holds each slot; `--_place` swaps them out. sway 1.11 has no `append_layout`, so a
	// declarative layout with swallow criteria is not on the table.
	let srcs = match srcs {
		None => None,
		Some(s) if docs.is_empty() => Some((s, c0)),
		Some(s) => {
			cmd(&format!("[con_id={c0}] splitv"))?;
			Some((s, watch.open(c0, "zathura")?))
		}
	};

	let tab = |first: i64, rest: Vec<String>| -> Result<Vec<i64>> {
		let mut ids = vec![first];
		if rest.is_empty() {
			return Ok(ids);
		}
		cmd(&format!("[con_id={first}] splith"))?;
		for target in rest {
			ids.push(watch.open(*ids.last().expect("seeded with first"), &target)?);
		}
		cmd(&format!("[con_id={first}] layout tabbed"))?;
		Ok(ids)
	};
	let rest = |s: &Scope| s.files[1..].iter().map(|d| doc_cmd(d)).collect();
	// heads first, so each section's tabbed con wraps a leaf already inside C1; a lone section's head needs no wrapper
	let heads = tab(c0, docs.iter().skip(1).map(|g| doc_cmd(&g.files[0])).collect())?;
	let mut picks = Vec::new();
	for (head, g) in heads.into_iter().zip(&docs) {
		picks.push(tab(head, rest(g))?[g.focus]);
	}
	let srcs = srcs
		.map(|(s, p0)| -> Result<_> {
			let typs = s.files.iter().filter(|f| is_typ(f)).count();
			let placeholders = tab(p0, vec!["zathura".to_owned(); typs - 1])?;
			// a non-.typ focus has no viewer of its own; the next .typ's (else the last) stands in
			let viewer = placeholders[s.files[..s.focus].iter().filter(|f| is_typ(f)).count().min(typs - 1)];
			Ok((s, placeholders, viewer))
		})
		.transpose()?;

	cmd(&format!("unmark {MARK}"))?;
	// focusing is the only way to pick a tab, and it would drag us onto a workspace the user left
	if focused_workspace()? == ws_name {
		for doc in picks.iter().rev() {
			cmd(&format!("[con_id={doc}] focus"))?;
		}
		if let Some((_, _, viewer)) = &srcs {
			cmd(&format!("[con_id={viewer}] focus"))?;
		}
		cmd(&format!("[con_id={term}] focus"))?;
	}
	drop(watch);

	let Some((srcs, placeholders, viewer)) = srcs else { return Ok(()) };
	let typs: Vec<&PathBuf> = srcs.files.iter().filter(|s| is_typ(s)).collect();
	let home = PathBuf::from(std::env::var_os("HOME").ok_or_else(|| miette!("HOME is unset"))?);
	let slots: Vec<String> = typs
		.iter()
		.zip(&placeholders)
		.map(|(s, p)| {
			let pdf = s.with_extension("pdf");
			let key = pdf.strip_prefix(&home).unwrap_or_else(|_| pdf.strip_prefix("/").expect("joined onto cwd")); // typst.vim's tmp output mirrors the path below $HOME, else the whole path
			format!("{}={p}", key.display())
		})
		.collect();
	let exe = std::env::current_exe().map_err(|e| miette!("cannot find own path: {e}"))?;
	Command::new(exe)
		.args(["--_place".to_owned(), term.to_string(), ws_name.clone(), viewer.to_string()])
		.args(slots)
		.stdin(lock)
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.process_group(0)
		.spawn()
		.map_err(|e| miette!("failed to spawn the placeholder swap: {e}"))?;

	// vim tabs count from 1; `call` rather than `:Watch`, which lacks -bar and would swallow the `|`
	let watches: String = srcs.files.iter().enumerate().filter(|(_, s)| is_typ(s)).map(|(i, _)| format!("noautocmd tabnext {} | call typst#Watch() | ", i + 1)).collect();
	let tab = srcs.focus + 1;
	let srcs = srcs.files.iter().map(|s| sh_quote(s)).collect::<Vec<_>>().join(" ");
	// lazier starts lazy.nvim after the first frame, so typst.vim isn't on rtp yet when `-c` runs
	let e = Command::new("fish").arg("-c").arg(format!(r#"e -p {srcs} -c "'autocmd User VeryLazy ++once {watches}tabnext {tab}'""#)).exec(); // `e` evals its args, eating one layer of quotes
	Err(miette!("exec fish: {e}"))
}

/// Viewers are told apart by title: zathura titles a window with its file's path, which ends in the
/// source's path below $HOME with `.pdf` for it, whether typst writes next to the source or (typst.vim's
/// `g:typst_output_to_tmp`) under /tmp/typst_out.
/// `selected` is the placeholder holding the slot whose tab should stay up; swaps reshuffle tab focus.
fn place(term: i64, ws_name: &str, mut selected: i64, slots: &[String]) -> Result<()> {
	let mut pending = slots
		.iter()
		.map(|s| {
			let (pdf, p) = s.rsplit_once('=').ok_or_else(|| miette!("`{s}` is not a <pdf>=<con_id> slot"))?;
			Ok((format!("/{pdf}"), id_arg(p)?))
		})
		.collect::<Result<Vec<_>>>()?;
	let watch = Watch::start()?;
	let deadline = Instant::now() + PLACE_TIMEOUT;
	while !pending.is_empty() {
		let Ok(ev) = watch.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else { break };
		let Event::Window { id: viewer, name, .. } = ev else { continue };
		// longest, so `/a/b/x.pdf` goes to the `a/b/x` src and not to a `b/x` one
		let Some((i, _)) = pending.iter().enumerate().filter(|(_, (pdf, _))| name.ends_with(pdf.as_str())).max_by_key(|(_, (pdf, _))| pdf.len()) else { continue };
		let (_, placeholder) = pending.swap_remove(i);
		cmd(&format!("[con_id={viewer}] swap container with con_id {placeholder}"))?;
		cmd(&format!("[con_id={placeholder}] kill"))?;
		if placeholder == selected {
			selected = viewer;
		}
		// minutes may have passed; only take the caret if that workspace is still the one in view
		if focused_workspace()? == ws_name {
			cmd(&format!("[con_id={selected}] focus"))?;
			cmd(&format!("[con_id={term}] focus"))?;
		}
	}
	for (_, placeholder) in pending {
		cmd(&format!("[con_id={placeholder}] kill"))?;
	}
	Ok(())
}
