#!/home/v/nix/home/scripts/nix-run-cached
---cargo

[package]
edition = "2024"

[dependencies]
clap = { version = "4.5.49", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
serde_json = { version = "1", features = ["preserve_order"] }
sha2 = "0.10"
v_utils = "2"
walkdir = "2"
---

use clap::Parser;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Display;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use v_utils::Timeframe;
use walkdir::WalkDir;

/// System maintenance script
#[derive(Parser, Debug)]
#[command(name = "maintenance")]
#[command(about = "System maintenance: clean outdated ~/tmp, ~/.cache and build artefacts, refresh nightly version cache, and rebuild NixOS")]
struct Args {
    #[command(subcommand)]
    cmd: Option<Cmd>,

    /// Skip the NixOS rebuild step
    #[arg(long)]
    skip_rebuild: bool,

    /// Rebuild without `--impure`; skips what reads outside the flake (`#IMPURE` in the config)
    #[arg(long)]
    pure: bool,

    /// Only run specific tasks (comma-separated: clean,cache,nightly,lockfiles,shadows,redirects,rebuild)
    #[arg(long)]
    only: Option<String>,

    /// 1: subprocess output only when it fails, plus formatted results. 2: everything live. 3: `lockfiles` also lists crates the aligned repos resolve with different features
    #[arg(short, long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=3))]
    verbosity: u8,

    /// Report what would be removed, then stop before touching anything
    #[arg(long)]
    dry_run: bool,
}

#[derive(clap::Subcommand, Debug)]
enum Cmd {
    /// Move `from` to `to`, leaving `from` as a redirect the `redirects` task removes once unfollowed for horizon_long.
    /// Then re-roots what records the old path: git worktree links, tmux sessions, claude projects/history/config, direnv trust, zoxide. A `from` already redirecting to `to` gets just that.
    Mv { from: PathBuf, to: PathBuf },
    /// Remove the build artefacts of the repos holding `paths` (a path outside any repo is cleaned itself), and each repo's `tmp/` once it holds `tmp_min_gb`.
    Clean {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long, default_value_t = 1.0)]
        tmp_min_gb: f64,
    },
}

const PROJECT_ROOTS: [&str; 4] = ["tmp", "s", "g", "uni"]; // under $HOME

/// written by home-manager from ./config.nix
#[derive(Deserialize)]
struct Config {
    horizon_long: Timeframe,
    horizon_fast: Timeframe,
    unit_markers: Vec<String>,
    cache_limit_gb: u64,
    cache_self_managed: Vec<String>,
}

struct Ctx {
    cfg: Config,
    home: PathBuf,
    state: PathBuf,
    data: PathBuf,
    redirects: PathBuf,
    log: PathBuf,
    last_clean: PathBuf,
    dry_run: bool,
    verbosity: u8,
    /// `(task, err, msg)` of every report, for the summary at the end
    done: Mutex<Vec<(&'static str, bool, String)>>,
}

thread_local! {
    static TASK: Cell<Option<&'static str>> = const { Cell::new(None) }; // what `report` and `doing` file their lines under
}

/// What each running task is at, drawn below the cursor and erased once it stops, like cargo's progress
struct Status {
    lines: BTreeMap<&'static str, String>,
    shown: usize,
    dirty: bool,
    stop: bool,
}

static STATUS: Mutex<Status> = Mutex::new(Status { lines: BTreeMap::new(), shown: 0, dirty: false, stop: false });
const STATUS_LOCK: &str = "held only by updates that do not panic";

impl Status {
    /// one write with autowrap off, so every line takes exactly one row and the next erase goes back exactly `shown` rows
    fn redraw(&mut self) {
        let mut frame = String::from("\x1b[?7l");
        if self.shown > 0 {
            frame += &format!("\x1b[{}A\r\x1b[J", self.shown);
        }
        self.shown = 0;
        if !self.stop {
            for (task, line) in &self.lines {
                frame += &format!("\x1b[2m{task}:\x1b[0m {line}\n");
            }
            self.shown = self.lines.len();
        }
        frame += "\x1b[?7h";
        io::stderr().write_all(frame.as_bytes()).expect("stderr is a terminal");
        self.dirty = false;
    }
}

fn doing(what: impl Display) {
    let mut status = STATUS.lock().expect(STATUS_LOCK);
    status.lines.insert(TASK.get().expect("every task sets it first"), what.to_string());
    status.dirty = true;
}

fn render() {
    loop {
        std::thread::sleep(Duration::from_millis(80));
        let mut status = STATUS.lock().expect(STATUS_LOCK);
        if status.dirty || status.stop {
            status.redraw();
        }
        if status.stop {
            break;
        }
    }
}

struct Unit {
    path: PathBuf,
    last_use: SystemTime,
    bytes: u64,
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|e| panic!("${key}: {e}"))
}

fn main() {
    let args = Args::parse();
    let state = PathBuf::from(env("XDG_STATE_HOME"));
    let config_path = PathBuf::from(env("XDG_CONFIG_HOME")).join("maintenance/config.json");
    let config = fs::read_to_string(&config_path).unwrap_or_else(|e| panic!("{}: {e}", config_path.display()));
    fs::create_dir_all(state.join("maintenance")).expect("state dir is ours to create");
    let ctx = Ctx {
        cfg: serde_json::from_str(&config).unwrap_or_else(|e| panic!("{}: {e}", config_path.display())),
        home: PathBuf::from(env("HOME")),
        state: state.clone(),
        data: PathBuf::from(env("XDG_DATA_HOME")),
        redirects: state.join("maintenance/redirects"),
        log: state.join("maintenance/log"),
        last_clean: state.join("maintenance/last_clean"),
        dry_run: args.dry_run,
        verbosity: args.verbosity,
        done: Mutex::new(vec![]),
    };
    match args.cmd {
        Some(Cmd::Mv { from, to }) => {
            TASK.set(Some("mv"));
            ctx.mv(&from, &to);
            return ctx.print_report(&["mv"]);
        }
        Some(Cmd::Clean { paths, tmp_min_gb }) => {
            TASK.set(Some("clean"));
            let repos: BTreeSet<PathBuf> = paths
                .iter()
                .map(|p| {
                    let p = p.canonicalize().unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                    assert!(p.is_dir(), "{}: not a dir", p.display());
                    p.ancestors().find(|a| a.join(".git").exists()).unwrap_or(&p).to_owned()
                })
                .collect();
            let mut doomed: Vec<PathBuf> = repos.iter().flat_map(|repo| ctx.artefacts(repo)).collect();
            for tmp in repos.iter().map(|repo| repo.join("tmp")).filter(|tmp| tmp.is_dir()) {
                match unit(tmp.clone(), false) {
                    Ok(u) if u.bytes as f64 >= tmp_min_gb * (1u64 << 30) as f64 => doomed.push(tmp),
                    Ok(_) => {}
                    Err(e) => ctx.report(true, format_args!("keeping {}: {e}", tmp.display())),
                }
            }
            std::thread::scope(|s| {
                if args.verbosity == 1 && io::stderr().is_terminal() {
                    s.spawn(render);
                }
                std::thread::scope(|s| {
                    for path in &doomed {
                        s.spawn(|| {
                            TASK.set(Some("clean"));
                            ctx.remove(path, "requested");
                        });
                    }
                });
                STATUS.lock().expect(STATUS_LOCK).stop = true;
            });
            return ctx.print_report(&["clean"]);
        }
        None => {}
    }

    let mut tasks: Vec<&str> = match args.only {
        Some(ref only) => only.split(',').collect(),
        None => vec!["clean", "cache", "nightly", "lockfiles", "shadows", "redirects", "rebuild"],
    };
    if args.skip_rebuild || args.dry_run {
        tasks.retain(|t| *t != "rebuild");
    }

    let panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut status) = STATUS.try_lock() // Err: the panic is inside a redraw, whose rows are past erasing anyway
            && status.shown > 0
        {
            status.stop = true;
            status.redraw();
        }
        panic_hook(info);
    }));

    let parallel: [(&'static str, &(dyn Fn() + Sync)); 6] = [
        ("clean", &|| {
            ctx.sweep(&ctx.home.join("tmp"), None); // before artefact cleaning, which also walks ~/tmp
            ctx.clean_old_build_artefacts();
            ctx.sweep_script_builds();
        }),
        ("cache", &|| ctx.sweep(&ctx.home.join(".cache"), Some(ctx.cfg.cache_limit_gb << 30))),
        ("nightly", &|| {
            let script = "/home/v/nix/home/scripts/maintenance/cross_project_version_alignment.rs";
            if ctx.run(Command::new(script).args(["rust", "--discover"])) {
                ctx.report(false, "Refreshed nightly version file cache");
            }
        }),
        ("lockfiles", &|| ctx.align_lockfiles()),
        ("shadows", &|| ctx.check_cargo_nix_shadows()),
        ("redirects", &|| ctx.sweep_redirects()),
    ];
    std::thread::scope(|s| {
        if args.verbosity == 1 && io::stderr().is_terminal() {
            s.spawn(render); // above 1 subprocesses write to the terminal themselves
        }
        std::thread::scope(|s| {
            for (name, task) in parallel.into_iter().filter(|(name, _)| tasks.contains(name)) {
                s.spawn(move || {
                    TASK.set(Some(name));
                    task();
                    let mut status = STATUS.lock().expect(STATUS_LOCK);
                    status.lines.remove(name);
                    status.dirty = true;
                });
            }
        });

        if !args.dry_run {
            let fish_state_dir = state.join("fish");
            fs::create_dir_all(&fish_state_dir).expect("state dir is ours to create");
            let due = (SystemTime::now() + ctx.cfg.horizon_long.duration()).duration_since(UNIX_EPOCH).unwrap().as_secs();
            fs::write(fish_state_dir.join("maintenance_due"), due.to_string()).expect("dir created above");
        }

        if tasks.contains(&"rebuild") {
            TASK.set(Some("rebuild"));
            let nixos_config = env("NIXOS_CONFIG");
            let hostname = String::from_utf8_lossy(&Command::new("hostname").output().expect("Failed to get hostname").stdout)
                .trim()
                .to_string();
            let git = || {
                let mut git = Command::new("git");
                git.arg("-C").arg(&nixos_config);
                git
            };

            let flake = format!("{nixos_config}#{hostname}");
            let mut rebuild = Command::new("sudo");
            rebuild.args(["nixos-rebuild", "switch", "--no-reexec", "--flake", &flake, "--show-trace"]);
            if ctx.verbosity >= 2 {
                rebuild.arg("-v");
            }
            if !args.pure {
                rebuild.arg("--impure");
            }
            let rebuilt = ctx.run(&mut rebuild);
            if rebuilt {
                ctx.report(false, format_args!("switched to {flake}"));
            }
            if rebuilt && ctx.run(git().args(["add", "-A"])) {
                match git().args(["diff", "--cached", "--quiet"]).status().map(|s| s.code()) {
                    Ok(Some(0)) => {}
                    Ok(Some(1)) => {
                        if ctx.run(git().args(["commit", "-m", "_"])) {
                            ctx.report(false, "committed config changes");
                        }
                    }
                    other => ctx.report(true, format_args!("git diff --cached: {other:?}")),
                }
                if ctx.run(git().arg("push")) {
                    ctx.report(false, "pushed");
                }
            }
        }
        STATUS.lock().expect(STATUS_LOCK).stop = true;
    });

    if args.dry_run {
        return ctx.print_report(&tasks);
    }

    println!("\n\x1b[34m═══ Shell Startup Profile ═══\x1b[0m\n");
    let status = Command::new("/home/v/nix/scripts/profile_shell.rs")
        .args(["startup", "--runs", "3"])
        .status()
        .expect("script is in the repo");
    assert!(status.success(), "profile_shell.rs: {status}");
    ctx.print_report(&tasks);
}

impl Ctx {
    /// appended to the log so removals stay traceable after the terminal is gone, and kept for the summary
    fn report(&self, err: bool, msg: impl Display) {
        let msg = msg.to_string();
        match (self.verbosity >= 2, err) {
            (false, _) => {}
            (true, true) => eprintln!("\x1b[31m{msg}\x1b[0m"),
            (true, false) => println!("\x1b[32m{msg}\x1b[0m"),
        }
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let mut log = fs::OpenOptions::new().create(true).append(true).open(&self.log).unwrap_or_else(|e| panic!("{}: {e}", self.log.display()));
        let line = format!("{secs} {} {msg}\n", if err { "ERR" } else { "ok " }); // one write, so O_APPEND keeps threads' lines whole
        log.write_all(line.as_bytes()).unwrap_or_else(|e| panic!("{}: {e}", self.log.display()));
        let task = TASK.get().expect("every task sets it first");
        self.done.lock().expect("poisoned only by a panicking task, which the scope re-raises").push((task, err, msg));
    }

    fn print_report(&self, tasks: &[&str]) {
        const SHOWN: usize = 10;
        let done = self.done.lock().expect("tasks are joined");
        println!("\n\x1b[34m═══ Report ═══\x1b[0m");
        for task in tasks {
            let [ok, err]: [Vec<&str>; 2] = [false, true].map(|want| done.iter().filter(|(t, e, _)| t == task && *e == want).map(|(.., msg)| msg.as_str()).collect());
            match (ok.len(), err.len()) {
                (0, 0) => println!("{task}: nothing to do"),
                (ok, 0) => println!("{task}: {ok} done"),
                (ok, err) => println!("{task}: {ok} done, \x1b[31m{err} failed\x1b[0m"),
            }
            for (lines, color) in [(ok, 32), (err, 31)] {
                for msg in lines.iter().take(SHOWN) {
                    println!("  \x1b[{color}m{msg}\x1b[0m");
                }
                if lines.len() > SHOWN {
                    println!("  \x1b[{color}m… {} more in {}\x1b[0m", lines.len() - SHOWN, self.log.display());
                }
            }
        }
    }

    /// below verbosity 2 the output is kept back: its latest line is the task's status, and all of it shows only in the report of a failure
    fn run(&self, cmd: &mut Command) -> bool {
        let ran = match self.verbosity {
            1 => {
                let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
                let mut what = format!("{} {}", cmd.get_program().to_string_lossy(), args.join(" "));
                if let Some(dir) = cmd.get_current_dir() {
                    what += &format!(" in {}", dir.display());
                }
                doing(&what);
                cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().and_then(|mut child| {
                    let output = Mutex::new(String::new());
                    let pipes: [Box<dyn io::Read + Send>; 2] = [Box::new(child.stdout.take().expect("piped")), Box::new(child.stderr.take().expect("piped"))];
                    let task = TASK.get();
                    std::thread::scope(|s| {
                        for pipe in pipes {
                            let (output, what) = (&output, &what);
                            s.spawn(move || {
                                TASK.set(task);
                                for line in io::BufReader::new(pipe).split(b'\n') {
                                    let line = String::from_utf8_lossy(&line.expect("a child's pipe reads until it closes")).into_owned();
                                    let last: String = line.trim_end_matches('\r').rsplit('\r').next().expect("rsplit yields at least once").chars().filter(|c| !c.is_control()).collect(); // `\r` redraws a progress line in place
                                    if !last.trim().is_empty() {
                                        doing(format_args!("{what} \x1b[2m│\x1b[0m {last}"));
                                    }
                                    let mut output = output.lock().expect("held only to append");
                                    output.push_str(&line);
                                    output.push('\n');
                                }
                            });
                        }
                    });
                    Ok((child.wait()?, output.into_inner().expect("readers are joined")))
                })
            }
            _ => cmd.status().map(|s| (s, String::new())),
        };
        match ran {
            Ok((s, _)) if s.success() => true,
            Ok((s, output)) => {
                self.report(true, format_args!("{cmd:?}: {s}{}", output.lines().map(|l| format!("\n    {l}")).collect::<String>()));
                false
            }
            Err(e) => {
                self.report(true, format_args!("{cmd:?}: {e}"));
                false
            }
        }
    }

    fn unused_days(&self, last_use: SystemTime, horizon: Timeframe) -> Option<u64> {
        (last_use.elapsed().unwrap_or_default() >= horizon.duration()).then(|| days_since(last_use)) // Err: last use is in the future, so in use
    }

    fn remove(&self, path: &Path, why: impl Display) {
        assert!(path.starts_with(&self.home) && path != self.home, "{} is outside $HOME", path.display());
        if self.dry_run {
            return self.report(false, format_args!("would remove {} ({why})", path.display()));
        }
        doing(format_args!("removing {}", path.display()));
        let removed = fs::symlink_metadata(path).and_then(|m| if m.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) });
        match removed {
            Ok(()) => self.report(false, format_args!("removed {} ({why})", path.display())),
            // root-owned leftovers of container builds that mounted $HOME
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                if self.run(Command::new("sudo").args(["rm", "-rf", "--one-file-system", "--"]).arg(path)) {
                    self.report(false, format_args!("removed {} with sudo ({why})", path.display()));
                }
            }
            Err(e) => self.report(true, format_args!("failed to remove {}: {e}", path.display())),
        }
    }

    /// Removes outdated units under `root`, then with a `limit` (bytes) the least recently used ones until the rest fits.
    fn sweep(&self, root: &Path, limit: Option<u64>) {
        if self.verbosity >= 2 {
            println!("\x1b[34mSweeping {} for units unused for {}\x1b[0m", root.display(), self.cfg.horizon_long);
        }
        let (mut units, mut dirs) = (vec![], vec![]);
        self.collect(root, &mut units, &mut dirs);
        units.sort_by_key(|u| u.last_use);
        let mut kept: u64 = units.iter().map(|u| u.bytes).sum();
        for unit in &units {
            let days = self.unused_days(unit.last_use, self.cfg.horizon_long);
            let over_limit = limit.is_some_and(|limit| kept > limit);
            if days.is_none() && !over_limit {
                break; // sorted: everything after is fresher
            }
            let why = match days {
                Some(days) => format!("unused {days}d"),
                None => format!("~/.cache over {}GB", self.cfg.cache_limit_gb),
            };
            self.remove(&unit.path, why);
            kept -= unit.bytes;
        }
        for (dir, mtime) in dirs.iter().rev() {
            match fs::read_dir(dir) {
                Ok(mut entries) => {
                    if let (None, Some(days)) = (entries.next(), self.unused_days(*mtime, self.cfg.horizon_long)) {
                        self.remove(dir, format_args!("empty, unused {days}d"));
                    }
                }
                Err(e) => self.report(true, format_args!("{}: {e}", dir.display())),
            }
        }
    }

    /// Files and marker-holding dirs become units; other dirs are descended into, and recorded parents first.
    fn collect(&self, dir: &Path, units: &mut Vec<Unit>, dirs: &mut Vec<(PathBuf, SystemTime)>) {
        doing(format_args!("scanning {}", dir.display()));
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => return self.report(true, format_args!("keeping {}: {e}", dir.display())),
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    self.report(true, format_args!("keeping an entry of {}: {e}", dir.display()));
                    continue;
                }
            };
            if self.cfg.cache_self_managed.iter().any(|name| path == self.home.join(".cache").join(name)) {
                continue;
            }
            let collected = (|| -> io::Result<()> {
                let meta = fs::symlink_metadata(&path)?;
                if meta.is_dir() && !self.is_unit(&path)? {
                    dirs.push((path.clone(), meta.modified()?));
                    self.collect(&path, units, dirs);
                } else {
                    units.push(unit(path.clone(), true)?);
                }
                Ok(())
            })();
            if let Err(e) = collected {
                self.report(true, format_args!("keeping {}: {e}", path.display()));
            }
        }
    }

    fn is_unit(&self, dir: &Path) -> io::Result<bool> {
        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if self.cfg.unit_markers.iter().any(|m| m.strip_prefix('*').map_or(*m == *name, |suffix| name.ends_with(suffix))) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn project_last_use(&self, project: &Path, reads: bool) -> Option<SystemTime> {
        match unit(project.to_path_buf(), reads) {
            Ok(unit) => Some(unit.last_use),
            Err(e) => {
                self.report(true, format_args!("keeping artefacts of {}: {e}", project.display()));
                None
            }
        }
    }

    fn clean_old_build_artefacts(&self) {
        if self.verbosity >= 2 {
            println!("\x1b[34mCleaning old build artefacts\x1b[0m");
        }
        let started = SystemTime::now();
        let last_clean = match fs::read_to_string(&self.last_clean) {
            Ok(secs) => UNIX_EPOCH + Duration::from_secs(secs.trim().parse().unwrap_or_else(|e| panic!("{}: {e}", self.last_clean.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => UNIX_EPOCH, // never cleaned: everything was touched since
            Err(e) => panic!("{}: {e}", self.last_clean.display()),
        };
        let sweep_days = (self.cfg.horizon_long.duration().as_secs() / 86400).to_string();

        for dir in PROJECT_ROOTS.map(|d| self.home.join(d)) {
            if !dir.exists() {
                self.report(true, format_args!("Directory {} does not exist", dir.display()));
                continue;
            }

            if self.verbosity >= 2 {
                println!("Searching for stale projects in: \x1b[34m{}\x1b[0m", dir.display());
            }

            let mut cleaned: Option<PathBuf> = None; // the latest unused project, whose artefacts all went
            let mut walk = WalkDir::new(&dir).into_iter();
            while let Some(entry) = walk.next() {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        self.report(true, e);
                        continue;
                    }
                };
                let path = entry.path();
                let parent = path.parent().unwrap();
                let in_cleaned = cleaned.as_ref().is_some_and(|c| path.starts_with(c));
                if is_artefact(&entry) {
                    if entry.file_type().is_dir() {
                        walk.skip_current_dir();
                    }
                    // a target dir anywhere but `<project>/target` (which goes with its project): CARGO_TARGET_DIRs, container build outputs
                    let stray_target = !in_cleaned && cargo_target(path) && !(entry.file_name() == "target" && parent.join("Cargo.toml").exists());
                    if stray_target && let Some(days) = self.project_last_use(path, false).and_then(|t| self.unused_days(t, self.cfg.horizon_long)) {
                        self.remove(path, format_args!("cargo target dir, not built for {days}d"));
                    } else if !in_cleaned && cargo_target(path) {
                        self.prune_kache_incremental(path);
                    }
                    continue;
                }
                if !entry.file_type().is_dir() {
                    continue;
                }
                if entry.file_name() == "incremental.kache-preserved" {
                    walk.skip_current_dir(); // in a target whose CACHEDIR.TAG is gone, so not taken for an artefact
                    if !in_cleaned {
                        self.prune_kache_preserved(path);
                    }
                    continue;
                }
                doing(format_args!("scanning {}", path.display()));
                match entry.file_name().to_str() {
                    Some(".git") => {
                        walk.skip_current_dir();
                        continue;
                    }
                    Some("worktrees") if parent.ends_with(".claude") => self.remove_stale_worktrees(path), // before the walk reads it, so it descends only into survivors
                    _ => {}
                }
                if in_cleaned || !(path.join(".git").exists() || path.join("Cargo.toml").exists()) {
                    continue;
                }
                let artefacts = self.artefacts(path);
                if artefacts.is_empty() {
                    continue;
                }
                let Some(last_use) = self.project_last_use(path, false) else { continue };
                match self.unused_days(last_use, self.cfg.horizon_long) {
                    Some(days) => {
                        for artefact in &artefacts {
                            self.remove(artefact, format_args!("project unused {days}d"));
                        }
                        cleaned = Some(path.to_owned());
                    }
                    None if last_use > last_clean && path.join("Cargo.toml").exists() && artefacts.contains(&path.join("target")) => {
                        let why = "touched since last clean";
                        match self.dry_run {
                            true => self.report(false, format_args!("would cargo sweep {} ({why})", path.display())),
                            false => {
                                if self.run(Command::new("cargo").args(["sweep", "--time", &sweep_days]).current_dir(path)) {
                                    self.report(false, format_args!("cargo sweep {} ({why})", path.display()));
                                }
                            }
                        }
                    }
                    None => {}
                }
            }
        }

        if !self.dry_run {
            let secs = started.duration_since(UNIX_EPOCH).unwrap().as_secs();
            fs::write(&self.last_clean, secs.to_string()).unwrap_or_else(|e| panic!("{}: {e}", self.last_clean.display()));
        }
    }

    /// kache sets rustc's incremental dirs aside per crate hash and never collects them (a worktree's target reached 258G); rustc rebuilds a missing one
    fn prune_kache_incremental(&self, target: &Path) {
        let subdirs = |dir: &Path| -> Vec<PathBuf> {
            match fs::read_dir(dir) {
                Ok(entries) => entries.map(|e| e.unwrap_or_else(|e| panic!("{}: {e}", dir.display()))).filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect(),
                Err(e) => {
                    self.report(true, format_args!("{}: {e}", dir.display()));
                    vec![]
                }
            }
        };
        for profile in subdirs(target) {
            let nested = subdirs(&profile); // rust-analyzer/<profile>
            for preserved in std::iter::once(profile).chain(nested).map(|p| p.join("incremental.kache-preserved")).filter(|p| p.is_dir()) {
                self.prune_kache_preserved(&preserved);
            }
        }
    }

    fn prune_kache_preserved(&self, preserved: &Path) {
        let entries = match fs::read_dir(preserved) {
            Ok(entries) => entries,
            Err(e) => return self.report(true, format_args!("{}: {e}", preserved.display())),
        };
        let mut superseded = vec![];
        for krate in entries.map(|e| e.unwrap_or_else(|e| panic!("{}: {e}", preserved.display())).path()) {
            match fs::metadata(&krate).and_then(|m| m.modified()) {
                Ok(mtime) => match self.unused_days(mtime, self.cfg.horizon_fast) {
                    Some(days) => self.remove(&krate, format_args!("kache-preserved incremental, not compiled for {days}d")),
                    None => superseded.extend(self.superseded_sessions(&krate)),
                },
                Err(e) => self.report(true, format_args!("{}: {e}", krate.display())),
            }
        }
        if superseded.is_empty() {
            return;
        }
        let why = "rustc reads only a crate's newest session";
        if self.dry_run {
            return self.report(false, format_args!("would remove {} superseded incremental sessions under {} ({why})", superseded.len() / 2, preserved.display()));
        }
        doing(format_args!("removing superseded sessions under {}", preserved.display()));
        for path in &superseded {
            let removed = match path.extension().is_some_and(|e| e == "lock") {
                true => fs::remove_file(path),
                false => fs::remove_dir_all(path),
            };
            match removed {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {} // a concurrent rustc collected it first
                Err(e) => self.report(true, format_args!("failed to remove {}: {e}", path.display())),
            }
        }
        self.report(false, format_args!("removed {} superseded incremental sessions under {} ({why})", superseded.len() / 2, preserved.display()));
    }

    /// every finalized session dir but the newest, each followed by its lock; rustc deletes these itself, but not under kache's preserved dir
    fn superseded_sessions(&self, krate: &Path) -> Vec<PathBuf> {
        let mut finalized: Vec<PathBuf> = match fs::read_dir(krate) {
            Ok(entries) => entries
                .map(|e| e.unwrap_or_else(|e| panic!("{}: {e}", krate.display())).path())
                .filter(|p| p.is_dir() && !p.to_string_lossy().ends_with("-working"))
                .collect(),
            Err(e) => {
                self.report(true, format_args!("{}: {e}", krate.display()));
                return vec![];
            }
        };
        finalized.sort(); // s-<base36 micros>-…, fixed width
        finalized.pop();
        finalized
            .into_iter()
            .flat_map(|session| {
                let name = session.file_name().expect("read_dir entry").to_str().expect("rustc names sessions in ascii");
                let lock = krate.join(format!("{}.lock", name.rsplit_once('-').expect("s-<time>-<rand>-<svh>").0));
                [session, lock]
            })
            .collect()
    }

    /// What builds regenerate under `root`. `.claude/` holds live agents' worktrees, which `remove_stale_worktrees` owns.
    fn artefacts(&self, root: &Path) -> Vec<PathBuf> {
        let mut found = vec![];
        let mut walk = WalkDir::new(root).into_iter();
        while let Some(entry) = walk.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    self.report(true, format_args!("keeping what's under {}: {e}", e.path().unwrap_or(root).display()));
                    continue;
                }
            };
            let is_dir = entry.file_type().is_dir();
            if is_artefact(&entry) {
                found.push(entry.path().to_owned());
            } else if !(is_dir && matches!(entry.file_name().to_str(), Some(".git" | ".claude"))) {
                continue;
            }
            if is_dir {
                walk.skip_current_dir();
            }
        }
        found
    }

    /// Plain `git worktree remove` refuses dirty or locked worktrees, so only uncommitted-nothing goes.
    /// A clean one whose HEAD another ref also holds goes at any age, with its branch, unless a process sits in it: all it can lose is ignored files.
    /// Otherwise it goes once unused for horizon_fast, and the branch stays.
    fn remove_stale_worktrees(&self, worktrees: &Path) {
        let repo = worktrees.parent().and_then(Path::parent).expect("<repo>/.claude/worktrees");
        let cwds: Vec<PathBuf> = fs::read_dir("/proc")
            .expect("procfs is mounted")
            .filter_map(|p| fs::read_link(p.expect("procfs lists its entries").path().join("cwd")).ok()) // Err: not a pid, another user's, or exited since listing
            .collect();
        let entries = match fs::read_dir(worktrees) {
            Ok(entries) => entries,
            Err(e) => return self.report(true, format_args!("keeping {}: {e}", worktrees.display())),
        };
        for entry in entries {
            let worktree = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    self.report(true, format_args!("keeping an entry of {}: {e}", worktrees.display()));
                    continue;
                }
            };
            if let Ok(link) = fs::read_to_string(worktree.join(".git"))
                && let Some(gitdir) = link.trim().strip_prefix("gitdir: ")
                && !Path::new(gitdir).exists()
            {
                self.report(true, format_args!("orphaned worktree {}: {gitdir} is gone, so git can't tell what in it is unpublished. Check it by hand, then `rm -r` it", worktree.display()));
                continue;
            }
            let git = |args: &[&str]| -> io::Result<String> {
                let out = Command::new("git").arg("-C").arg(&worktree).args(args).output()?;
                match out.status.success() {
                    true => Ok(String::from_utf8(out.stdout).expect("refs, and porcelain quotes non-ASCII paths")),
                    false => Err(io::Error::other(format!("git {}: {}: {}", args.join(" "), out.status, String::from_utf8_lossy(&out.stderr).trim()))),
                }
            };
            let spent = (|| -> io::Result<Option<String>> {
                if !git(&["status", "--porcelain"])?.is_empty() {
                    return Ok(None);
                }
                let own = git(&["rev-parse", "--symbolic-full-name", "HEAD"])?.trim().to_owned(); // `HEAD` when detached
                let elsewhere = git(&["for-each-ref", "--contains", "HEAD", "--format=%(refname)"])?.lines().any(|r| r != own && r != "refs/stash");
                Ok(elsewhere.then_some(own))
            })();
            match spent {
                Ok(Some(own)) if !cwds.iter().any(|cwd| cwd.starts_with(&worktree)) => {
                    let branch = own.strip_prefix("refs/heads/");
                    if self.dry_run {
                        self.report(false, format_args!("would git worktree remove {} and {own} (nothing unpublished)", worktree.display()));
                    } else if self.run(Command::new("git").arg("-C").arg(repo).args(["worktree", "remove"]).arg(&worktree)) {
                        self.report(false, format_args!("git worktree remove {} (nothing unpublished)", worktree.display()));
                        if let Some(branch) = branch
                            && self.run(Command::new("git").arg("-C").arg(repo).args(["branch", "-D", branch]))
                        {
                            self.report(false, format_args!("git branch -D {branch} in {} (another ref holds its head)", repo.display()));
                        }
                    }
                    continue;
                }
                Ok(_) => {}
                Err(e) => self.report(true, format_args!("{}: {e}", worktree.display())),
            }
            let Some(days) = self.project_last_use(&worktree, false).and_then(|t| self.unused_days(t, self.cfg.horizon_fast)) else { continue };
            if self.dry_run {
                self.report(false, format_args!("would git worktree remove {} (unused {days}d)", worktree.display()));
            } else if self.run(Command::new("git").arg("-C").arg(repo).args(["worktree", "remove"]).arg(&worktree)) {
                self.report(false, format_args!("git worktree remove {} (unused {days}d)", worktree.display()));
            }
        }
    }

    /// `cargo -Zscript` builds, a dir per script path. A script whose build is gone still runs off ../nix-run-cached's content-addressed link, which shares the binary's inode, so a run counts as a use here.
    fn sweep_script_builds(&self) {
        let root = self.home.join(".cargo/build");
        if self.verbosity >= 2 {
            println!("\x1b[34mSweeping {} for builds unused for {}\x1b[0m", root.display(), self.cfg.horizon_fast);
        }
        let mut parents = vec![];
        for entry in WalkDir::new(&root).min_depth(1).max_depth(2) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if e.io_error().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) && e.depth() == 0 => return,
                Err(e) => {
                    self.report(true, e);
                    continue;
                }
            };
            if entry.depth() == 1 {
                parents.push(entry.into_path());
                continue;
            }
            if let Some(days) = self.project_last_use(entry.path(), true).and_then(|t| self.unused_days(t, self.cfg.horizon_fast)) {
                self.remove(entry.path(), format_args!("unused {days}d"));
            }
        }
        for parent in parents {
            match fs::read_dir(&parent).map(|mut entries| entries.next().is_none()) {
                Ok(true) => self.remove(&parent, "empty"),
                Ok(false) => {}
                Err(e) => self.report(true, format_args!("{}: {e}", parent.display())),
            }
        }
    }

    fn hop(&self, front: &Path) -> PathBuf {
        self.redirects.join(front.strip_prefix(&self.home).unwrap_or_else(|_| panic!("{} is outside $HOME", front.display())))
    }

    fn mv(&self, from: &Path, to: &Path) {
        let [from, to] = [from, to].map(|p| {
            let p = std::path::absolute(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let parent = fs::canonicalize(p.parent().expect("absolute, and not /")).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            parent.join(p.file_name().expect("absolute, and not /"))
        });
        let moved = fs::read_link(&from).is_ok_and(|hop| hop == self.hop(&from) && fs::read_link(&hop).is_ok_and(|target| target == to));
        if !moved {
            let meta = fs::symlink_metadata(&from).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
            assert!(!meta.is_symlink(), "{} is a symlink not redirecting to {}", from.display(), to.display());
            self.relocate(&from, &to);
        }
        let [from, to] = [&from, &to].map(|p| p.to_str().unwrap_or_else(|| panic!("{} is not UTF-8", p.display())));
        self.rebase_git(from, to);
        self.rebase_tmux(from, to);
        self.rebase_claude(from, to);
        self.rebase_direnv(from, to);
        self.rebase_zoxide(from, to);
    }

    fn relocate(&self, from: &Path, to: &Path) {
        for taken in [to, &self.hop(from)] {
            assert!(fs::symlink_metadata(taken).is_err_and(|e| e.kind() == io::ErrorKind::NotFound), "{} already exists", taken.display());
        }
        fs::rename(from, to).unwrap_or_else(|e| panic!("{} -> {}: {e}", from.display(), to.display()));
        self.redirect(from, to);
        self.report(false, format_args!("moved {} -> {}, redirect lives until unfollowed {}", from.display(), to.display(), self.cfg.horizon_long));
    }

    /// `~/<p>` -> `$XDG_STATE_HOME/maintenance/redirects/<p>` -> new location: only traversals reach the hop, so its atime is the last follow (`ls -l` readlinks just the front)
    fn redirect(&self, from: &Path, to: &Path) {
        let hop = self.hop(from);
        assert!(fs::symlink_metadata(&hop).is_err_and(|e| e.kind() == io::ErrorKind::NotFound), "{} already exists", hop.display());
        fs::create_dir_all(hop.parent().expect("under redirects")).unwrap_or_else(|e| panic!("{}: {e}", hop.display()));
        std::os::unix::fs::symlink(to, &hop).unwrap_or_else(|e| panic!("{}: {e}", hop.display()));
        std::os::unix::fs::symlink(&hop, from).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
    }

    /// Replaces `path` with `edit`'s output if that differs, keeping its mode. False if `path` is missing.
    fn rewrite(&self, path: &Path, edit: impl FnOnce(&str) -> String) -> bool {
        let (old, meta) = match fs::read_to_string(path).and_then(|old| Ok((old, fs::metadata(path)?))) {
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
            Err(e) => {
                self.report(true, format_args!("{}: {e}", path.display()));
                return true;
            }
        };
        let new = edit(&old);
        if new == old {
            return true;
        }
        let tmp = PathBuf::from(format!("{}.maintenance-tmp", path.display()));
        let written = fs::write(&tmp, &new).and_then(|()| fs::set_permissions(&tmp, meta.permissions())).and_then(|()| fs::rename(&tmp, path)); // rename: claude reads its files concurrently
        match written {
            Ok(()) => self.report(false, format_args!("rebased paths in {}", path.display())),
            Err(e) => self.report(true, format_args!("{}: {e}", path.display())),
        }
        true
    }

    /// Re-roots the path a worktree link holds (`gitdir: <p>` in a `.git` file, bare in `.git/worktrees/<n>/gitdir`), returning where it points.
    fn rebase_link(&self, link: &Path, from: &str, to: &str) -> Option<PathBuf> {
        let mut target = None;
        let exists = self.rewrite(link, |old| {
            let old = old.trim_end();
            let (prefix, path) = old.strip_prefix("gitdir: ").map_or(("", old), |path| ("gitdir: ", path));
            let path = rebase(path, from, to).unwrap_or_else(|| path.to_owned());
            target = Some(link.parent().expect("a file in a dir").join(&path)); // submodules' links are relative
            format!("{prefix}{path}\n")
        });
        if !exists {
            self.report(true, format_args!("dangling worktree link: {} is missing", link.display()));
        }
        target
    }

    /// Worktree links are absolute both ways, and git keeps accepting the old side while the redirect resolves.
    fn rebase_git(&self, from: &str, to: &str) {
        let mut walk = WalkDir::new(to).into_iter();
        while let Some(entry) = walk.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    self.report(true, e);
                    continue;
                }
            };
            let is_dir = entry.file_type().is_dir();
            match entry.file_name().to_str() {
                Some("target" | "node_modules" | ".direnv") if is_dir => walk.skip_current_dir(),
                Some(".git") if is_dir => {
                    walk.skip_current_dir();
                    let admins = match fs::read_dir(entry.path().join("worktrees")) {
                        Ok(admins) => admins,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        Err(e) => {
                            self.report(true, format_args!("{}: {e}", entry.path().display()));
                            continue;
                        }
                    };
                    for admin in admins {
                        match admin {
                            Ok(admin) => {
                                if let Some(worktree) = self.rebase_link(&admin.path().join("gitdir"), from, to) {
                                    self.rebase_link(&worktree, from, to);
                                }
                            }
                            Err(e) => self.report(true, format_args!("{}: {e}", entry.path().display())),
                        }
                    }
                }
                Some(".git") => {
                    if let Some(admin) = self.rebase_link(entry.path(), from, to)
                        && admin.parent().is_some_and(|p| p.ends_with("worktrees"))
                    {
                        self.rebase_link(&admin.join("gitdir"), from, to);
                    }
                }
                _ => {}
            }
        }
    }

    fn rebase_tmux(&self, from: &str, to: &str) {
        let sessions = Command::new("tmux").args(["list-sessions", "-F", "#{session_name}\t#{session_path}"]).output().expect("tmux is installed");
        let stderr = String::from_utf8_lossy(&sessions.stderr);
        if !sessions.status.success() && !stderr.contains("no server running") && !stderr.contains("error connecting") {
            self.report(true, format_args!("tmux list-sessions: {stderr}"));
        }
        for line in String::from_utf8(sessions.stdout).expect("tmux session paths are UTF-8").lines() {
            let (name, path) = line.split_once('\t').expect("format string has a tab");
            let Some(path) = rebase(path, from, to) else { continue };
            // a control-mode client attaches without a terminal, and attach's `-c` is the only setter of session_path
            if self.run(Command::new("tmux").args(["-C", "attach-session", "-t", &format!("={name}"), "-c", &path]).stdin(Stdio::null()).stdout(Stdio::null())) {
                self.report(false, format_args!("tmux session {name} now starts in {path}"));
            }
        }
        for tsv in ["tmux_sessions.tsv", "claude_restore.tsv"] {
            self.rewrite(&self.state.join(tsv), |old| {
                old.lines()
                    .map(|line| {
                        let mut fields: Vec<String> = line.split('\t').map(str::to_owned).collect();
                        if let Some(path) = rebase(&fields[1], from, to) {
                            fields[1] = path; // both files keep the path second
                        }
                        fields.join("\t") + "\n"
                    })
                    .collect()
            });
        }
    }

    fn claude_dir(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// `(cwd, pid)` per running claude; the cwd is the one it started in, which a move leaves behind
    fn live_claudes(&self) -> Vec<(String, u64)> {
        let mut live = vec![];
        let sessions = self.claude_dir().join("sessions");
        let entries = match fs::read_dir(&sessions) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return live, // claude never ran an interactive session
            Err(e) => panic!("{}: {e}", sessions.display()),
        };
        for f in entries.map(|f| f.unwrap_or_else(|e| panic!("{}: {e}", sessions.display())).path()) {
            if f.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let session: Value = match fs::read_to_string(&f) {
                Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", f.display())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // its claude exited since listing
                Err(e) => panic!("{}: {e}", f.display()),
            };
            let pid = session["pid"].as_u64().unwrap_or_else(|| panic!("{}: no pid", f.display()));
            let cwd = session["cwd"].as_str().unwrap_or_else(|| panic!("{}: no cwd", f.display()));
            if Path::new(&format!("/proc/{pid}")).exists() {
                live.push((cwd.to_owned(), pid));
            }
        }
        live
    }

    /// history and config hold the path itself
    fn rebase_claude(&self, from: &str, to: &str) {
        let (old, new) = (claude_encode(from), claude_encode(to));
        if let Some(alike) = alike_encoded(Path::new("/"), &old) {
            return self.report(true, format_args!("left claude projects of {from} in place: {} encodes alike", alike.display()));
        }
        let dir = self.claude_dir();
        let projects = dir.join("projects");
        match fs::read_dir(&projects) {
            Ok(entries) => {
                for entry in entries {
                    let project = entry.unwrap_or_else(|e| panic!("{}: {e}", projects.display())).path();
                    let name = project.file_name().expect("listed").to_str().expect("claude encodes to ASCII");
                    let Some(rest) = name.strip_prefix(&old).filter(|rest| rest.is_empty() || rest.starts_with('-')) else { continue };
                    if project.is_symlink() {
                        continue; // an earlier move's redirect
                    }
                    let target = projects.join(format!("{new}{rest}"));
                    assert!(target.file_name().expect("joined").len() <= 200, "{}: claude hashes names past 200 chars", target.display());
                    match fs::symlink_metadata(&target) {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => self.relocate(&project, &target),
                        Ok(_) if self.merge(&project, &target) => {
                            fs::remove_dir(&project).unwrap_or_else(|e| panic!("{}: {e}", project.display()));
                            self.redirect(&project, &target);
                            self.report(false, format_args!("merged {} into {}", project.display(), target.display()));
                        }
                        Ok(_) => {}
                        Err(e) => panic!("{}: {e}", target.display()),
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => self.report(true, format_args!("{}: {e}", projects.display())),
        }
        self.rewrite(&dir.join("history.jsonl"), |old| {
            old.lines()
                .enumerate()
                .map(|(i, line)| {
                    let mut entry: Value = match serde_json::from_str(line) {
                        Ok(entry) => entry,
                        Err(e) => {
                            self.report(true, format_args!("{}:{}: {e}, left as is", dir.join("history.jsonl").display(), i + 1));
                            return format!("{line}\n");
                        }
                    };
                    match entry["project"].as_str().and_then(|project| rebase(project, from, to)) {
                        Some(project) => {
                            entry["project"] = Value::String(project);
                            entry.to_string() + "\n"
                        }
                        None => format!("{line}\n"),
                    }
                })
                .collect()
        });
        let config = self.home.join(".claude.json");
        self.rewrite(&config, |old| {
            let mut config: Value = serde_json::from_str(old).unwrap_or_else(|e| panic!("{}: {e}", config.display()));
            match self.rebase_json(&mut config, from, to) {
                true => serde_json::to_string_pretty(&config).expect("was json"),
                false => old.to_owned(),
            }
        });
    }

    /// Re-roots every string and key under `from`; a key already present at its new path wins over the old one.
    fn rebase_json(&self, value: &mut Value, from: &str, to: &str) -> bool {
        match value {
            Value::String(s) => match rebase(s, from, to) {
                Some(new) => {
                    *s = new;
                    true
                }
                None => false,
            },
            Value::Array(values) => values.iter_mut().fold(false, |changed, v| self.rebase_json(v, from, to) | changed),
            Value::Object(map) => {
                let changed = map.values_mut().fold(false, |changed, v| self.rebase_json(v, from, to) | changed);
                let keys: Vec<(String, String)> = map.keys().filter_map(|key| Some((key.clone(), rebase(key, from, to)?))).collect();
                for (key, new) in &keys {
                    let value = map.shift_remove(key).expect("listed above");
                    match map.contains_key(new) {
                        true => self.report(true, format_args!("dropped claude config of {key}: {new} has its own")),
                        false => _ = map.insert(new.clone(), value),
                    }
                }
                changed || !keys.is_empty()
            }
            _ => false,
        }
    }

    /// Moves `src`'s entries into `dst`, recursing into dirs both have. False if a name taken in both kept `src` non-empty.
    fn merge(&self, src: &Path, dst: &Path) -> bool {
        let mut emptied = true;
        for entry in fs::read_dir(src).unwrap_or_else(|e| panic!("{}: {e}", src.display())) {
            let entry = entry.unwrap_or_else(|e| panic!("{}: {e}", src.display()));
            let (from, to) = (entry.path(), dst.join(entry.file_name()));
            match fs::symlink_metadata(&to) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(&from, &to).unwrap_or_else(|e| panic!("{} -> {}: {e}", from.display(), to.display())),
                Ok(meta) if meta.is_dir() && entry.file_type().is_ok_and(|t| t.is_dir()) => match self.merge(&from, &to) {
                    true => fs::remove_dir(&from).unwrap_or_else(|e| panic!("{}: {e}", from.display())),
                    false => emptied = false,
                },
                Ok(_) => {
                    self.report(true, format_args!("kept {}: {} is taken", from.display(), to.display()));
                    emptied = false;
                }
                Err(e) => panic!("{}: {e}", to.display()),
            }
        }
        emptied
    }

    /// direnv trusts `allow/sha256(<rc path>\n<rc>)`; only a trust still current at the old path carries over.
    fn rebase_direnv(&self, from: &str, to: &str) {
        let allow = self.data.join("direnv/allow");
        let entries = match fs::read_dir(&allow) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) => return self.report(true, format_args!("{}: {e}", allow.display())),
        };
        let hash = |path: &str, rc: &[u8]| format!("{:x}", Sha256::new().chain_update(path).chain_update("\n").chain_update(rc).finalize());
        for entry in entries {
            let entry = entry.unwrap_or_else(|e| panic!("{}: {e}", allow.display())).path();
            let old = fs::read_to_string(&entry).unwrap_or_else(|e| panic!("{}: {e}", entry.display()));
            let old = old.trim_end();
            let Some(new) = rebase(old, from, to) else { continue };
            let rc = match fs::read(&new) {
                Ok(rc) => rc,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // rc deleted since, nothing to trust
                Err(e) => {
                    self.report(true, format_args!("{new}: {e}"));
                    continue;
                }
            };
            if entry.file_name().is_none_or(|name| *name != *hash(old, &rc)) {
                continue; // trusted an older revision of the rc
            }
            let trust = allow.join(hash(&new, &rc));
            if !trust.exists() {
                fs::write(&trust, format!("{new}\n")).unwrap_or_else(|e| panic!("{}: {e}", trust.display()));
                self.report(false, format_args!("direnv trusts {new}"));
            }
        }
    }

    fn rebase_zoxide(&self, from: &str, to: &str) {
        let listed = Command::new("zoxide").args(["query", "--list", "--score"]).current_dir("/").output().expect("zoxide is installed"); // `/`: query leaves out the cwd
        if !listed.status.success() {
            return self.report(true, format_args!("zoxide query: {}", String::from_utf8_lossy(&listed.stderr)));
        }
        let listed = String::from_utf8(listed.stdout).expect("zoxide paths are UTF-8");
        let moved: Vec<(&str, &str, String)> = listed
            .lines()
            .filter_map(|line| {
                let (score, path) = line.trim_start().split_once(' ').expect("`<score> <path>`");
                Some((score, path, rebase(path, from, to)?))
            })
            .collect();
        // removes first: each add may age out low-ranked entries, listed ones included
        let removed: Vec<_> = moved.into_iter().filter(|(_, path, _)| self.run(Command::new("zoxide").args(["remove", path]))).collect();
        for (score, path, new) in removed {
            if self.run(Command::new("zoxide").args(["add", "--score", score, &new])) {
                self.report(false, format_args!("zoxide: {path} -> {new}"));
            }
        }
    }

    /// Claude scans every `projects/` dir, so for those the follow that counts is a live claude still writing there, not atime.
    fn sweep_redirects(&self) {
        let hops = &self.redirects;
        let live = self.live_claudes();
        let pwds = logical_cwds();
        let claude_projects = self.claude_dir().join("projects");
        if self.verbosity >= 2 {
            println!("\x1b[34mSweeping redirects in {} unfollowed for {}\x1b[0m", hops.display(), self.cfg.horizon_long);
        }
        for entry in WalkDir::new(hops).min_depth(1) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) if e.io_error().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) && e.depth() == 0 => return,
                Err(e) => {
                    self.report(true, e);
                    continue;
                }
            };
            if entry.file_type().is_dir() {
                continue;
            }
            let hop = entry.path();
            let front = self.home.join(hop.strip_prefix(hops).expect("walked from hops"));
            let front_str = front.to_str().expect("fronts are UTF-8 paths");
            let holders = |claude_dir: bool| -> Vec<String> {
                match claude_dir {
                    true => live.iter().filter(|(cwd, _)| front.file_name().is_some_and(|name| *name == *claude_encode(cwd))).map(|(cwd, pid)| format!("claude {pid} in {cwd}")).collect(),
                    false => {
                        let mut by_comm: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
                        for (pid, comm, _) in pwds.iter().filter(|(.., pwd)| rebase(pwd, front_str, front_str).is_some()) {
                            by_comm.entry(comm).or_default().push(*pid);
                        }
                        by_comm.into_iter().map(|(comm, pids)| match pids.as_slice() {
                            [pid] => format!("{comm} {pid}"),
                            pids => format!("{comm} ×{}", pids.len()),
                        }).collect()
                    }
                }
            };
            if front.parent() == Some(claude_projects.as_path()) {
                match holders(true).as_slice() {
                    [] => {
                        self.remove(&front, "redirect no live claude writes through");
                        self.remove(hop, format_args!("hop of {}", front.display()));
                    }
                    holders => self.report(true, format_args!("{} still written by {}", front.display(), holders.join(", "))),
                }
                continue;
            }
            if fs::symlink_metadata(&front).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                self.remove(hop, format_args!("orphaned, {} is gone", front.display()));
                continue;
            }
            let last_follow = (|| -> io::Result<(SystemTime, bool)> {
                if !entry.file_type().is_symlink() {
                    return Err(io::Error::other("hop is not a symlink"));
                }
                let target = fs::read_link(&front)?;
                if target != hop {
                    return Err(io::Error::other(format!("{} points to {}, not the hop", front.display(), target.display())));
                }
                let meta = fs::symlink_metadata(hop)?;
                Ok((meta.accessed()?, meta.accessed()? > meta.modified()?)) // a symlink's mtime is its creation, the move
            })();
            match last_follow {
                Ok((followed, _)) if let Some(days) = self.unused_days(followed, self.cfg.horizon_long) => {
                    self.remove(&front, format_args!("redirect unfollowed {days}d"));
                    self.remove(hop, format_args!("hop of {}", front.display()));
                }
                Ok((followed, true)) => match holders(false).as_slice() {
                    [] => self.report(true, format_args!("{} was followed {}d ago: something still points at the old path, or globbed through it", front.display(), days_since(followed))),
                    holders => self.report(true, format_args!("{} was followed {}d ago, and {} still started under it", front.display(), days_since(followed), holders.join(", "))),
                },
                Ok((_, false)) => {}
                Err(e) => self.report(true, format_args!("keeping redirect {}: {e}", hop.display())),
            }
        }
    }

    /// kache reuses a crate across repos only when its whole dependency closure resolved alike, so every active v_flakes repo updates in the same run
    fn align_lockfiles(&self) {
        if self.verbosity >= 2 {
            println!("\x1b[34mAligning lockfiles of v_flakes repos used in the last {}\x1b[0m", self.cfg.horizon_long);
        }
        let mut repos = vec![];
        for root in PROJECT_ROOTS.map(|d| self.home.join(d)) {
            let mut walk = WalkDir::new(&root).into_iter();
            while let Some(entry) = walk.next() {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) if e.io_error().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) && e.depth() == 0 => break, // `clean` reports a missing root
                    Err(e) => {
                        self.report(true, e);
                        continue;
                    }
                };
                if !entry.file_type().is_dir() {
                    continue;
                }
                if entry.file_name().to_str().is_some_and(|n| n.starts_with('.') || n == "target" || n == "node_modules") {
                    walk.skip_current_dir(); // dot-dirs hold others' checkouts: CARGO_HOME's git deps, agents' worktrees
                    continue;
                }
                if entry.path().join(".git").exists() {
                    walk.skip_current_dir();
                    repos.push(entry.into_path());
                }
            }
        }
        let mut features: BTreeMap<(String, String), BTreeMap<Vec<String>, Vec<String>>> = BTreeMap::new();
        for repo in repos {
            doing(format_args!("checking {}", repo.display()));
            match fs::read_to_string(repo.join("flake.nix")) {
                Ok(flake) if flake.contains("v_flakes") => {}
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    self.report(true, format_args!("{}: {e}", repo.display()));
                    continue;
                }
            }
            if self.project_last_use(&repo, false).is_none_or(|t| self.unused_days(t, self.cfg.horizon_long).is_some()) {
                continue;
            }
            let name = repo.strip_prefix(&self.home).expect("walked from under $HOME").display().to_string();
            let git = || {
                let mut git = Command::new("git");
                git.arg("-C").arg(&repo);
                git
            };
            let tracked = match git().args(["ls-files", "--", "Cargo.lock", "*/Cargo.lock"]).output() {
                Ok(o) if o.status.success() => String::from_utf8(o.stdout).expect("git prints paths as given"),
                Ok(o) => {
                    self.report(true, format_args!("{name}: git ls-files: {}", String::from_utf8_lossy(&o.stderr).trim()));
                    continue;
                }
                Err(e) => {
                    self.report(true, format_args!("{name}: git ls-files: {e}"));
                    continue;
                }
            };
            let locks: Vec<&str> = tracked.lines().filter(|l| l.matches('/').count() <= 1).collect(); // the root or a cargoRoot, not test fixtures
            if locks.is_empty() {
                continue;
            }
            let paths: Vec<&str> = locks.iter().copied().chain(["flake.lock"]).collect();
            match git().args(["status", "--porcelain", "--"]).args(&paths).output() {
                Ok(o) if o.status.success() && o.stdout.is_empty() => {}
                Ok(o) if o.status.success() => {
                    self.report(false, format_args!("{name}: skipped, lockfiles have uncommitted changes"));
                    continue;
                }
                other => {
                    self.report(true, format_args!("{name}: git status: {other:?}"));
                    continue;
                }
            }

            let flake_lock = match fs::read_to_string(repo.join("flake.lock")) {
                Ok(lock) => serde_json::from_str::<Value>(&lock).unwrap_or_else(|e| panic!("{name}/flake.lock: {e}")),
                Err(e) => {
                    self.report(true, format_args!("{name}/flake.lock: {e}"));
                    continue;
                }
            };
            let pins_v_flakes = !flake_lock["nodes"]["root"]["inputs"]["v_flakes"].is_null(); // v_flakes itself names the word without the input

            match self.dry_run {
                true => self.report(false, format_args!("would cargo update{} in {name}", if pins_v_flakes { " + nix flake update v_flakes" } else { "" })),
                false => {
                    for lock in &locks {
                        self.run(Command::new("cargo").arg("update").env("RUSTC_WRAPPER", "").current_dir(repo.join(lock).parent().expect("a file path"))); // resolving needs no wrapper, and a repo's committed config may name one that is not installed
                    }
                    if pins_v_flakes {
                        self.run(Command::new("nix").args(["flake", "update", "v_flakes"]).current_dir(&repo));
                    }
                    match git().args(["diff", "--quiet", "--"]).args(&paths).status().map(|s| s.code()) {
                        Ok(Some(0)) => {}
                        Ok(Some(1)) => {
                            if self.run(git().args(["commit", "-m", "chore: align lockfiles across repos", "--"]).args(&paths)) {
                                self.report(false, format_args!("{name}: lockfiles updated and committed"));
                            }
                        }
                        other => self.report(true, format_args!("{name}: git diff: {other:?}")),
                    }
                }
            }

            if self.verbosity >= 3 {
                for lock in &locks {
                    let dir = repo.join(lock).parent().expect("a file path").to_path_buf();
                    let out = match Command::new("cargo").args(["metadata", "--format-version", "1", "--locked"]).env("RUSTC_WRAPPER", "").current_dir(&dir).stderr(Stdio::inherit()).output() {
                        Ok(o) if o.status.success() => o.stdout,
                        other => {
                            self.report(true, format_args!("{}: cargo metadata: {:?}", dir.display(), other.map(|o| o.status)));
                            continue;
                        }
                    };
                    let meta: Value = serde_json::from_slice(&out).expect("cargo metadata prints JSON");
                    let registry: HashMap<&str, (&str, &str)> = meta["packages"]
                        .as_array()
                        .expect("cargo metadata v1 lists packages")
                        .iter()
                        .filter(|p| p["source"].as_str().is_some_and(|s| s.starts_with("registry+")))
                        .map(|p| (p["id"].as_str().unwrap(), (p["name"].as_str().unwrap(), p["version"].as_str().unwrap())))
                        .collect();
                    for node in meta["resolve"]["nodes"].as_array().expect("not --no-deps, so resolve is there") {
                        let Some(&(krate, version)) = registry.get(node["id"].as_str().unwrap()) else { continue };
                        let mut set: Vec<String> = node["features"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_owned()).collect();
                        set.sort();
                        features.entry((krate.to_owned(), version.to_owned())).or_default().entry(set).or_default().push(name.clone());
                    }
                }
            }
        }

        if self.verbosity >= 3 {
            let diverging: Vec<_> = features.iter().filter(|(_, sets)| sets.len() > 1).collect();
            println!("\x1b[34m{} crate versions resolve with different features across repos, so each feature set builds separately\x1b[0m", diverging.len());
            for ((krate, version), sets) in diverging {
                println!("  {krate} {version}");
                for (set, repos) in sets {
                    println!("    [{}] {}", set.join(","), repos.join(" "));
                }
            }
        }
    }

    fn check_cargo_nix_shadows(&self) {
        let cargo_bin = self.home.join(".cargo/bin");

        let nix_dirs: &[&str] = &[
            "/home/v/.nix-profile/bin",
            "/run/current-system/sw/bin",
            "/home/v/.local/state/nix/profile/bin",
            "/etc/profiles/per-user/v/bin",
        ];

        let entries = match fs::read_dir(&cargo_bin) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return self.report(false, "No cargo/nix binary shadows"),
            Err(e) => return self.report(true, format_args!("{}: {e}", cargo_bin.display())),
        };

        let mut conflicts = vec![];
        for entry in entries {
            let name = match entry {
                Ok(entry) => entry.file_name().to_string_lossy().into_owned(),
                Err(e) => {
                    self.report(true, format_args!("{}: {e}", cargo_bin.display()));
                    continue;
                }
            };
            let nix_match = nix_dirs.iter().any(|nix_dir| {
                let nix_path = PathBuf::from(nix_dir).join(&name);
                if !nix_path.exists() {
                    return false;
                }
                let real = fs::canonicalize(&nix_path).unwrap_or_else(|e| panic!("{}: {e}", nix_path.display()));
                // Rustup shims appear in nix because rustup itself is nix-managed — not a real conflict.
                !real.to_string_lossy().contains("-rustup-")
            });
            if nix_match {
                conflicts.push(name);
            }
        }

        conflicts.sort();
        if conflicts.is_empty() {
            self.report(false, "No cargo/nix binary shadows");
        }
        for name in &conflicts {
            self.report(true, format_args!("cargo shadow: `{name}` exists in ~/.cargo/bin but is also provided by nix — remove the cargo-installed copy"));
        }
    }
}

/// `last_use` is the newest of files' max(atime, mtime) and dirs' mtime: readdir bumps dir atime, our own walks included.
/// Dirs under a CACHEDIR.TAG don't count: entries leave a cache by eviction (`cargo sweep`), which isn't use. Nor does the root: `cargo clean` and our own removals of artefacts bump it.
/// `reads`: whether reading a file counts as using it. Any content scan (rg, an indexer, kache over targets) refreshes atimes, so only a cache, whose hits are reads, takes it.
fn unit(path: PathBuf, reads: bool) -> io::Result<Unit> {
    let (mut last_use, mut bytes) = (UNIX_EPOCH, 0);
    let mut caches: Vec<PathBuf> = Vec::new(); // a stack: the walk is depth-first
    for entry in WalkDir::new(&path).follow_root_links(false) {
        let entry = entry?;
        let meta = entry.metadata()?;
        while caches.last().is_some_and(|c| !entry.path().starts_with(c)) {
            caches.pop();
        }
        if meta.is_dir() && entry.path().join("CACHEDIR.TAG").try_exists()? {
            caches.push(entry.path().to_owned());
        }
        let used = match (meta.is_dir(), reads) {
            (true, _) if entry.depth() == 0 || !caches.is_empty() => UNIX_EPOCH,
            (false, true) => meta.modified()?.max(meta.accessed()?),
            _ => meta.modified()?,
        };
        last_use = last_use.max(used);
        bytes += meta.blocks() * 512;
    }
    Ok(Unit { path, last_use, bytes })
}

fn cargo_target(dir: &Path) -> bool {
    fs::read_to_string(dir.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.contains("created by cargo"))
}

/// `result` is a name only a link into the store claims: a real dir holding it is a project's own state
fn is_artefact(entry: &walkdir::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    match entry.file_type() {
        t if t.is_symlink() => (name == "result" || name.starts_with("result-")) && fs::read_link(entry.path()).is_ok_and(|to| to.starts_with("/nix/store")),
        t if t.is_dir() => matches!(&*name, "node_modules" | ".next" | ".turbo") || cargo_target(entry.path()),
        _ => false,
    }
}

/// `(pid, comm, $PWD)` per process: a shell keeps the cwd it was started in by name, so it resolves through a redirect on every relative lookup
fn logical_cwds() -> Vec<(u32, String, String)> {
    let mut found = vec![];
    for entry in fs::read_dir("/proc").expect("procfs is mounted") {
        let entry = entry.expect("procfs lists without error");
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue }; // not a process dir
        let read = |f: &str| fs::read(entry.path().join(f));
        let (environ, comm) = match (read("environ"), read("comm")) {
            (Ok(environ), Ok(comm)) => (environ, comm),
            (Err(e), _) | (_, Err(e)) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) || e.raw_os_error() == Some(3) => continue, // exited since listing (ESRCH), or another user's, which cannot hold our moves
            (Err(e), _) | (_, Err(e)) => panic!("/proc/{pid}: {e}"),
        };
        if let Some(pwd) = environ.split(|b| *b == 0).find_map(|var| var.strip_prefix(b"PWD=")) {
            found.push((pid, String::from_utf8_lossy(&comm).trim_end().to_owned(), String::from_utf8_lossy(pwd).into_owned()));
        }
    }
    found
}

fn days_since(t: SystemTime) -> u64 {
    t.elapsed().map_or(0, |e| e.as_secs() / 86400) // Err: in the future, so in use
}

/// the `projects/` dir name claude gives a cwd
fn claude_encode(path: &str) -> String {
    path.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// `path` re-rooted from `from` onto `to`, if it lies under `from`
fn rebase(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = path.strip_prefix(from)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

/// A real path under `dir` whose encoding is `encoded`, or starts with it at a `-` boundary; `from` itself is a redirect by now, which this skips.
fn alike_encoded(dir: &Path, encoded: &str) -> Option<PathBuf> {
    let encoded = encoded.strip_prefix('-').expect("encodes an absolute path");
    for entry in fs::read_dir(dir).ok()? { // unreadable: nothing claude ran in
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = claude_encode(&entry.file_name().to_string_lossy());
        if name == encoded || name.starts_with(&format!("{encoded}-")) {
            return Some(entry.path());
        }
        if let Some(rest) = encoded.strip_prefix(&name).filter(|rest| rest.starts_with('-'))
            && let Some(alike) = alike_encoded(&entry.path(), rest)
        {
            return Some(alike);
        }
    }
    None
}
