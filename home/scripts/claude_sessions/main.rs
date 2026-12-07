#!/home/v/nix/home/scripts/nix-run-cached
---cargo
[package]
name = "claude_sessions"
edition = "2024"

[dependencies]
ask_llm = { version = "3.11", default-features = false }
tokio = { version = "1", features = ["rt", "time", "net"] }
futures = "0.3"
clap = { version = "4.5.49", features = ["derive"] }
chrono = { version = "0.4", default-features = false, features = ["alloc"] }
colored = "2"
regex = "1"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
libc = "0.2"

[dev-dependencies]
insta = "1"
---

use clap::Parser;
use colored::Colorize;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Parser)]
#[command(about = "Track state of Claude Code processes in tmux windows")]
struct Args {
    /// Compact output: hide todos and session summaries
    #[arg(short, long)]
    compact: bool,

    /// fzf picker rows: `name:window <title>` and state only
    #[arg(long, conflicts_with = "compact")]
    fzf: bool,

    /// JSON output for eww integration
    #[arg(short, long)]
    json: bool,

    /// Emit Pango markup (for eww labels) instead of ANSI terminal colors.
    /// eww is a GTK surface, not a terminal — ANSI escapes are inert there, so
    /// attention-coloring has to ride in as <span foreground=...> tags instead.
    #[arg(long)]
    markup: bool,

    /// Judge closing reports with a 3-way majority vote instead of one LLM sample
    #[arg(long)]
    vote: bool,

    /// Render the rows the last poll cached, without probing tmux (no header)
    #[arg(long)]
    cached: bool,

    /// Prefix each row with its `$session_id:@window_id` and a tab (for fzf_session.sh)
    #[arg(long, requires = "cached")]
    targets: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodoItem {
    status: String,
    active_form: String,
}

/// A Finished pane whose transcript hasn't been touched in this long is Done.
const DONE_AFTER: std::time::Duration = std::time::Duration::from_secs(45 * 60);
const FREEZE_AFTER: std::time::Duration = std::time::Duration::from_secs(2 * 60); // outlasts the active↔finished flip-flop between tool calls
const HIBERNATE_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60); // out of sight and transcript-idle; a wake costs ~5 s of startup

// The eww palette, named by how loudly a cell should grab me — not by what the
// cell means. The `error` state draws in COLOR_WARN and that's correct: errors
// here surface while I'm already looking at the pane, so they rank below a
// session that's BLOCKED on me. Importance is the axis, nomenclature isn't.
const COLOR_ERROR: &str = "#ff6565";
const COLOR_WARN: &str = "#ba6e3d";
const COLOR_INFO_ACTIVE: &str = "#68d4ff";
/// COLOR_INFO_ACTIVE darkened: still working, just not in the foreground.
const COLOR_INFO_ONGOING: &str = "#3f8aa8";
const COLOR_INFO_NEGATIVE: &str = "#ffffff";
/// oklch(0.85 0.06 142) — green with chroma pulled near grey, visible without popping.
const COLOR_INFO_GOOD: &str = "#b8d8b4";
/// oklch(0.8 0.09 95) — between COLOR_INFO_GOOD and COLOR_WARN: nothing broke, but the next move is mine.
const COLOR_INFO_ANSWERED: &str = "#d0be79";
const COLOR_DEBUG: &str = "#000000";
const COLOR_TRACE: &str = "#6b6b6b";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ClaudeState {
    Empty,    // No claude running (shell prompt)
    Active,   // Claude is processing (spinner visible)
    Planning, // Active, with plan mode on
    Finished, // Claude waiting for input (> prompt, no spinner)
    Done,     // Finished, but untouched for over DONE_AFTER — a stale wait, not a fresh one
    Draft,    // User is typing a message (bypass permissions prompt visible)
    Question, // Claude is asking a question (numbered options visible)
    Accept,   // Question asking to approve a written plan
    Merge,    // Question asking to merge a PR
    Input,    // User has typed text into the live input box (not yet sent)
    Error,    // Claude hit an error (rate limit, panic, etc.)
    Limit,    // Session usage limit hit ("You've hit your session limit · resets ...")
    Interrupted, // Turn cut short — aborted by the user (esc), or its process died mid-turn
    Stuck,    // Finished, but its closing report says the work didn't land (see mod report)
    Answered, // Finished, but its closing report answers a question I now have to act on
    Partial,  // Finished, but its closing report says part of the work was skipped
    Ongoing,  // Turn ended, but a background shell it spawned is still running
}

impl ClaudeState {
    /// The pane's Finished reading flip-flops between tool calls; the transcript
    /// verdict is authoritative, active todos are the fallback when it abstains.
    /// Lives here (not inline in get_claude_windows) so the fixture tests replay
    /// the exact production deliberation.
    fn refine_finished(tail: Option<Tail>, has_active_todos: bool, plan_mode: bool) -> ClaudeState {
        let working = match tail {
            Some(Tail::Died) => return ClaudeState::Interrupted,
            Some(Tail::Working) => true,
            Some(Tail::Idle) => false,
            None => has_active_todos,
        };
        if working {
            if plan_mode { ClaudeState::Planning } else { ClaudeState::Active }
        } else {
            ClaudeState::Finished
        }
    }

    /// Nothing moves in the process until I act on it, so it may sit frozen while out of sight.
    fn awaits_me(&self) -> bool {
        match self {
            ClaudeState::Finished
            | ClaudeState::Done
            | ClaudeState::Draft
            | ClaudeState::Question
            | ClaudeState::Accept
            | ClaudeState::Merge
            | ClaudeState::Input
            | ClaudeState::Interrupted
            | ClaudeState::Stuck
            | ClaudeState::Answered
            | ClaudeState::Partial => true,
            ClaudeState::Empty // may still be booting, a prompt arg not yet sent
            | ClaudeState::Active
            | ClaudeState::Planning
            | ClaudeState::Ongoing
            | ClaudeState::Error // retries on its own
            | ClaudeState::Limit => false, // claude-accounts.mjs may rotate and resume it
        }
    }

    /// All that's left of it is in its transcript, so it may exit and be resumed.
    fn hibernates(&self) -> bool {
        matches!(
            self,
            ClaudeState::Finished | ClaudeState::Done | ClaudeState::Interrupted | ClaudeState::Stuck | ClaudeState::Answered | ClaudeState::Partial
        )
    }

    fn as_str(&self) -> &'static str {
        match self {
            ClaudeState::Empty => "empty",
            ClaudeState::Active => "active",
            ClaudeState::Planning => "planning",
            ClaudeState::Finished => "finished",
            ClaudeState::Done => "done",
            ClaudeState::Draft => "draft",
            ClaudeState::Question => "question",
            ClaudeState::Accept => "accept?",
            ClaudeState::Merge => "merge?",
            ClaudeState::Input => "input",
            ClaudeState::Error => "error",
            ClaudeState::Limit => "limit",
            ClaudeState::Interrupted => "interrupted",
            ClaudeState::Stuck => "stuck",
            ClaudeState::Answered => "answered",
            ClaudeState::Partial => "partial",
            ClaudeState::Ongoing => "ongoing",
        }
    }
}

impl From<report::Verdict> for ClaudeState {
    fn from(v: report::Verdict) -> Self {
        match v {
            report::Verdict::Finished => ClaudeState::Finished,
            report::Verdict::Answered => ClaudeState::Answered,
            report::Verdict::Partial => ClaudeState::Partial,
            report::Verdict::Stuck => ClaudeState::Stuck,
        }
    }
}

#[derive(Debug)]
struct ClaudeWindow {
    session: String,
    window_index: u32,
    target_id: String,
    state: ClaudeState,
    /// A claude process is live in the pane. Distinguishes a fresh-but-real
    /// session (Empty state, welcome screen) from a claude-NAMED window that's
    /// just sitting at a shell — only the latter get deduped away in main().
    claude_running: bool,
    /// The window is current in an attached session.
    visible: bool,
    /// Since the pane was last seen (`@claude_seen`); None if never.
    hidden_for: Option<std::time::Duration>,
    pane: PaneIo,
    /// Its claude exited to free its RAM; fish's `claude` loop waits on `pane.mark` to resume it.
    hibernated: bool,
    live: Option<LiveClaude>,
    scope: Option<PathBuf>,
    idle_for: Option<std::time::Duration>,
    active_todo: Option<String>,
    draft_content: Option<String>,
    summary: Option<String>,
    model: Option<String>,
    /// Context size of the last turn, in tokens (see context_tokens)
    context: Option<u64>,
    /// Closing-report votes cast for the shown state, out of the samples drawn
    votes: Option<(usize, usize)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionEntry {
    name: String,
    window_index: u32,
    /// `$session_id:@window_id`; survives renames and reindexing
    target_id: String,
    state: ClaudeState,
    active_todo: Option<String>,
    draft_content: Option<String>,
    summary: Option<String>,
    model: Option<String>,
    /// Context size of the last turn, in tokens (see context_tokens)
    context: Option<u64>,
    /// Closing-report votes cast for the shown state, out of the samples drawn
    votes: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Compact,
    Full,
    Fzf,
}

impl From<&Args> for View {
    fn from(args: &Args) -> Self {
        match (args.compact, args.fzf) {
            (true, _) => View::Compact,
            (_, true) => View::Fzf,
            _ => View::Full,
        }
    }
}

#[derive(Debug)]
struct Sessions {
    entries: Vec<SessionEntry>,
    view: View,
    markup: bool,
}

impl Sessions {
    fn new(view: View, markup: bool) -> Self {
        Self {
            entries: Vec::new(),
            view,
            markup,
        }
    }

    fn add(&mut self, entry: SessionEntry) {
        self.entries.push(entry);
    }

    fn sort(&mut self) {
        self.entries.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

impl fmt::Display for Sessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.entries.is_empty() {
            return Ok(());
        }

        // Calculate max lengths for alignment
        let max_name_len = self
            .entries
            .iter()
            .map(|e| {
                // In non-compact mode, name includes ":window_index"
                let base_name_len = if self.view == View::Compact {
                    e.name.len()
                } else {
                    e.name.len() + 1 + e.window_index.to_string().len() // +1 for ":"
                };
                if self.view == View::Compact {
                    base_name_len
                } else {
                    // Include summary in length calculation
                    let summary_len = e.summary.as_ref().map(|s| s.len() + 3).unwrap_or(0); // +3 for " <>"
                    base_name_len + summary_len
                }
            })
            .max()
            .unwrap_or(0);

        let max_state_len = self
            .entries
            .iter()
            .map(|e| e.state.as_str().len())
            .max()
            .unwrap_or(0);

        // Model column width (full view only); 0 when nothing carries a model.
        let max_model_len = if self.view != View::Full {
            0
        } else {
            self.entries
                .iter()
                .filter_map(|e| e.model.as_ref().map(|m| m.len()))
                .max()
                .unwrap_or(0)
        };

        let max_context_len = if self.view != View::Full {
            0
        } else {
            self.entries
                .iter()
                .filter_map(|e| e.context.map(|c| format_tokens(c).len()))
                .max()
                .unwrap_or(0)
        };

        let max_votes_len = if self.view != View::Full {
            0
        } else {
            self.entries
                .iter()
                .filter_map(|e| e.votes.map(|(k, n)| format!("{k}/{n}").len()))
                .max()
                .unwrap_or(0)
        };

        for (i, entry) in self.entries.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }

            // Build the name with window index (non-compact) and optional summary
            let display_name = if self.view == View::Compact {
                entry.name.clone()
            } else {
                let name_with_index = format!("{}:{}", entry.name, entry.window_index);
                match &entry.summary {
                    Some(summary) => format!("{} <{}>", name_with_index, summary),
                    None => name_with_index,
                }
            };

            // Pad state string manually since colored strings mess up format width.
            // Pad to VISIBLE width first; coloring (ANSI or Pango span) is applied
            // after, so it never participates in width math.
            let state_str = entry.state.as_str();
            let padded_state = format!("{:width$}", state_str, width = max_state_len);
            let votes_prefix = if max_votes_len > 0 {
                let cell = entry.votes.map(|(k, n)| format!("{k}/{n}")).unwrap_or_default();
                format!("{:>width$} ", cell, width = max_votes_len)
            } else {
                String::new()
            };

            // Model column (full view only). Padded to the widest model so the
            // trailing todo/draft/question stays aligned; empty when no session
            // reports a model at all.
            let padded_model = (max_model_len > 0).then(|| {
                format!("{:width$}", entry.model.as_deref().unwrap_or(""), width = max_model_len)
            });

            // Right-aligned so the magnitudes line up ("12k" under "180k").
            let padded_context = (max_context_len > 0).then(|| {
                let cell = entry.context.map(format_tokens).unwrap_or_default();
                format!("{:>width$}", cell, width = max_context_len)
            });

            // The name column is likewise padded to visible width before any
            // escaping — Pango escaping changes byte length but not glyph count,
            // so escaping after padding keeps the columns aligned.
            let padded_name = format!("{:width$}", display_name, width = max_name_len);

            // Trailing per-state content (todo / draft / question), if any.
            let trailing = if self.view != View::Full {
                None
            } else {
                match entry.state {
                    ClaudeState::Active | ClaudeState::Planning => Some(match &entry.active_todo {
                        Some(todo) => format!("[{}]", todo),
                        None => "[]".to_string(),
                    }),
                    ClaudeState::Draft => Some(match &entry.draft_content {
                        Some(draft) => format!("> {}", draft),
                        None => "> ".to_string(),
                    }),
                    ClaudeState::Question => Some("?".to_string()),
                    ClaudeState::Accept => Some("p".to_string()),
                    ClaudeState::Merge => Some("m".to_string()),
                    _ => None,
                }
            };

            if self.markup {
                // eww/GTK path: escape every literal segment for Pango, then wrap
                // the state cell in a <span> only for the states that warrant
                // grabbing my eye. Attention priority, NOT prettiness:
                //   question -> COLOR_ERROR: a session is BLOCKED on me, nothing
                //               moves until I act — highest visual urgency. stuck
                //               rides along: same demand, it just phrased it in
                //               prose instead of a selector.
                //   error    -> COLOR_WARN: real, but errors here mostly surface
                //               during hands-on interaction, so I'm already looking
                //               — deliberately ranked below question. interrupted
                //               rides along: work left on the table, not blocked mid-flight.
                //   active/planning -> COLOR_INFO_ACTIVE: healthy "it's working" signal,
                //               informational, lowest of the three. ongoing -> its
                //               darker COLOR_INFO_ONGOING: turn over, a background shell still running.
                //   limit    -> COLOR_INFO_NEGATIVE: wedged on the usage clock — nothing
                //               to act on, but worth seeing at a glance.
                //   finished -> COLOR_INFO_GOOD. answered and partial -> COLOR_INFO_ANSWERED.
                // Every other state stays uncolored — no span, no noise.
                let state_cell = match entry.state {
                    ClaudeState::Question | ClaudeState::Accept | ClaudeState::Merge | ClaudeState::Stuck => {
                        format!("<span foreground=\"{COLOR_ERROR}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Limit | ClaudeState::Input => {
                        format!("<span foreground=\"{COLOR_INFO_NEGATIVE}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Error | ClaudeState::Interrupted => {
                        format!("<span foreground=\"{COLOR_WARN}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Active | ClaudeState::Planning => {
                        format!("<span foreground=\"{COLOR_INFO_ACTIVE}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Ongoing => {
                        format!("<span foreground=\"{COLOR_INFO_ONGOING}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Finished => {
                        format!("<span foreground=\"{COLOR_INFO_GOOD}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Answered | ClaudeState::Partial => {
                        format!("<span foreground=\"{COLOR_INFO_ANSWERED}\">{}</span>", pango_escape(&padded_state))
                    }
                    ClaudeState::Done => {
                        format!("<span foreground=\"{COLOR_TRACE}\">{}</span>", pango_escape(&padded_state))
                    }
                    _ => pango_escape(&padded_state),
                };
                write!(f, "{}  {}{}", pango_escape(&padded_name), votes_prefix, state_cell)?;
                if let Some(c) = &padded_context {
                    write!(f, "  <span foreground=\"{}\">{}</span>", context_color(entry.context), pango_escape(c))?;
                }
                if let Some(m) = &padded_model {
                    write!(f, "  {}", pango_escape(m))?;
                }
                if let Some(t) = trailing {
                    write!(f, "  {}", pango_escape(&t))?;
                }
            } else {
                // Terminal path: ANSI colors via `colored`, unchanged.
                let colored_state = match entry.state {
                    ClaudeState::Active | ClaudeState::Planning => padded_state.blue(),
                    ClaudeState::Finished => padded_state.green(),
                    ClaudeState::Answered | ClaudeState::Partial => padded_state.truecolor(0xd0, 0xbe, 0x79),
                    ClaudeState::Done => padded_state.bright_black(),
                    ClaudeState::Empty => padded_state.yellow(),
                    ClaudeState::Draft => padded_state.cyan(),
                    ClaudeState::Question | ClaudeState::Accept | ClaudeState::Merge | ClaudeState::Stuck => padded_state.magenta(),
                    ClaudeState::Ongoing => padded_state.truecolor(0x3f, 0x8a, 0xa8),
                    ClaudeState::Error | ClaudeState::Interrupted => padded_state.red(),
                    ClaudeState::Limit | ClaudeState::Input => padded_state.white(),
                };
                write!(f, "{}  {}{}", padded_name, votes_prefix, colored_state)?;
                if let Some(c) = &padded_context {
                    write!(f, "  {}", c.dimmed())?;
                }
                if let Some(m) = &padded_model {
                    write!(f, "  {}", m.dimmed())?;
                }
                if let Some(t) = trailing {
                    write!(f, "  {}", t)?;
                }
            }
        }
        Ok(())
    }
}

/// Auto-compact fires at `autoCompactWindow` in claude/settings.json.
/// ponytail: hardcoded, one grep away from the setting.
const COMPACT_WINDOW: u64 = 500_000;

fn format_tokens(t: u64) -> String {
    if t >= 1000 { format!("{}k", t / 1000) } else { t.to_string() }
}

/// Warm at 200k — where a session starts feeling its own weight — and red once
/// compaction is in sight; that's the only actionable moment in a context number.
fn context_color(tokens: Option<u64>) -> &'static str {
    match tokens {
        Some(t) if t >= COMPACT_WINDOW * 9 / 10 => COLOR_ERROR,
        Some(t) if t >= 200_000 => COLOR_WARN,
        _ => COLOR_TRACE,
    }
}

/// Escape text so Pango parses it as literal content, not markup. eww feeds the
/// label through Pango when markup is on, so any raw `<`, `>`, `&` in session
/// names, todos, or summaries (e.g. the `<summary>` brackets, `> draft`, `? q`)
/// would otherwise be read as broken tags and blank the whole label.
fn pango_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Get the child process PID of a shell (the claude process)
fn get_child_pid(shell_pid: u32) -> Option<u32> {
    // Not `pgrep -P`: this is called once per pane on a 1s poll, and each pgrep
    // walks all of /proc (cmdline+status+stat+environ+cgroup per process) to
    // answer a question the kernel already has indexed here.
    fs::read_to_string(format!("/proc/{shell_pid}/task/{shell_pid}/children"))
        .ok()?
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .min()
}

/// cgroup dir of the `systemd-run --scope` fish's `claude` wraps each claude in; None for one started outside it, which shares tmux's cgroup.
fn own_scope(shell_pid: u32) -> Option<PathBuf> {
    let pid = get_child_pid(shell_pid)?;
    let raw = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?; // exited mid-poll
    let path = raw.trim().strip_prefix("0::").expect("cgroup v2 only");
    let name = Path::new(path).file_name()?.to_str().expect("unit names are utf-8");
    name.starts_with(&format!("run-p{pid}-")).then(|| Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

/// Idle claudes keep allocating and GC-thrashing at 1-2.5 cores each; a frozen cgroup costs nothing and, unlike SIGSTOP,
/// leaves the shell's job control alone. Frozen, it still holds all its RAM, so one out of sight for HIBERNATE_AFTER exits
/// instead and fish's `claude` resumes it. `~/.config/tmux/claude_thaw.sh` wakes both on window switch, ahead of this poll.
/// Input that reaches a claude that can't read it is taken off its tty and retyped once it can: queued text and Enter
/// arrive as one chunk, which claude reads as a paste and doesn't submit.
fn sync_sleep(windows: &[ClaudeWindow]) {
    let knocking = std::cell::OnceCell::new(); // peer sockets with connections queued; `ss` only runs if asked
    for w in windows {
        if w.visible && (w.live.is_some() || w.hibernated) {
            tmux(&["set", "-p", "-t", &w.pane.id, "@claude_seen", &now_epoch().to_string()]);
        }
        let stash = PathBuf::from(format!("{}.input", w.pane.mark.display()));
        if w.hibernated {
            if !w.visible && queued_input(&w.pane.tty) == 0 {
                continue;
            }
            let typed = drain_input(&w.pane.tty);
            if !typed.is_empty() {
                let mut f = fs::OpenOptions::new().create(true).append(true).open(&stash).unwrap_or_else(|e| panic!("open {stash:?}: {e}"));
                std::io::Write::write_all(&mut f, &typed).unwrap_or_else(|e| panic!("write {stash:?}: {e}"));
            }
            wake(&w.pane.mark);
            continue;
        }
        let (Some(live), Some(scope)) = (&w.live, &w.scope) else { continue };
        let Ok(events) = fs::read_to_string(scope.join("cgroup.events")) else { continue }; // exited since own_scope
        let frozen = events.lines().any(|l| l == "frozen 1");
        let knocked = queued_input(&w.pane.tty) > 0 || live.registry.socket.as_ref().is_some_and(|s| knocking.get_or_init(queued_peers).contains(s));
        if frozen && knocked {
            let typed = drain_input(&w.pane.tty);
            set_frozen(scope, false);
            retype(&w.pane.id, &typed);
            continue;
        }
        if !frozen && live.registry.status.as_deref() == Some("idle") && stash.exists() {
            let typed = fs::read(&stash).unwrap_or_else(|e| panic!("read {stash:?}: {e}"));
            fs::remove_file(&stash).unwrap_or_else(|e| panic!("rm {stash:?}: {e}"));
            retype(&w.pane.id, &typed);
            continue;
        }
        if knocked || w.pane.mark.exists() {
            continue; // reading input, or on its way out to hibernation
        }
        if !w.visible && let Some(flags) = hibernation_flags(w, live) {
            let state = serde_json::to_value(w.state).expect("ClaudeState serializes").as_str().expect("ClaudeState serializes to a string").to_string();
            let rec = [live.registry.session_id.clone(), live.transcript.to_str().expect("transcript paths are utf-8").to_string(), state]
                .into_iter()
                .chain(flags)
                .collect::<Vec<_>>()
                .join("\0");
            fs::create_dir_all(w.pane.mark.parent().expect("mark sits in a dir")).expect("create claude-hibernate dir");
            let tmp = PathBuf::from(format!("{}.tmp", w.pane.mark.display()));
            fs::write(&tmp, rec).unwrap_or_else(|e| panic!("write {tmp:?}: {e}"));
            fs::rename(&tmp, &w.pane.mark).unwrap_or_else(|e| panic!("rename {tmp:?}: {e}")); // fish reads it whole the moment claude exits
            if frozen {
                set_frozen(scope, false);
            }
            if unsafe { libc::kill(live.pid as i32, libc::SIGTERM) } != 0 {
                let e = std::io::Error::last_os_error();
                assert_eq!(e.raw_os_error(), Some(libc::ESRCH), "SIGTERM {}: {e}", live.pid);
                fs::remove_file(&w.pane.mark).unwrap_or_else(|e| panic!("rm {:?}: {e}", w.pane.mark)); // it exited on its own: nobody will wait on the marker
            }
            continue;
        }
        let want = !w.visible && w.state.awaits_me() && w.idle_for.is_some_and(|d| d >= FREEZE_AFTER);
        if want != frozen {
            set_frozen(scope, want);
        }
    }
}

/// The resume flags for a claude that may hibernate now; None while anything it holds would die with it.
fn hibernation_flags(w: &ClaudeWindow, live: &LiveClaude) -> Option<Vec<String>> {
    let long = |d: Option<std::time::Duration>| d.is_none_or(|d| d >= HIBERNATE_AFTER);
    if !(w.state.hibernates() && long(w.hidden_for) && w.idle_for.is_some_and(|d| d >= HIBERNATE_AFTER) && live.registry.status.as_deref() == Some("idle")) {
        return None;
    }
    // only fish's `claude` loop resumes it; launched any other way it would just exit
    let environ = fs::read(format!("/proc/{}/environ", live.pid)).ok()?; // exited mid-poll
    let mark = environ.split(|&b| b == 0).find_map(|kv| kv.strip_prefix(b"CLAUDE_HIBERNATE_MARK="))?;
    assert_eq!(Path::new(std::str::from_utf8(mark).expect("paths are utf-8")), w.pane.mark, "fish's `claude` and claude_sessions disagree on the marker path");
    // the relaunch runs in the dir it started in, which the transcript is filed under
    if path_to_project_name(&live.registry.cwd) != live.transcript.parent().and_then(|p| p.file_name()).expect("transcripts sit in a project dir").to_string_lossy() {
        return None;
    }
    let flags = resume_flags(&fs::read(format!("/proc/{}/cmdline", live.pid)).ok()?)?; // exited mid-poll
    let since = (live.registry.started_at_ms / 1000) as i64;
    (!arms_timers(&live.transcript, since)).then_some(flags)
}

/// Flags fish's `claude` loop sets anew from the transcript (or drops), by how many values each takes; `--resume` may take none.
const RESUME_REPLACED: [(&str, usize); 8] =
    [("--session-id", 1), ("--resume", 1), ("-r", 1), ("--continue", 0), ("-c", 0), ("--model", 1), ("--effort", 1), ("--permission-mode", 1)];
/// Flags a resume carries over as they were, by how many values each takes (usize::MAX: until the next flag). Any other flag keeps the claude awake.
const RESUME_KEPT: [(&str, usize); 18] = [
    ("--append-system-prompt", 1),
    ("--system-prompt", 1),
    ("--settings", 1),
    ("--add-dir", usize::MAX),
    ("--mcp-config", usize::MAX),
    ("--strict-mcp-config", 0),
    ("--allowedTools", usize::MAX),
    ("--allowed-tools", usize::MAX),
    ("--disallowedTools", usize::MAX),
    ("--disallowed-tools", usize::MAX),
    ("--allow-dangerously-skip-permissions", 0),
    ("--fallback-model", 1),
    ("--agent", 1),
    ("--plugin-dir", 1),
    ("--verbose", 0),
    ("--chrome", 0),
    ("--no-chrome", 0),
    ("--ide", 0),
];

/// A claude's launch flags (`/proc/<pid>/cmdline`) less positionals, the opening prompt the transcript already holds, and
/// less RESUME_REPLACED. `--dangerously-skip-permissions` would force bypass over the mode the session was left in, so it
/// becomes the flag that only allows it.
fn resume_flags(cmdline: &[u8]) -> Option<Vec<String>> {
    let mut args = cmdline.strip_suffix(&[0]).expect("cmdline ends in NUL").split(|&b| b == 0).skip(1).map(|a| String::from_utf8_lossy(a).into_owned()).peekable();
    let mut flags = Vec::new();
    while let Some(a) = args.next() {
        if !a.starts_with('-') {
            continue;
        }
        if a == "--dangerously-skip-permissions" {
            flags.push("--allow-dangerously-skip-permissions".to_string());
            continue;
        }
        let (keep, arity) = match RESUME_REPLACED.iter().find(|(f, _)| *f == a) {
            Some(&(f, n)) => (false, if matches!(f, "--resume" | "-r") && args.peek().is_none_or(|v| v.starts_with('-')) { 0 } else { n }),
            None => (true, RESUME_KEPT.iter().find(|(f, _)| *f == a)?.1),
        };
        let mut values = Vec::new();
        while values.len() < arity && args.peek().is_some_and(|v| arity == 1 || !v.starts_with('-')) {
            values.push(args.next().expect("peeked"));
        }
        if keep {
            flags.push(a);
            flags.extend(values);
        }
    }
    Some(flags)
}

/// In-process timers (ScheduleWakeup, CronCreate) the claude started at `since` armed; they die with it.
fn arms_timers(transcript: &Path, since: i64) -> bool {
    let raw = fs::read_to_string(transcript).unwrap_or_else(|e| panic!("read {transcript:?}: {e}"));
    let wake_horizon = now_epoch() - 3600 - 60; // ScheduleWakeup clamps its delay to an hour
    raw.lines()
        .filter_map(|l| {
            let wakeup = l.contains(r#""name":"ScheduleWakeup","input""#);
            (wakeup || l.contains(r#""name":"CronCreate","input""#)).then_some((wakeup, l))
        })
        .any(|(wakeup, l)| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("transcript line isn't json ({transcript:?}): {e}"));
            let at = v["timestamp"].as_str().and_then(rfc3339_epoch).expect("transcript records carry a timestamp");
            at >= since && (!wakeup || at >= wake_horizon)
        })
}

fn set_frozen(scope: &Path, frozen: bool) {
    let unit = scope.file_name().expect("scope dir has a name").to_str().expect("unit names are utf-8");
    let verb = if frozen { "freeze" } else { "thaw" };
    let status = Command::new("systemctl").args(["--user", verb, unit]).status().expect("systemctl runs");
    assert!(status.success() || !scope.exists(), "systemctl --user {verb} {unit} failed");
}

fn tmux(args: &[&str]) {
    let status = Command::new("tmux").args(args).status().expect("tmux runs");
    assert!(status.success(), "tmux {args:?} failed");
}

/// Wakes fish's `claude` loop waiting on `mark`. Only the waker that wins the rename signals, so the loop, which waits once
/// per hibernation, never finds a stale signal later (same dance in claude_thaw.sh).
fn wake(mark: &Path) {
    match fs::rename(mark, format!("{}.woken", mark.display())) {
        Ok(()) => tmux(&["wait-for", "-S", &format!("claude-wake-{}", mark.file_name().expect("mark has a name").to_string_lossy())]),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} // another waker won
        Err(e) => panic!("rename {mark:?}: {e}"),
    }
}

/// None if the pane closed mid-poll. Never its controlling terminal, never blocking on an empty queue.
fn open_tty(tty: &Path) -> Option<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    match fs::OpenOptions::new().read(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(tty) {
        Ok(f) => Some(f),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("open {tty:?}: {e}"),
    }
}

/// Bytes waiting on the tty that nothing has read yet.
fn queued_input(tty: &Path) -> usize {
    use std::os::fd::AsRawFd;
    let Some(f) = open_tty(tty) else { return 0 };
    let mut n: libc::c_int = 0;
    assert_eq!(unsafe { libc::ioctl(f.as_raw_fd(), libc::FIONREAD, &mut n) }, 0, "FIONREAD {tty:?}: {}", std::io::Error::last_os_error());
    n as usize
}

fn drain_input(tty: &Path) -> Vec<u8> {
    let mut typed = Vec::new();
    let Some(mut f) = open_tty(tty) else { return typed };
    match f.read_to_end(&mut typed) {
        Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => panic!("read {tty:?}: {e}"),
        _ => typed,
    }
}

/// Listening sockets with connections queued: a frozen claude's peers are knocking.
fn queued_peers() -> HashSet<PathBuf> {
    let out = Command::new("ss").args(["-xlH"]).output().expect("ss runs");
    assert!(out.status.success(), "ss -xlH failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect(); // Netid State Recv-Q Send-Q Local Port Peer Port
            (f[2] != "0").then(|| PathBuf::from(f[4]))
        })
        .collect()
}

/// Types `bytes` back into the pane with Enter on its own, as claude reads live typing.
fn retype(pane: &str, bytes: &[u8]) {
    let send = |b: &[u8]| {
        let status = Command::new("tmux").args(["send-keys", "-t", pane, "-H"]).args(b.iter().map(|b| format!("{b:02x}"))).status().expect("tmux runs");
        assert!(status.success(), "tmux send-keys -t {pane} failed");
    };
    for chunk in bytes.split_inclusive(|&b| b == b'\r') {
        let text = chunk.strip_suffix(b"\r").unwrap_or(chunk);
        if !text.is_empty() {
            send(text);
        }
        if text.len() < chunk.len() {
            std::thread::sleep(std::time::Duration::from_millis(150));
            send(b"\r");
        }
    }
}

/// Get the CWD of a process from /proc
fn get_process_cwd(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{}/cwd", pid)).ok()
}

/// Convert a path to Claude's project path format
/// e.g., /home/v/s/todo -> -home-v-s-todo
fn path_to_project_name(path: &Path) -> String {
    path.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Find todo files matching a session ID and get todo status
/// Returns (has_active_todos, display_todo)
fn get_active_todo_from_session(session_id: &str) -> TodoResult {
    let home = match std::env::var("HOME") {
        Ok(h) => h,
        Err(_) => return TodoResult { has_active_todos: false, display_todo: None },
    };
    let todos_dir = PathBuf::from(home).join(".claude/todos");

    let entries = match fs::read_dir(&todos_dir) {
        Ok(e) => e,
        Err(_) => return TodoResult { has_active_todos: false, display_todo: None },
    };

    // Find todo files that start with this session ID
    let mut todo_files: Vec<_> = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let name_str = name.to_string_lossy();
            name_str.starts_with(session_id) && name_str.ends_with(".json")
        })
        .filter_map(|e| {
            let metadata = e.metadata().ok()?;
            let modified = metadata.modified().ok()?;
            Some((e.path(), modified))
        })
        .collect();

    // Sort by modification time, most recent first
    todo_files.sort_by(|a, b| b.1.cmp(&a.1));

    // Try each todo file until we find active todos
    for (path, _) in todo_files {
        let result = read_active_todo(&path);
        if result.has_active_todos {
            return result;
        }
    }

    TodoResult { has_active_todos: false, display_todo: None }
}

/// Result of reading a todo file
struct TodoResult {
    /// Whether any non-completed todos exist (session is active)
    has_active_todos: bool,
    /// The todo to display (in_progress, or first pending if no completed yet)
    display_todo: Option<String>,
}

/// Read a todo file and determine activity status
/// Returns (has_active_todos, display_todo)
/// - has_active_todos: true if any pending/in_progress todos exist
/// - display_todo: in_progress > first pending (if no completed) > None
fn read_active_todo(path: &Path) -> TodoResult {
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return TodoResult { has_active_todos: false, display_todo: None },
    };
    let todos: Vec<TodoItem> = match serde_json::from_str(&content) {
        Ok(t) => t,
        Err(_) => return TodoResult { has_active_todos: false, display_todo: None },
    };

    // Empty array means all todos were completed and cleared
    if todos.is_empty() {
        return TodoResult { has_active_todos: false, display_todo: None };
    }

    // Check if there are any non-completed todos (pending or in_progress)
    let has_active_todos = todos.iter().any(|t| t.status != "completed");

    // First priority: explicit in_progress
    if let Some(t) = todos.iter().find(|t| t.status == "in_progress") {
        return TodoResult {
            has_active_todos,
            display_todo: Some(t.active_form.clone()),
        };
    }

    // If any completed exist, Claude has started working through the list
    // but hasn't marked next as in_progress yet - don't show stale pending
    let has_completed = todos.iter().any(|t| t.status == "completed");
    if has_completed {
        return TodoResult { has_active_todos, display_todo: None };
    }

    // No completed yet = Claude just created the list, show first pending
    let display_todo = todos
        .iter()
        .find(|t| t.status == "pending")
        .map(|t| t.active_form.clone());

    TodoResult { has_active_todos, display_todo }
}

/// What the transcript's last message says about the turn — the deterministic
/// half of the flip-floppy active↔finished call the terminal can't make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    /// A pending tool_use, or a user message whose assistant reply hasn't landed.
    Working,
    /// A completed assistant turn, or a turn the user aborted.
    Idle,
    /// The turn never finished and never will: the process carrying it is gone.
    /// Two witnesses, either one enough —
    ///   * a FAILED tool_result is the transcript's last word. A live session
    ///     always answers one, the model reacts to the failure.
    ///   * the last word, failed or not, PREDATES the claude now in the pane
    ///     (see `transcript_tail`'s proc_start). A process cannot be mid-turn on
    ///     a message written before it started.
    /// Either way the pane sits at a prompt with a half-turn as its last act.
    Died,
}

/// Newest-first over the transcript's records until `pick` settles on one.
/// Transcripts reach tens of MB but the answer sits near the end, so only a
/// tail is read — widened until it holds a whole record `pick` takes, since a
/// single screenshot tool_result alone can outweigh any fixed window.
fn scan_tail<T>(session_file: &Path, mut pick: impl FnMut(&serde_json::Value) -> Option<T>) -> Option<T> {
    let mut file = fs::File::open(session_file).ok()?;
    let len = file.metadata().ok()?.len();
    let mut tail: u64 = 256 * 1024;
    loop {
        let start = len.saturating_sub(tail);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let buf = String::from_utf8_lossy(&bytes); // tail seek may split a char/line

        let mut lines = buf.lines();
        if start > 0 {
            lines.next(); // likely-partial first record
        }
        let found = lines
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find_map(|v| pick(&v));
        if found.is_some() || start == 0 {
            return found;
        }
        tail *= 4;
    }
}

/// `proc_start` is when the claude holding this pane began. A half-turn stamped
/// before that is one the previous process took to the grave — a reboot mid-turn
/// (`--continue` re-attaches to the same transcript and adds nothing), an OOM
/// kill, a crash. Without it there is no way to tell a turn cut at shutdown from
/// one in flight this instant: both end on a tool_result with no reply.
fn transcript_tail(session_file: &Path, proc_start: Option<std::time::SystemTime>) -> Option<Tail> {
    // Second granularity both sides, and a
    // strict `<`, so the ambiguous same-second case reads as alive — a wrong
    // Active self-corrects on the next poll, a wrong Died never does.
    let outlived_by_process = |v: &serde_json::Value| -> bool {
        let Some(start) = proc_start else { return false };
        let Some(ts) = v.get("timestamp").and_then(|x| x.as_str()).and_then(rfc3339_epoch) else {
            return false; // pre-timestamp transcripts: no evidence either way
        };
        let start = start.duration_since(std::time::UNIX_EPOCH).expect("process started after 1970").as_secs();
        ts < start as i64
    };

    scan_tail(session_file, |v| {
        let entry_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
        if entry_type != "user" && entry_type != "assistant" {
            return None;
        }
        let role = v
            .get("message")
            .and_then(|m| m.get("role"))
            .and_then(|x| x.as_str())
            .unwrap_or(entry_type);
        if role == "assistant" {
            // Non-error synthetic turns are the harness's bookkeeping, not the model's: resume
            // stamps "No response requested." over a turn the previous process died in.
            if v.get("message").and_then(|m| m.get("model")).and_then(|x| x.as_str()) == Some("<synthetic>")
                && v.get("isApiErrorMessage").and_then(|x| x.as_bool()) != Some(true)
            {
                return None;
            }
            // A completed turn ends with a non-tool stop_reason; "tool_use" means
            // a tool call is outstanding, i.e. still working.
            let pending = v.get("message").and_then(|m| m.get("stop_reason")).and_then(|x| x.as_str()) == Some("tool_use");
            if !pending {
                return Some(Tail::Idle);
            }
            return Some(if outlived_by_process(v) { Tail::Died } else { Tail::Working });
        }
        // Transcript-only notices never wake the model, so no reply is coming.
        // Resume's "didn't finish before the previous session ended" is one: a
        // background shell (often a server left up on purpose) went down with the
        // old process, the turn above it had already settled.
        if v.get("queueTranscriptOnly").and_then(|x| x.as_bool()) == Some(true) {
            return None;
        }
        // Idle compaction stamps its summary after a settled turn; mid-turn compaction has the turn's own records around it.
        if v.get("isCompactSummary").and_then(|x| x.as_bool()) == Some(true) {
            return None;
        }
        // Last message is the user's — assistant reply is still pending,
        // EXCEPT Claude Code's synthetic "[Request interrupted by user …]"
        // marker: the user aborted the turn, so no reply is coming. This is
        // what an abandoned pre-/clear transcript ends on, and reading it as
        // working flips a Finished pane to Active.
        let content = v.get("message").and_then(|m| m.get("content"));
        if content.map(|c| c.to_string().contains("[Request interrupted by user")).unwrap_or(false) {
            return Some(Tail::Idle);
        }
        let failed_tool = content
            .and_then(|c| c.as_array())
            .map(|blocks| {
                blocks.iter().any(|b| {
                    b.get("type").and_then(|x| x.as_str()) == Some("tool_result")
                        && b.get("is_error").and_then(|x| x.as_bool()) == Some(true)
                })
            })
            .unwrap_or(false);
        Some(if failed_tool || outlived_by_process(v) { Tail::Died } else { Tail::Working })
    })
}

/// Most recent model that produced an assistant turn, "claude-" prefix stripped, with the
/// effort that turn ran at ("claude-opus-5-5" -> "opus-5-5 (low)"). Synthetic messages carry
/// model "<synthetic>" — skipped so the reported model is a real one the user actually ran.
fn latest_model(session_file: &Path) -> Option<String> {
    scan_tail(session_file, |v| match v.get("message").and_then(|m| m.get("model")).and_then(|x| x.as_str()) {
        Some(m) if m != "<synthetic>" => {
            let m = m.strip_prefix("claude-").unwrap_or(m);
            Some(match v.get("effort").and_then(|x| x.as_str()) {
                Some(effort) => format!("{m} ({effort})"),
                None => m.to_string(), // older transcripts carry no effort
            })
        }
        _ => None,
    })
}

/// Context the next request would carry: the last main-thread assistant turn's
/// whole token bill (fresh input + both cache buckets + what it wrote). Sidechain
/// turns are subagents with their own window and would read as the session's.
fn context_tokens(session_file: &Path) -> Option<u64> {
    scan_tail(session_file, |v| {
        if v.get("isSidechain").and_then(|x| x.as_bool()) == Some(true) {
            return None;
        }
        if v.get("message").and_then(|m| m.get("model")).and_then(|x| x.as_str()) == Some("<synthetic>") {
            return None; // never sent to the API, so billed at zero (e.g. the limit-hit notice)
        }
        let usage = v.get("message").and_then(|m| m.get("usage"))?;
        let field = |k: &str| usage.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
        Some(
            field("input_tokens")
                + field("cache_creation_input_tokens")
                + field("cache_read_input_tokens")
                + field("output_tokens"),
        )
    })
}

/// A settled session says how it went in its closing report — the last assistant
/// turn. "Finished" on the pane only means Claude stopped talking; whether the
/// work actually landed is a judgement no pattern match can make, so it's read
/// by an LLM and cached against the transcript's mtime (one call per settle, not
/// per status-line refresh).
mod report {
    use std::{
        collections::HashMap,
        fs,
        io::{Read as _, Seek as _, SeekFrom},
        path::{Path, PathBuf},
        time::Duration,
    };

    use serde::{Deserialize, Serialize};

    /// Ordered by severity, so votes combine by `max`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum Verdict {
        Finished,
        Answered,
        Partial,
        Stuck,
    }

    /// `votes` of the `of` samples drew `verdict`.
    #[derive(Debug, Clone, Copy, Serialize, Deserialize)]
    pub struct Tally {
        pub verdict: Verdict,
        pub votes: usize,
        pub of: usize,
    }

    const SYSTEM: &str = "You read the closing report a coding agent left at the end of its session and judge how the session ended. When known, the user's prompt that opened the turn comes first, in <prompt> tags.

finished — the implementation the agent settled on is in the tree; or the prompt asked a question and the answer leaves the user nothing to do. That includes a check the user asked for on the agent's own work that came back clean: yes, it is pushed, merged, published. An offer of further work beyond the ask, awaiting a go-ahead, leaves it finished
answered — the prompt asked a question and the answer is something the user now has to weigh, apply, or act on: a comparison, a recommendation, an analysis, options to pick from, a hint, the command or steps to take. The next step is the user's. A report on a task, with no question asked, is never answered
stuck — the work is not moving, whatever the cause: the agent is blocked on something it cannot resolve, failed, lost the thread, is out of ideas, declined or refused the task on safety or policy grounds, handed it back for the user to do, or paused mid-task until the user does something it then carries on from, such as a tap or a replug. An offer to do some other, narrower task instead does not change that
partial — the agent left asked-for code unwritten, giving no reason it could not be written; or its own part of a task ended short of the goal and what remains is the user's to carry out; or a check the user asked for on the agent's own work came back short: not pushed, not merged, not published

Judge the implementation, nothing else. A test not written, a check not run, a verification left for the user, work the report never claims was asked for — none of that is partial. Neither is a part the agent reports as impossible, done differently, or dropped because the codebase would not take it: a reason given revises the ask rather than falling short of it, however plainly the report says the ask was not met.

Answer with exactly one word: finished, answered, stuck, or partial.";

    const HANDS_OFF: &str = "\n\n> The report ends in a `---` block: the agent asked the user for steps it cannot go on without, and may have left something running that waits on them. That is never finished or answered: stuck while the agent cannot go on until they are done, partial when what was asked has landed and only those steps are left.";

    /// Long reports are all preamble; the verdict lives in the closing lines.
    const MAX_REPORT: usize = 8000;
    /// The ask leads a prompt; long ones trail off into pasted context.
    const MAX_PROMPT: usize = 2000;
    const TIMEOUT: Duration = Duration::from_secs(20);

    /// `ongoing` sessions are only judged when their closing hands the user steps, see `hands_off`.
    pub fn classify(session_file: &Path, vote: bool, ongoing: bool) -> Option<Tally> {
        // No key means the feature is off, not that anything is wrong. `ask` runs on Model::Fast, so
        // OpenAI is the provider whose absence turns this off.
        if std::env::var("OPENAI_API_KEY").is_err() {
            return None;
        }
        if ongoing && !last_report(session_file).is_some_and(|r| hands_off(&r)) {
            return None;
        }

        let mtime = fs::metadata(session_file)
            .and_then(|m| m.modified())
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let key = session_file.file_stem()?.to_str()?.to_string();

        let of = if vote { 3 } else { 1 };
        let mut cache = load();
        if let Some(hit) = cache.get(&key).filter(|e| e.mtime == mtime && e.prompt == prompt_id() && e.of == of) {
            return hit.tally;
        }

        // A miss is cached too, or an unreachable model would earn a doomed HTTP
        // call on every status-line refresh. The retry comes with the next turn
        // in that session, which is when a verdict starts mattering again.
        let tally = last_report(session_file).and_then(|r| {
            let votes = samples(&r, of);
            let verdict = votes.iter().copied().max()?; // the most severe vote wins, see README
            Some(Tally { verdict, votes: votes.iter().filter(|&&v| v == verdict).count(), of })
        });
        cache.insert(key, Entry { mtime, prompt: prompt_id(), of, tally });
        save(&cache);
        tally
    }

    /// Editing SYSTEM has to invalidate every stored verdict — they were drawn
    /// by a different judge. Cross-version hash instability only costs one
    /// re-classification round.
    fn prompt_id() -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        SYSTEM.hash(&mut h);
        h.finish()
    }

    /// Text of the final assistant turn. Read from the tail for the same reason
    /// transcript_tail does: transcripts reach tens of MB. The tail grows until it
    /// holds the opening prompt, as attachments can bury it under hundreds of KB.
    fn last_report(session_file: &Path) -> Option<String> {
        let mut file = fs::File::open(session_file).ok()?;
        let len = file.metadata().ok()?.len();
        let mut tail: u64 = 256 * 1024;
        loop {
            let start = len.saturating_sub(tail);
            file.seek(SeekFrom::Start(start)).ok()?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).ok()?;
            let buf = String::from_utf8_lossy(&bytes);

            let mut lines = buf.lines();
            if start > 0 {
                lines.next(); // likely-partial first record
            }
            match extract_last_text(&lines.collect::<Vec<_>>()) {
                Some(report) => return report,
                None if start == 0 => return None,
                None => tail *= 4,
            }
        }
    }

    /// Pure half of last_report, over whole transcript lines. A closing turn can
    /// be split across records — the thinking block lands in its own entry — so
    /// only text blocks count. Turns a task notification woke up amend the report
    /// the human prompt's turn closed with, so each of their closings is kept.
    /// `None` when the lines run out before that prompt.
    fn extract_last_text(lines: &[&str]) -> Option<Option<String>> {
        let mut closings = Vec::new();
        let mut prompt = None;
        let mut want_closing = true;
        for line in lines.iter().rev() {
            let v: serde_json::Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            match v.get("type").and_then(|x| x.as_str()) {
                Some("user") => {
                    // tool_result rows, and rows the harness injects (an `isMeta` safety-classifier
                    // interruption, a compact summary), are neither the opening prompt nor a closing.
                    // Both lack `origin.kind`, so without this they read as the human prompt and the
                    // real ask behind them is lost.
                    let is_tool_result = v["message"]["content"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|b| b["type"] == "tool_result"));
                    if is_tool_result || v["isMeta"].as_bool() == Some(true) || v["isCompactSummary"].as_bool() == Some(true) {
                        continue;
                    }
                    match v["origin"]["kind"].as_str() {
                        None | Some("human") => {
                            // pre-`origin` transcripts only mark human prompts by absence
                            let content = &v["message"]["content"];
                            prompt = match content.as_str() {
                                Some(s) => Some(s.to_string()),
                                None => Some(
                                    content
                                        .as_array()
                                        .expect("user content is a string or a block array")
                                        .iter()
                                        .filter_map(|b| b["text"].as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                ),
                            };
                            break;
                        }
                        Some(_) => want_closing = true,
                    }
                    continue;
                }
                Some("assistant") if want_closing => {}
                _ => continue,
            }
            let text = v["message"]["content"]
                .as_array()
                .expect("assistant content is always a block array")
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if !text.trim().is_empty() {
                closings.push(text);
                want_closing = false;
            }
        }
        let prompt = prompt?;
        if closings.is_empty() {
            return Some(None);
        }
        closings.reverse();
        let report = closings.join("\n\n");
        let mut cut = report.len().saturating_sub(MAX_REPORT);
        while !report.is_char_boundary(cut) {
            cut += 1;
        }
        let report = &report[cut..];
        let mut end = prompt.len().min(MAX_PROMPT);
        while !prompt.is_char_boundary(end) {
            end -= 1;
        }
        Some(Some(format!("<prompt>\n{}\n</prompt>\n\n{report}", prompt[..end].trim())))
    }

    /// A closing that ends on a `---` block asks the user for steps it can't go on without.
    /// The convention is declared in ~/nix/home/config/claude/CLAUDE.md; drop this if it goes from there.
    fn hands_off(report: &str) -> bool {
        report.trim_end().rsplit_once("\n---\n").is_some_and(|(_, steps)| !steps.trim_start().contains("\n\n"))
    }

    /// `n` concurrent judgements; a call that fails or answers off-format is a missing vote.
    fn samples(report: &str, n: usize) -> Vec<Verdict> {
        // Cheapest tier that reliably returns a single-word verdict; the local
        // ollama models don't hold the format well enough. The budget is per
        // TOKENIZER, not per word, and a
        // truncated verdict parses as None, i.e. silently no verdict at all.
        let client = ask_llm::Client::default().model(ask_llm::Model::Fast).max_tokens(8);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("current-thread runtime builds with no OS resources to fail on");
        let hands_off = hands_off(report);
        let note = if hands_off { HANDS_OFF } else { "" };
        let message = format!("{SYSTEM}{note}\n\n---\n\n{report}");
        let sample = async || {
            let response = tokio::time::timeout(TIMEOUT, client.ask(message.clone())).await.ok()?.ok()?;
            parse(&response.text).map(|v| if hands_off { v.max(Verdict::Partial) } else { v })
        };
        runtime.block_on(futures::future::join_all((0..n).map(|_| sample()))).into_iter().flatten().collect()
    }

    /// First word only — the verdict leads, and the model sometimes tacks on a
    /// justification the 4-token budget then cuts mid-sentence.
    fn parse(answer: &str) -> Option<Verdict> {
        match answer.trim().split_whitespace().next()?.trim_matches(['"', '.', '`', '*']).to_lowercase().as_str() {
            "finished" => Some(Verdict::Finished),
            "answered" => Some(Verdict::Answered),
            "stuck" => Some(Verdict::Stuck),
            "partial" => Some(Verdict::Partial),
            _ => None,
        }
    }

    #[derive(Serialize, Deserialize)]
    struct Entry {
        /// Transcript mtime the verdict was drawn from; a later turn invalidates it.
        mtime: u64,
        prompt: u64,
        of: usize,
        tally: Option<Tally>,
    }

    fn cache_path() -> Option<PathBuf> {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join(".cache/claude-session-reports.json"))
    }

    fn load() -> HashMap<String, Entry> {
        let Some(p) = cache_path() else { return HashMap::new() };
        let Ok(s) = fs::read_to_string(&p) else { return HashMap::new() };
        serde_json::from_str(&s).unwrap_or_default()
    }

    fn save(cache: &HashMap<String, Entry>) {
        let Some(p) = cache_path() else { return };
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(s) = serde_json::to_string(cache) {
            let _ = fs::write(&p, s);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn closing_text_is_read_past_a_thinking_only_turn() {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/2.1.154");
            let raw = fs::read_to_string(dir.join("finished__idle_pane_own_transcript.jsonl")).unwrap();
            let report = extract_last_text(&raw.lines().collect::<Vec<_>>()).unwrap().unwrap();
            assert!(report.contains("</prompt>\n\nDone, all green."), "got {report:?}");
        }

        #[test]
        fn a_turn_still_holding_a_tool_call_yields_no_report() {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/2.1.154");
            let raw = fs::read_to_string(dir.join("finished__stale_interrupt_marker.jsonl")).unwrap();
            assert_eq!(extract_last_text(&raw.lines().collect::<Vec<_>>()), Some(None));
        }

        #[test]
        fn the_opening_prompt_is_kept_however_far_back_it_sits() {
            let path = std::env::temp_dir().join(format!("claude_sessions_far_prompt_{}.jsonl", std::process::id()));
            let records = [
                serde_json::json!({"type": "user", "origin": {"kind": "human"}, "message": {"content": "log me in"}}),
                serde_json::json!({"type": "attachment", "content": "x".repeat(1024 * 1024)}),
                serde_json::json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Click Authorize."}]}}),
            ];
            fs::write(&path, records.map(|r| r.to_string()).join("\n")).unwrap();
            let report = last_report(&path).unwrap();
            fs::remove_file(&path).unwrap();
            assert!(report.starts_with("<prompt>\nlog me in\n</prompt>"), "got {report:?}");
        }

        /// A safety-classifier interruption is an `isMeta` user row with no `origin.kind`; read as
        /// the prompt it turns a refusal into apparent compliance, which the judge then reads finished.
        #[test]
        fn an_injected_meta_notice_is_not_read_as_the_prompt() {
            let records = [
                serde_json::json!({"type": "user", "origin": {"kind": "human"}, "message": {"content": "translate this script"}}),
                serde_json::json!({"type": "assistant", "message": {"content": [{"type": "thinking", "text": "…"}]}}),
                serde_json::json!({"type": "user", "isMeta": true, "message": {"content": "Your response above was stopped by a safety classifier. Do not produce that content again."}}),
                serde_json::json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "I won't translate this one."}]}}),
            ];
            let lines = records.map(|r| r.to_string());
            let report = extract_last_text(&lines.iter().map(String::as_str).collect::<Vec<_>>()).unwrap().unwrap();
            assert!(report.starts_with("<prompt>\ntranslate this script\n</prompt>"), "got {report:?}");
        }

        /// A fixture may open with an HTML comment explaining why its verdict is what it is.
        /// The judge reads the body verbatim, so the note is stripped before it and surfaced
        /// only in the drift output — where a later break is read against the note's reasoning.
        fn split_note(raw: &str) -> (Option<String>, String) {
            let raw = raw.trim_start();
            match raw.strip_prefix("<!--").and_then(|r| r.split_once("-->")) {
                Some((note, body)) => (Some(note.trim().to_string()), body.trim_start().to_string()),
                None => (None, raw.to_string()),
            }
        }

        /// The prompt IS the classifier, so it gets pinned against real closing reports, see
        /// README. What's pinned is the judge's consensus, not production's severity max: one
        /// call, and only a disallowed sample is retried as a majority of 3.
        #[test]
        fn reports_classify_to_their_named_verdict() {
            let mut misses = Vec::new();
            let mut lost = Vec::new();
            let mut budget = 0;
            for file in crate::tests::versioned_cases("reports", "md") {
                let stem = file.file_stem().unwrap().to_string_lossy().to_string();
                let verdict = |name: &str| parse(name).unwrap_or_else(|| panic!("report {stem:?}: unknown verdict {name:?}"));
                let mut names = stem.split("__").next().unwrap().split('+');
                let primary = verdict(names.next().unwrap());
                let mut allowed = HashMap::from([(primary, 0)]);
                for secondary in names {
                    let (name, loss) = secondary.split_at(secondary.len().saturating_sub(1));
                    let loss: u32 = loss.parse().unwrap_or_else(|_| panic!("report {stem:?}: {secondary:?} needs a trailing loss 1..=3"));
                    assert!((1..=3).contains(&loss), "report {stem:?}: {secondary:?} loss outside 1..=3");
                    assert!(allowed.insert(verdict(name), loss).is_none(), "report {stem:?}: {name:?} listed twice");
                }
                budget += allowed.values().max().unwrap();

                let (note, report) = split_note(&fs::read_to_string(&file).unwrap());
                let first = samples(&report, 1);
                let drawn = match first.as_slice() {
                    [v] if allowed.contains_key(v) => *v,
                    _ => {
                        let votes = samples(&report, 3);
                        let consensus = votes.iter().copied().find(|v| votes.iter().filter(|&w| w == v).count() >= 2);
                        match consensus.filter(|v| allowed.contains_key(v)) {
                            Some(v) => v,
                            None => {
                                misses.push(format!("{stem}: votes {votes:?}{}", note.as_deref().map(|n| format!("\n    note: {n}")).unwrap_or_default()));
                                continue;
                            }
                        }
                    }
                };
                if allowed[&drawn] > 0 {
                    lost.push((stem, drawn, allowed[&drawn], note));
                }
            }
            let total: u32 = lost.iter().map(|(.., l, _)| l).sum();
            let mut summary = format!("report loss {total}/{budget}\n");
            for (stem, v, l, note) in &lost {
                summary += &format!("  -{l} {stem}: drew {v:?}\n");
                if let Some(note) = note {
                    summary += &format!("    note: {note}\n");
                }
            }
            std::io::Write::write_all(&mut std::io::stderr(), summary.as_bytes()).unwrap(); // raw stderr escapes libtest's capture, so a passing run still shows drift
            assert!(misses.is_empty(), "misjudged reports:\n{}", misses.join("\n"));
        }

        #[test]
        fn verdicts_parse_off_a_bare_word() {
            assert_eq!(parse("stuck"), Some(Verdict::Stuck));
            assert_eq!(parse(" Partial.\n"), Some(Verdict::Partial));
            assert_eq!(parse("I think it is finished"), None);
        }
    }
}

/// The session's own title: the latest `/rename`, else the latest one Claude Code generated.
fn get_session_summary(session_file: &Path) -> Option<String> {
    let field = |kind: &'static str, key: &'static str| move |v: &serde_json::Value| match v.get("type")?.as_str()? {
        t if t == kind => Some(v[key].as_str().unwrap_or_else(|| panic!("{kind} record without {key}: {v}")).to_string()),
        _ => None,
    };
    let title = scan_tail(session_file, field("custom-title", "customTitle")).or_else(|| scan_tail(session_file, field("ai-title", "aiTitle")))?;
    let max_len = 50;
    Some(if title.chars().count() > max_len { format!("{}...", title.chars().take(max_len).collect::<String>()) } else { title })
}

/// Check if a session file has actual conversation content (not just file-history-snapshot)
/// Session metadata extracted from the session file
struct SessionMetadata {
    /// The transcript these were read off, kept for the closing-report verdict.
    file: PathBuf,
    /// Whether any non-completed todos exist (session is actively working)
    has_active_todos: bool,
    /// The todo to display
    display_todo: Option<String>,
    /// Session summary
    summary: Option<String>,
    /// Most recent model that produced an assistant turn (see latest_model)
    model: Option<String>,
    /// Context size of the last turn (see context_tokens)
    context: Option<u64>,
    /// Transcript verdict on how the last turn stands (see transcript_tail)
    transcript_tail: Option<Tail>,
    /// How long the transcript has sat untouched; the Finished→Done clock.
    idle_for: Option<std::time::Duration>,
    /// None: the session spawned no subagents. Some(live): whether any subagent's meta lacks `finished: true`.
    subagents_live: Option<bool>,
    pid: u32,
    registry: RegisteredSession,
}

#[derive(Deserialize)]
struct SubagentMeta {
    finished: Option<bool>, // absent while the subagent runs
}

fn subagents_live(session_file: &Path) -> Option<bool> {
    let dir = session_file.with_extension("").join("subagents");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("read {dir:?}: {e}"),
    };
    let mut any = false;
    let mut live = false;
    for entry in entries {
        let path = entry.expect("readdir entry").path();
        if !path.file_name().expect("dir entry has a name").to_string_lossy().ends_with(".meta.json") {
            continue;
        }
        let raw = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
        let meta: SubagentMeta = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("subagent meta schema changed ({path:?}): {e}"));
        any = true;
        // #TEST: a subagent stopped on a question or limit may or may not be written `finished: true`; here `finished` means only "not active/ongoing".
        live |= meta.finished != Some(true);
    }
    any.then_some(live)
}

/// Claude Code's own pid -> session registry, kept current across /clear and /resume.
#[derive(Debug, Deserialize)]
struct RegisteredSession {
    #[serde(rename = "sessionId")]
    session_id: String,
    #[serde(rename = "startedAt")]
    started_at_ms: u64,
    /// "busy" (a turn runs), "waiting" (a dialog wants an answer) or "idle"; absent until first set.
    status: Option<String>,
    /// Follows the process around; the transcript stays under the dir it started in.
    cwd: PathBuf,
    /// Where peers' SendMessage connects.
    #[serde(rename = "messagingSocketPath")]
    socket: Option<PathBuf>,
}

/// A pane's running claude, as sync_sleep needs it.
#[derive(Debug)]
struct LiveClaude {
    pid: u32,
    registry: RegisteredSession,
    transcript: PathBuf,
}

fn get_session_info_for_pane(shell_pid: u32) -> Option<SessionMetadata> {
    let claude_pid = get_child_pid(shell_pid)?;
    let claude_dir = PathBuf::from(std::env::var("HOME").expect("HOME is set")).join(".claude");
    // Absent until the process registers itself, a moment after launch.
    let raw = fs::read_to_string(claude_dir.join(format!("sessions/{claude_pid}.json"))).ok()?;
    let reg: RegisteredSession = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("claude session registry schema changed: {e}"));
    let proc_start = std::time::UNIX_EPOCH + std::time::Duration::from_millis(reg.started_at_ms);

    // Registry `cwd` follows the process around; the transcript stays under the dir it was started in.
    // Absent before the first message: v2 creates the .jsonl lazily.
    let session_file = fs::read_dir(claude_dir.join("projects"))
        .expect("~/.claude/projects exists once any session ran")
        .map(|e| e.expect("readdir entry").path().join(format!("{}.jsonl", reg.session_id)))
        .find(|p| p.exists())?;

    let todo_result = get_active_todo_from_session(&reg.session_id);
    let summary = get_session_summary(&session_file);

    Some(SessionMetadata {
        has_active_todos: todo_result.has_active_todos,
        file: session_file.clone(),
        display_todo: todo_result.display_todo,
        summary,
        model: latest_model(&session_file),
        context: context_tokens(&session_file),
        transcript_tail: transcript_tail(&session_file, Some(proc_start)),
        idle_for: fs::metadata(&session_file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok()),
        subagents_live: subagents_live(&session_file),
        pid: claude_pid,
        registry: reg,
    })
}

/// Every capture a pane needs, fetched in one batched round trip. A separate
/// `tmux capture-pane` child per kind per pane was ~20 forks a second — the
/// dominant cost of this script's poll.
#[derive(Default)]
struct PaneCapture {
    /// `-p -S -50` — the classifier's window, and the dead-shell tail.
    plain: String,
    /// `-p -e -S -10` — the only way to tell typed input from ghost suggestions.
    escaped: String,
}

const CAPTURE_KINDS: [(&str, &[&str]); 2] = [
    ("plain", &["-p", "-S", "-50"]),
    ("escaped", &["-p", "-e", "-S", "-10"]),
];

fn capture_panes(targets: &[String]) -> HashMap<String, PaneCapture> {
    // Unique per run: these panes routinely display this script's own source, so
    // a fixed literal could be sitting in a pane at capture time and be read as
    // a separator. This one doesn't exist until the run that emits it.
    let sentinel = format!(
        "@@nrc-{}-{}@@",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    );

    // tmux aborts the whole chain at the first command that fails — a window
    // closed between list-panes and here — leaving a valid prefix on stdout. So
    // resume past the unreachable head instead of losing everything behind it.
    let mut pending: Vec<String> = targets.to_vec();
    let mut out = HashMap::new();
    while !pending.is_empty() {
        let got = run_batch(&sentinel, &pending);
        if got.is_empty() {
            pending.remove(0);
            continue;
        }
        pending.retain(|t| !got.contains_key(t));
        out.extend(got);
    }
    out
}

fn run_batch(sentinel: &str, targets: &[String]) -> HashMap<String, PaneCapture> {
    let mut args: Vec<String> = Vec::new();
    for target in targets {
        for (kind, flags) in CAPTURE_KINDS {
            if !args.is_empty() {
                args.push(";".to_string());
            }
            args.push("capture-pane".to_string());
            args.push("-t".to_string());
            args.push(target.clone());
            args.extend(flags.iter().map(|f| f.to_string()));
            args.push(";".to_string());
            args.push("display-message".to_string());
            args.push("-t".to_string());
            args.push(target.clone());
            args.push("-p".to_string());
            // tmux resolves the target itself, so the chunk carries its own
            // identity and can't be attributed by position.
            args.push(format!("{sentinel} #{{session_name}}:#{{window_index}} {kind}"));
        }
    }

    // Not gated on exit status: an aborted chain still wrote every command
    // before the failing one.
    let output = Command::new("tmux").args(&args).output().expect("Failed to execute tmux");
    parse_batch(sentinel, targets, &String::from_utf8_lossy(&output.stdout))
}

/// Split a batched capture stream back into per-target pairs, keyed by the
/// marker tmux emitted after each capture. An incomplete trailing pair (the
/// chain aborted partway) is dropped — the caller reruns what it didn't get.
fn parse_batch(sentinel: &str, requested: &[String], stdout: &str) -> HashMap<String, PaneCapture> {
    let mut chunks: HashMap<String, HashMap<&str, String>> = HashMap::new();
    let mut body = String::new();

    for line in stdout.lines() {
        let Some(marker) = line.strip_prefix(sentinel) else {
            body.push_str(line);
            body.push('\n');
            continue;
        };
        let (target, kind) = marker
            .trim()
            .rsplit_once(' ')
            .unwrap_or_else(|| panic!("malformed capture marker {marker:?}"));
        assert!(
            requested.iter().any(|t| t == target),
            "capture marker names {target:?}, which was not requested"
        );
        let kind = CAPTURE_KINDS
            .iter()
            .find(|(k, _)| *k == kind)
            .unwrap_or_else(|| panic!("capture marker names unknown kind {kind:?}"))
            .0;
        chunks.entry(target.to_string()).or_default().insert(kind, std::mem::take(&mut body));
    }

    chunks
        .into_iter()
        .filter_map(|(target, mut kinds)| {
            Some((
                target,
                PaneCapture {
                    plain: kinds.remove("plain")?,
                    escaped: kinds.remove("escaped")?,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    const S: &str = "@@nrc-42-7@@";

    fn stream(targets: &[&str]) -> String {
        let mut s = String::new();
        for t in targets {
            for (kind, _) in CAPTURE_KINDS {
                s.push_str(&format!("body of {t} {kind}\n{S} {t} {kind}\n"));
            }
        }
        s
    }

    fn requested(targets: &[&str]) -> Vec<String> {
        targets.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn every_complete_pair_lands_under_its_own_target() {
        let targets = ["a:1", "b:2", "c:3"];
        let got = parse_batch(S, &requested(&targets), &stream(&targets));
        assert_eq!(got.len(), 3);
        assert_eq!(got["b:2"].plain, "body of b:2 plain\n");
        assert_eq!(got["b:2"].escaped, "body of b:2 escaped\n");
        assert_eq!(got["c:3"].escaped, "body of c:3 escaped\n");
    }

    /// tmux aborts the chain at the first failing command, so the stream ends
    /// mid-pair. The half-read target must not be reported as captured.
    #[test]
    fn an_aborted_chain_yields_only_the_targets_it_finished() {
        let targets = ["a:1", "b:2"];
        let full = stream(&targets);
        let cut = full.find("body of b:2 escaped").unwrap();
        let got = parse_batch(S, &requested(&targets), &full[..cut]);
        assert_eq!(got.keys().collect::<Vec<_>>(), vec!["a:1"]);
    }

    #[test]
    #[should_panic(expected = "not requested")]
    fn a_marker_for_an_unasked_target_is_a_bug_not_a_chunk() {
        parse_batch(S, &requested(&["a:1"]), &stream(&["b:2"]));
    }

    /// A pane displaying this script's source (or a previous run's output) can
    /// hold a line shaped exactly like a marker; only ours separates chunks.
    #[test]
    fn a_marker_from_another_run_is_ordinary_pane_content() {
        let targets = ["a:1"];
        let impostor = "@@nrc-99-1@@ z:9 plain\n";
        let got = parse_batch(S, &requested(&targets), &(impostor.to_string() + &stream(&targets)));
        assert_eq!(got.len(), 1);
        assert_eq!(got["a:1"].plain, format!("{impostor}body of a:1 plain\n"));
    }
}

struct Pane {
    session: String,
    window_index: u32,
    /// A claude process is live in this pane (vs. a claude-NAMED window at a shell).
    is_claude_pane: bool,
    visible: bool,
    /// Epoch of `@claude_seen`, stamped while visible by sync_sleep and on window switch by claude_thaw.sh.
    seen: Option<i64>,
    io: PaneIo,
    pane_pid: u32,
    target: String,
    target_id: String,
}

/// How to reach a pane's claude while it sleeps.
#[derive(Debug, Clone)]
struct PaneIo {
    id: String,
    tty: PathBuf,
    /// `$XDG_RUNTIME_DIR/claude-hibernate/<tmux server pid><pane id>`, the same path fish's `claude` and claude_thaw.sh build.
    mark: PathBuf,
}

fn get_claude_windows(vote: bool) -> Vec<ClaudeWindow> {
    let output = Command::new("tmux")
        .args([
            "list-panes",
            "-a",
            "-F",
            "#{session_name}\t#{window_index}\t#{window_name}\t#{pane_current_command}\t#{pane_pid}\t#{session_id}:#{window_id}\t#{window_active}\t#{session_attached}\t#{pane_id}\t#{pid}\t#{pane_tty}\t#{@claude_seen}",
        ])
        .output()
        .expect("Failed to execute tmux");

    if !output.status.success() {
        return Vec::new();
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let marks = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR is set in a login session")).join("claude-hibernate");
    let panes: Vec<Pane> = stdout
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 12 {
                return None;
            }

            let session = parts[0];
            let window_index: u32 = parts[1].parse().ok()?;
            let window_name = parts[2];
            let pane_command = parts[3];
            let pane_pid: u32 = parts[4].parse().ok()?;

            // Window must have "claude" in its name OR the pane command must be "claude", or the pane hibernates one
            let is_claude_window = window_name.contains("claude");
            let is_claude_pane = pane_command.contains("claude");
            let mark = marks.join(format!("{}{}", parts[9], parts[8]));
            if !is_claude_window && !is_claude_pane && !mark.exists() {
                return None;
            }

            Some(Pane {
                session: session.to_string(),
                window_index,
                is_claude_pane,
                visible: parts[6] == "1" && parts[7] != "0",
                seen: (!parts[11].is_empty()).then(|| parts[11].parse().expect("@claude_seen holds an epoch")),
                io: PaneIo { id: parts[8].to_string(), tty: PathBuf::from(parts[10]), mark },
                pane_pid,
                target: format!("{}:{}", session, window_index),
                target_id: parts[5].to_string(),
            })
        })
        .collect();

    let mut targets: Vec<String> = panes.iter().map(|p| p.target.clone()).collect();
    targets.sort();
    targets.dedup(); // split windows list one pane each, but capture is per window

    let captures = capture_panes(&targets);
    // A pane that vanished mid-poll gets no entry; empty captures reach exactly
    // the readings a failed capture produced before — Finished live, Empty dead.
    let missing = PaneCapture::default();
    let mut claude_windows = Vec::new();

    for pane in &panes {
        let Pane { window_index, is_claude_pane, pane_pid, .. } = *pane;
        let session = pane.session.as_str();
        let caps = captures.get(&pane.target).unwrap_or(&missing);
        let mut votes = None;
        // a stamp racing this poll can read a second ahead of now
        let hidden_for = if pane.visible { Some(std::time::Duration::ZERO) } else { pane.seen.map(|s| std::time::Duration::from_secs((now_epoch() - s).max(0) as u64)) };

        if !is_claude_pane {
            match fs::read(&pane.io.mark) {
                Ok(raw) => {
                    // session id, transcript, state, launch flags: the row as it stood when its claude went
                    let rec: Vec<&str> = std::str::from_utf8(&raw).expect("marker is utf-8").split('\0').collect();
                    let transcript = Path::new(rec[1]);
                    let idle_for = fs::metadata(transcript).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                    let state: ClaudeState = serde_json::from_value(serde_json::Value::String(rec[2].to_string())).expect("marker holds a ClaudeState");
                    claude_windows.push(ClaudeWindow {
                        session: session.to_string(),
                        window_index,
                        target_id: pane.target_id.clone(),
                        state: if state == ClaudeState::Finished && idle_for.is_some_and(|d| d >= DONE_AFTER) { ClaudeState::Done } else { state },
                        claude_running: false,
                        visible: pane.visible,
                        hidden_for,
                        pane: pane.io.clone(),
                        hibernated: true,
                        live: None,
                        scope: None,
                        idle_for,
                        active_todo: None,
                        draft_content: None,
                        summary: get_session_summary(transcript),
                        model: latest_model(transcript),
                        context: context_tokens(transcript),
                        votes: None,
                    });
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} // never hibernated, or woken since list-panes
                Err(e) => panic!("read {:?}: {e}", pane.io.mark),
            }
        }

        let metadata = if is_claude_pane { get_session_info_for_pane(pane_pid) } else { None };
        let (state, active_todo, draft_content, summary, model, context) = if is_claude_pane {
            // Terminal parsing decides the blocking states (Question/Draft/Error)
            // and the working state, but active↔finished flip-flops between tool
            // calls when no spinner is captured. For that one reading we defer to
            // the transcript, which deterministically says whether a turn is still
            // in flight; active todos remain the fallback when it can't decide.
            let activity = determine_claude_activity(caps, metadata.as_ref().and_then(|m| m.subagents_live));

            // A fresh pane has no transcript to deliberate over.
            if activity.state == ClaudeState::Empty {
                (ClaudeState::Empty, None, None, None, None, None)
            } else {
                let summary = metadata.as_ref().and_then(|m| m.summary.clone());
                let model = metadata.as_ref().and_then(|m| m.model.clone());
                let context = metadata.as_ref().and_then(|m| m.context);

                match activity.state {
                    ClaudeState::Finished => {
                        let refined = ClaudeState::refine_finished(
                            metadata.as_ref().and_then(|m| m.transcript_tail),
                            matches!(&metadata, Some(m) if m.has_active_todos),
                            activity.plan_mode,
                        );
                        if refined == ClaudeState::Active || refined == ClaudeState::Planning {
                            let todo = metadata.as_ref().and_then(|m| m.display_todo.clone());
                            (refined, todo, None, summary, model, context)
                        } else if refined != ClaudeState::Finished {
                            (refined, None, None, summary, model, context)
                        } else {
                            let stale = matches!(&metadata, Some(m) if m.idle_for.is_some_and(|d| d >= DONE_AFTER));
                            // Done is a decayed signal — I've had 45 minutes to see
                            // it — so it isn't worth an LLM call to re-color.
                            let state = if stale {
                                ClaudeState::Done
                            } else {
                                let tally = metadata.as_ref().and_then(|m| report::classify(&m.file, vote, false));
                                votes = tally.filter(|t| t.of > 1).map(|t| (t.votes, t.of));
                                tally.map_or(ClaudeState::Finished, |t| t.verdict.into())
                            };
                            (state, None, None, summary, model, context)
                        }
                    }
                    // A `---` hand-off outranks live background work: that work may itself be waiting on the user.
                    ClaudeState::Ongoing => {
                        let tally = metadata.as_ref().and_then(|m| report::classify(&m.file, vote, true));
                        votes = tally.filter(|t| t.of > 1).map(|t| (t.votes, t.of));
                        (tally.map_or(ClaudeState::Ongoing, |t| t.verdict.into()), None, None, summary, model, context)
                    }
                    _ => (
                        activity.state,
                        None,
                        activity.draft_content,
                        summary,
                        model,
                        context,
                    ),
                }
            }
        } else {
            // Claude-named window sitting at a shell. Usually a pre-created
            // empty slot — but if a claude EXITED here, its parting
            // "claude --resume <uuid>" chrome both marks the finished
            // conversation and names its transcript, so the session keeps its
            // summary after death. No transcript refinement for the dead:
            // nothing can be in flight there.
            let tail = caps
                .plain
                .lines()
                .rev()
                .filter(|l| !l.trim().is_empty())
                .take(15)
                .collect::<Vec<_>>()
                .join("\n");

            match dead_claude_resume_id(&tail).map(|id| (id, determine_claude_activity(caps, None).state)) {
                Some((id, state)) if state != ClaudeState::Empty => {
                    let file = get_process_cwd(pane_pid).and_then(|cwd| {
                        let home = std::env::var("HOME").ok()?;
                        Some(
                            PathBuf::from(home)
                                .join(".claude/projects")
                                .join(path_to_project_name(&cwd))
                                .join(format!("{id}.jsonl")),
                        )
                    });
                    let summary = file.as_deref().and_then(get_session_summary);
                    let model = file.as_deref().and_then(latest_model);
                    let context = file.as_deref().and_then(context_tokens);
                    (state, None, None, summary, model, context)
                }
                _ => (ClaudeState::Empty, None, None, None, None, None),
            }
        };

        claude_windows.push(ClaudeWindow {
            session: session.to_string(),
            window_index,
            target_id: pane.target_id.clone(),
            state,
            claude_running: is_claude_pane,
            visible: pane.visible,
            hidden_for,
            pane: pane.io.clone(),
            hibernated: false,
            scope: if is_claude_pane { own_scope(pane_pid) } else { None },
            idle_for: metadata.as_ref().and_then(|m| m.idle_for),
            active_todo,
            draft_content,
            summary,
            model,
            context,
            votes,
            live: metadata.map(|m| LiveClaude { pid: m.pid, registry: m.registry, transcript: m.file }),
        });
    }

    claude_windows
}

/// Result of activity detection including state and optional draft content
#[derive(Debug)]
struct ActivityResult {
    state: ClaudeState,
    draft_content: Option<String>,
    /// Plan mode footer visible. Doesn't change WHETHER Claude is working, only
    /// what the work is — so it recolors Active as Planning and nothing else.
    /// Carried out of the classifier because the transcript-arbitrated
    /// Finished→Active upgrade in get_claude_windows needs it too.
    plan_mode: bool,
}

/// Session id from Claude Code's exit chrome ("Resume this session with:" /
/// "claude --resume <uuid>", led by env assignments the session needs, e.g. Code Mode's). Anchored at line start:
/// a user-TYPED resume command sits after a prompt glyph and doesn't match.
fn dead_claude_resume_id(tail: &str) -> Option<String> {
    Regex::new(r"(?m)^(?:\w+=\S* )*claude --resume ([0-9a-f-]{36})\s*$")
        .unwrap()
        .captures_iter(tail)
        .last()
        .map(|c| c[1].to_string())
}

/// True if the turn now at the bottom of `tail` (bottom-up rows) was cut short: its result row
/// "⎿  Interrupted · What should Claude do instead?" has no reply below it.
/// Anchored, so narration quoting the row doesn't fire.
fn shows_interruption(tail: &str) -> bool {
    let interruption = Regex::new(r"^\s*⎿\s+Interrupted").unwrap();
    let band_row = Regex::new(BAND_ROW).unwrap();
    tail.lines()
        .find(|l| interruption.is_match(l) || l.starts_with('●') && !band_row.is_match(l))
        .is_some_and(|l| interruption.is_match(l))
}

/// The "● full  $0.00  0s …" status band above the input box.
const BAND_ROW: &str = r"^● \S+  \$\d+\.\d\d\b";

/// True if a captured line is Claude's "waiting for input" prompt. Modern
/// Claude Code prints "❯ " (U+276F); older builds printed "> ". The glyph sits
/// at the start of the line (after any leading box-chrome whitespace), so we
/// trim_start before matching — and require the trailing space so we don't trip
/// on a bare ">"/"❯" embedded in other output.
fn is_prompt_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("> ") || t.starts_with("❯ ") || t.starts_with("❯\u{00A0}")
}

/// Text the user has typed into the live input box, if any. The input box is the
/// bottom-most prompt line; this returns its content with the prompt glyph and
/// surrounding whitespace/NBSP stripped, or None when the box is empty.
fn input_box_text(content: &str) -> Option<String> {
    let line = content.lines().rev().find(|l| is_prompt_line(l))?;
    let t = line.trim_start();
    let rest = t
        .strip_prefix("> ")
        .or_else(|| t.strip_prefix("❯ "))
        .or_else(|| t.strip_prefix("❯\u{00A0}"))?;
    let cleaned = rest.replace('\u{00A0}', " ").trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn determine_claude_activity(caps: &PaneCapture, subagents_live: Option<bool>) -> ActivityResult {
    classify_activity(&caps.plain, Some(&caps.escaped), subagents_live)
}

/// Pure terminal-state classifier: the heart of this script and the source of
/// every historical regression. Given a plain `capture-pane -p` dump (`content`)
/// and the escape-coded one (`escaped`; None for a fixture without a `.esc`
/// companion), decide which `ClaudeState` the pane is in.
///
/// Kept free of tmux/process/fs I/O specifically so it can be exercised by
/// snapshot fixtures — see the `tests` module. Add a new captured pane dump
/// under `tests/fixtures/` and it's covered here with no mocking.
fn classify_activity(
    content: &str,
    escaped: Option<&str>,
    subagents_live: Option<bool>,
) -> ActivityResult {
    // The diff panel shares its rows with the conversation, down to the input box's full-width rule.
    // shortcut: wide chars left of the panel let that many of its chars through, upgrade to display columns if a row misreads
    let panel_header = Regex::new(r"^(.{60,}\s)\d+ files? changed( [+-]\d+)*\s+✕\s*$").unwrap();
    let mut panel: Option<usize> = None;
    let content = content
        .lines()
        .map(|l| {
            if let Some(header) = panel_header.captures(l) {
                panel = Some(header[1].chars().count());
            } else if l.starts_with('─') && panel.is_some_and(|col| l.chars().nth(col - 1) == Some('─')) {
                panel = None;
            }
            match panel {
                Some(col) => l.chars().take(col).collect(),
                None => l.to_string(),
            }
        })
        .collect::<Vec<String>>()
        .join("\n");
    let content = content.as_str();

    // Look at the last portion for various indicators
    // Filter empty lines first, then take last 15 non-empty lines
    let last_portion: String = content
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(15)
        .collect::<Vec<_>>()
        .join("\n");

    // Plan mode swaps the permissions footer for "⏸ plan mode on (shift+tab to
    // cycle)". A working pane under it is Planning rather than Active; every
    // other state is unaffected.
    let plan_mode = last_portion.contains("plan mode on");
    let working = if plan_mode { ClaudeState::Planning } else { ClaudeState::Active };

    // Match spinner pattern: a status phrase ending in the ellipsis glyph "…".
    // Single-word labels render as "Running…", "Cogitating…" — but Claude Code
    // also emits MULTI-WORD labels whose "…" trails a lowercase tail word, e.g.
    // "Building and verifying static musl binary…", "Baking the response…". The
    // old `[A-Z][a-z]+…` required the capitalized word to sit IMMEDIATELY before
    // "…", so every multi-word spinner was misread as Finished — an active
    // session looking idle. But bare "<letters>…" is TOO loose the other way:
    // the welcome box truncates long model names ("claude-fable-5 with high
    // effo… ·"), reading an idle session as Active forever. The timer suffix
    // disambiguates — a live spinner always renders "… (<elapsed>…", truncated
    // prose never grows a paren — so we require it. The word before "…" can end
    // in a digit too ("Wiring Postgres backups to R2…"), hence \p{N}.
    // A live spinner is unambiguous: Claude is working THIS frame. We do NOT gate
    // it on has_prompt_at_end — the TUI always renders its input box ("❯ ") at the
    // bottom of the pane even while the spinner runs above it, so that guard would
    // veto Active on essentially every frame. The genuine "stopped, waiting on me"
    // cases (selector / AskUserQuestion) are matched later and their selectors
    // never coexist with a live spinner, so they still fire when appropriate.
    // Checked FIRST — before the limit branch — because after a usage-limit hit
    // the session can resume working while the "⎿ You've hit your … limit" chrome
    // still sits in scrollback; a live spinner means it's working NOW, and Active
    // must win over that stale limit row.
    // Anchored to a line-leading spinner glyph: sessions QUOTE spinner lines in
    // prose (e.g. a recap discussing "…R2… (3m 56s…"), and an unanchored match
    // read those idle panes as Active. Real spinners always render as their own
    // line — glyph, space, phrase, "… (<elapsed>" — while quoted ones sit mid-line
    // or behind list/chrome prefixes ("- ", "⎿  "). [^…]* keeps the match inside
    // one spinner phrase so a lazy dot can't bridge from a literal "…" in prose to
    // a later "… (", and its \n keeps a settled "✻ Brewed for …" row from bridging
    // into a truncated row below ("…d… (ctrl+o to expand)"). If the glyph alphabet
    // ever grows past this set, the transcript override in get_claude_windows
    // still catches the missed Active.
    let spinner_pattern = Regex::new(r"(?m)^\s*[·✢✳✶✻✽∗*]\s+[^…\n]*[\p{L}\p{N}]… \(").unwrap();
    if spinner_pattern.is_match(&last_portion) {
        return ActivityResult { state: working, draft_content: None, plan_mode };
    }

    // Blocked on a background agent: the TUI parks on
    // "✻ Waiting for N background agents to finish" — a spinner-glyph row that
    // carries neither the "…" nor the "(elapsed)" the pattern above needs, so it
    // fell through to the prompt gate and read as Finished. Same glyph anchoring
    // as the spinner, for the same reason: sessions quote this line in prose.
    let bg_agent_pattern = Regex::new(r"(?m)^\s*[·✢✳✶✻✽∗*]\s+Waiting for \d+ background agents? to finish").unwrap();

    // Hitting the session/usage limit renders as a result row
    // "⎿  You've hit your <window> limit · resets ..." (session, weekly, or no
    // qualifier at all) usually followed by the
    // /rate-limit-options selector ("❯ 1. Stop and wait for limit to reset").
    // That selector would be claimed by the Question branch below — but this
    // isn't a question in any meaningful sense: no answer I pick unblocks the
    // session before the reset clock does. So it gets its own state, checked
    // before everything else. Anchored the same way as the API-error chrome:
    // trimmed line STARTS with "⎿" with the limit text as its immediate body,
    // so narration that merely QUOTES the chrome doesn't fire.
    // The "⚠ Usage limit reached" notice under the input box stays in the window
    // when a task list pushes the "⎿" row out of it. A background agent dying on
    // the limit is the same account's wall, and it lands below the "Waiting for"
    // row that would otherwise read as working.
    let limit_pattern = Regex::new(
        r#"(?m)^\s*(⎿\s+You['’]ve hit your (\p{L}+ )?limit|⚠\s+Usage limit reached|● Agent ".*" failed: .*You['’]ve hit your (\p{L}+ )?limit)"#,
    )
    .unwrap();
    // last_portion runs bottom-up, so the earlier match is the newer row.
    let limit = limit_pattern.find(&last_portion).map(|m| m.start());
    let wait = bg_agent_pattern.find(&last_portion).map(|m| m.start());
    match (limit, wait) {
        (Some(l), Some(w)) if w < l => return ActivityResult { state: working, draft_content: None, plan_mode },
        (Some(_), _) => return ActivityResult { state: ClaudeState::Limit, draft_content: None, plan_mode },
        (None, Some(_)) => return ActivityResult { state: working, draft_content: None, plan_mode },
        (None, None) => {}
    }

    // Check for question state FIRST: a blocking selection prompt is the
    // highest-priority signal — it means Claude has stopped and is waiting on me,
    // and it must win over leftover spinner text or active todos. Two distinct
    // renderings both mean "waiting for me to pick an option":
    //   1. Permission/selector menu: "❯ 1. Option text" (the ❯ marks the cursor)
    //   2. AskUserQuestion widget: a boxed question whose footer reads
    //      "Enter to select · ↑/↓ to navigate". This footer is unique to the
    //      widget — normal output never prints it — so it's the reliable marker.
    // The widget can be tall, so we match against the full capture, not just the
    // last 15 lines (the question header may have scrolled above last_portion).
    // The live AskUserQuestion footer is left-aligned widget chrome: trimmed, the
    // line STARTS with "Enter to select". Anchoring on the start (not a substring
    // match) rejects scrollback that merely quotes the footer mid-line — e.g. a
    // session debugging this very script, or one that captured another's pane,
    // where the text is always preceded by line numbers, prose, or code.
    // The live input box renders its mode footer ("⏵⏵ … (shift+tab to cycle)");
    // real selectors (permission / AskUserQuestion / limit) take over the pane
    // and carry their own footer instead, never this one. So while the footer is
    // up, nothing selector-shaped in the pane is a selector: it's either me
    // typing a numbered list, or Claude's narration QUOTING a selector row
    // (recaps of this very script do exactly that) — both Finished/Input, not a
    // blocking question.
    let input_box_live = last_portion.contains("shift+tab to cycle");
    // Typed text in the live input box, if any. Search `content` (top-down
    // order), NOT `last_portion`: last_portion is built bottom-up, so
    // input_box_text's own rev() would cancel out and pick the TOPMOST
    // ">"-looking line — e.g. quoted npm output ("> playwright …") in a tool
    // result — instead of the live input box at the bottom.
    // An empty box can show a dim ghost suggestion (the cursor cell, reverse video, may lead it); plain text can't tell it from typed.
    let ghost = Regex::new(r"[❯>][ \u{00A0}](?:\x1b\[[0-9;]*m)*(?:\x1b\[7m[^\x1b]\x1b\[[0-9;]*m(?:\x1b\[[0-9;]*m)*)?\x1b\[(?:\d+;)*2(?:;\d+)*m").unwrap();
    let sgr = Regex::new(r"\x1b\[[0-9;]*m").unwrap();
    let ghost_in_box = escaped
        .and_then(|e| e.lines().rev().find(|l| is_prompt_line(&sgr.replace_all(l, ""))))
        .is_some_and(|l| ghost.is_match(l));
    let typed_input = input_box_live.then(|| input_box_text(content)).flatten().filter(|_| !ghost_in_box);

    let question_selector_pattern = Regex::new(r"(?m)^\s*❯\s*\d+\.\s+.+$").unwrap();
    let is_selector = question_selector_pattern.is_match(&last_portion);
    let is_askquestion = last_portion
        .lines()
        .any(|l| l.trim_start().starts_with("Enter to select") && l.contains("↑/↓ to navigate"));
    if (is_selector || is_askquestion) && !input_box_live {
        // The prompt block: bottom lines up to Claude's last narration bullet.
        let prompt = content.lines().rev().take(30).take_while(|l| !l.starts_with('●')).collect::<Vec<_>>().join("\n");
        let state = if prompt.contains("ready to execute") {
            ClaudeState::Accept
        } else if prompt.to_lowercase().contains("merge") && Regex::new(r"#\d+").unwrap().is_match(&prompt) {
            ClaudeState::Merge
        } else {
            ClaudeState::Question
        };
        return ActivityResult {
            state,
            draft_content: None,
            plan_mode,
        };
    }

    // Check for external editor with claude-prompt temp file
    // When user opens external editor (nvim, vim, etc), Claude creates a temp file
    // like /tmp/claude-prompt-*.md - if we see this in the pane, it's a draft
    // Match only at start of line (nvim title bar) to avoid false positives from text mentioning the file
    let claude_prompt_pattern = Regex::new(r"(?m)^[/ ]*t.*/claude-prompt-([a-f0-9-]+)\.md").unwrap();
    if let Some(caps) = claude_prompt_pattern.captures(&content) {
        let uuid = &caps[1];
        let full_path = format!("/tmp/claude-prompt-{}.md", uuid);
        // Read the temp file contents for draft display
        let draft_content = fs::read_to_string(&full_path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| {
                // Get first line and truncate if needed
                let first_line = s.lines().next().unwrap_or(&s);
                if first_line.len() > 50 {
                    format!("{}...", &first_line[..50])
                } else {
                    first_line.to_string()
                }
            });
        return ActivityResult {
            state: ClaudeState::Draft,
            draft_content,
            plan_mode,
        };
    }

    // Check for draft state: user has typed something after "> "
    // The bypass permissions prompt is visible and there's actual text after "> "
    // Note: We need to distinguish real input from grey suggestions (dim text)
    // This must come BEFORE the fresh session check, as user may type on welcome screen
    if last_portion.contains("bypass permissions") {
        // Re-capture with escape codes to detect dim text (suggestions)
        if let Some(content_esc) = escaped {
            // Find the current prompt line - it has "[0m>" pattern (reset then prompt)
            // The prompt may be followed by regular space or NBSP
            if let Some(prompt_line) = content_esc.lines().find(|l| l.contains("\x1b[0m>"))
            {
                if let Some(pos) = prompt_line.find("\x1b[0m>") {
                    let after_gt = &prompt_line[pos + 5..]; // 5 = len of "\x1b[0m>"
                    // Check if this is a suggestion vs real user input
                    // Suggestions have dim text (\x1b[...2m), possibly with cursor highlight (\x1b[7m) on first char
                    // Real input has regular text without dim escapes
                    // Note: dim can be "\x1b[2m" or combined like "\x1b[0;2m"
                    let dim_pattern = Regex::new(r"\x1b\[[0-9;]*2m").unwrap();
                    let reverse_pattern = Regex::new(r"\x1b\[7m").unwrap();
                    // It's a suggestion if: has dim text OR (has reverse video followed by dim)
                    // which indicates cursor is highlighting a suggestion character
                    let has_dim = dim_pattern.is_match(after_gt);
                    let has_reverse_then_dim = reverse_pattern.is_match(after_gt) && has_dim;
                    let is_suggestion = has_dim || has_reverse_then_dim;
                    let has_content = after_gt.chars().any(|c| c.is_alphanumeric());
                    if has_content && !is_suggestion {
                        // Extract the actual draft text (strip escape codes)
                        let escape_pattern = Regex::new(r"\x1b\[[0-9;]*m").unwrap();
                        let clean_text = escape_pattern.replace_all(after_gt, "");
                        // Also strip NBSP and trim
                        let draft_text = clean_text.replace('\u{00A0}', " ").trim().to_string();
                        // Truncate if too long
                        let draft_display = if draft_text.len() > 50 {
                            format!("{}...", &draft_text[..50])
                        } else {
                            draft_text
                        };
                        return ActivityResult {
                            state: ClaudeState::Draft,
                            draft_content: if draft_display.is_empty() { None } else { Some(draft_display) },
                            plan_mode,
                        };
                    }
                }
            }
        }
    }

    // User-aborted turn: esc mid-tool-call renders result-row chrome
    // "⎿  Interrupted · What should Claude do instead?" and drops back to a live
    // prompt — same shape as the API-error row, same anchoring. Must precede
    // BOTH the fresh-session check (a `claude -c` continuation still shows the
    // welcome box, which reads as Empty on full-content match) and the
    // prompt-line gate (Finished would bury it — and todos usually still have
    // pending items here, so the Finished→Active upgrade in get_claude_windows
    // would then mislabel the session as working). But typed input wins: once I
    // start composing the "what to do instead" reply, the pane is Input, not a
    // bare interruption — same suppression the question branch uses.
    if shows_interruption(&last_portion) && typed_input.is_none() {
        return ActivityResult { state: ClaudeState::Interrupted, draft_content: None, plan_mode };
    }

    // API errors render as Claude Code's own chrome, under either of two glyphs:
    // "⎿" when a tool result carried the failure ("⎿  API Error: 529
    // Overloaded."), "●" when the turn itself died on it ("● API Error: Unable
    // to connect to API (ESERVFAIL)", or "● There's an issue with the selected model
    // (…)" when the model itself is refused). Unlike usage-limit wedges, these abort the
    // turn and DROP BACK to a live prompt — so this MUST be checked before the
    // prompt-line gate below, which would otherwise mis-read the idle "❯ " as
    // Finished and bury the failure.
    //
    // Two guards keep this from firing on Claude's own narration that QUOTES the
    // chrome (e.g. a session — like this one — discussing an API error it saw):
    //   1. A live spinner already returned Active above, so a working session
    //      that mentions the error never reaches here.
    //   2. The row must be GENUINE chrome, not quoted: the line, once trimmed,
    //      STARTS with the glyph and "API Error:" is its IMMEDIATE body — only
    //      whitespace between them. Quoted narration nests a second glyph
    //      ("⎿  ⎿  API Error:") or wraps it in prose, so "API Error:" is not the
    //      row's own first token and the anchored match rejects it.
    let api_error_pattern = Regex::new(r"(?m)^\s*[⎿●]\s+(API Error:|There's an issue with the selected model)").unwrap();
    if api_error_pattern.is_match(&last_portion) {
        return ActivityResult { state: ClaudeState::Error, draft_content: None, plan_mode };
    }


    // User has typed into the input box but not sent yet. We don't distinguish
    // empty/finished/input precisely (see README) — a non-empty input line under
    // the mode footer is enough. Comes after the spinner/draft/error branches so
    // a genuinely working or errored session still wins — but BEFORE the fresh
    // welcome check: typing on the welcome screen is input, not an empty pane.
    if typed_input.is_some() {
        return ActivityResult { state: ClaudeState::Input, draft_content: None, plan_mode };
    }

    // Check for fresh session (welcome screen) - after the draft/typed branches.
    // v2.1.15x dropped the old standalone "Tips for getting started"/"No recent
    // activity" text in favor of the banner logo, but the "Welcome back" box of
    // a RELAUNCHED claude still carries the "Tips" string. Every marker is gated
    // on the absence of conversation bullets ("●"): a relaunch/resume paints its
    // welcome UNDER the previous session's rows, and a pane that still shows a
    // conversation is that conversation's state (usually Finished via the prompt
    // gate below), not an empty one.
    let band_row = Regex::new(BAND_ROW).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    let input_box = lines.iter().rposition(|l| is_prompt_line(l));
    let sent_prompt = lines.iter().enumerate().any(|(i, l)| Some(i) != input_box && l.starts_with("❯ ") && !l[4..].trim().is_empty()); // a turn cut before its first reply leaves no "●"
    if !sent_prompt
        && !content.lines().any(|l| l.contains('●') && !band_row.is_match(l))
        && (content.contains("▐▛███") // logo's right half differs across versions

            || content.contains("No recent activity")
            || content.contains("Tips for getting started"))
    {
        return ActivityResult { state: ClaudeState::Empty, draft_content: None, plan_mode };
    }

    // A dead claude: on exit the TUI prints "Resume this session with:" and the
    // bare `claude --resume <uuid>` command, then hands the pane back to the
    // shell. Finished while its conversation is still drawn above the hint; a
    // fullscreen (alt-screen) claude takes it along on exit, leaving an empty
    // slot. Restricted to the recent tail: an exit hint deep in scrollback under
    // a RELAUNCHED claude must not shadow the live session's state.
    if dead_claude_resume_id(&last_portion).is_some() {
        let ui_above_hint = last_portion // bottom-up
            .lines()
            .skip_while(|l| !l.starts_with("Resume this session with:"))
            .skip(1)
            .take(3)
            .any(|l| l.trim_start().starts_with('─'));
        let state = if ui_above_hint { ClaudeState::Finished } else { ClaudeState::Empty };
        return ActivityResult { state, draft_content: None, plan_mode };
    }

    // The footer under the input box counts live background shells ("· 1 shell ·");
    // the recap line above the box keeps its count after the shell is gone.
    let below_input_box: String = content.lines().rev().take_while(|l| !is_prompt_line(l)).collect::<Vec<_>>().join("\n");
    if Regex::new(r"\b\d+ shells?\b").unwrap().is_match(&below_input_box) {
        return ActivityResult { state: ClaudeState::Ongoing, draft_content: None, plan_mode };
    }
    // Background agents get a row each under the box's bottom rule: "◯ <type>  <desc>  <elapsed> · ↓ <n> tokens".
    // A completed agent's row reads the same in plain text until evicted; the subagents' metas say whether any still runs (None: unknown, trust the row).
    let agent_row = Regex::new(r"^(❯ |  )[◯●] \S+ {2,}.*\d+[smh](\s·\s[↑↓] \S+ tokens)?\s*$").unwrap();
    if content.lines().rev().take_while(|l| !l.trim_start().starts_with('─')).any(|l| agent_row.is_match(l)) && subagents_live != Some(false) {
        return ActivityResult { state: ClaudeState::Ongoing, draft_content: None, plan_mode };
    }

    // A failed tool result the turn never answered: the chrome row
    // "⎿  Error: <…>" with no assistant row ("●") anywhere below it, sitting
    // above a live prompt. A turn always reacts to a tool failure, so a pane
    // that ends on one is a turn whose process died there — the pane-text twin
    // of Tail::Died. The transcript can't supply that reading when several
    // claudes share a cwd: none of their transcripts is then attributable, and
    // every one of those panes falls through to the Finished gate below.
    // Anchored like the API-error row, and against the same quoted-narration
    // risk. last_portion is bottom-up (see typed_input), so the FIRST of the two
    // rows this finds is the LOWEST one in the pane.
    let tool_error_row = Regex::new(r"^\s*⎿\s+Error:").unwrap();
    let assistant_row = Regex::new(r"^\s*●").unwrap();
    if last_portion
        .lines()
        .find(|l| tool_error_row.is_match(l) || assistant_row.is_match(l))
        .is_some_and(|l| tool_error_row.is_match(l))
    {
        return ActivityResult { state: ClaudeState::Interrupted, draft_content: None, plan_mode };
    }

    // Check if there's an input prompt line - indicates Claude is waiting for
    // input (task done). Modern Claude Code renders the prompt as "❯ "; older
    // builds used "> ". Either one means Finished.
    let has_prompt = content.lines().any(is_prompt_line);
    if has_prompt {
        return ActivityResult { state: ClaudeState::Finished, draft_content: None, plan_mode };
    }

    // Error state is reserved for Claude actually being WEDGED — chiefly running
    // out of the usage allowance. We get here only when no prompt line was
    // captured (a live prompt always means Finished, even if earlier output
    // mentioned an error). The pattern is intentionally narrow: it matches the
    // verbatim strings Claude Code prints when blocked on limits, NOT prose that
    // happens to contain the word "error" — Claude narrating a build failure in
    // its recap ("Error: No repository field…") is a finished, healthy session,
    // not an errored one.
    let error_pattern =
        Regex::new(r"(?i)(usage limit reached|approaching usage limit|5-hour limit|rate limit exceeded|too many requests)")
            .unwrap();

    if error_pattern.is_match(&last_portion) {
        return ActivityResult { state: ClaudeState::Error, draft_content: None, plan_mode };
    }

    ActivityResult { state: ClaudeState::Finished, draft_content: None, plan_mode }
}

// ----- usage limits -----
// All of the account every claude runs on (ask_llm's `current`).
// 5h + account weekly: Claude Code's statusline stdin, sunk to disk per account by claude/hooks/limits.sh
// on every render — header-fed, so as fresh as the last API call of any session on it.
// fable weekly: only /api/oauth/usage carries per-model caps, and it sticky-429s, hence the cache.

#[derive(Deserialize)]
struct StatuslineLimits {
    five_hour: Option<StatuslineWindow>,
    seven_day: Option<StatuslineWindow>,
}

#[derive(Deserialize)]
struct StatuslineWindow {
    used_percentage: f64,
    resets_at: i64,
}

fn read_statusline_limits(account: &str) -> Option<StatuslineLimits> {
    let state = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").expect("HOME is set")).join(".local/state")); // XDG spec default, same as limits.sh
    // Absent until some session on the account renders its statusline.
    let raw = fs::read_to_string(state.join(format!("claude/rate_limits/{account}.json"))).ok()?;
    Some(serde_json::from_str(&raw).unwrap_or_else(|e| panic!("rate_limits.json written by limits.sh must parse: {e}")))
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
struct FableUsage {
    used_pct: f64,
    /// None while the cap sits at 0% with no activity in the window.
    resets_at: Option<i64>,
    fetched_at: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct CacheState {
    /// "session:window_index" -> state name (as_str)
    window_states: HashMap<String, String>,
    /// by account
    fable: HashMap<String, FableUsage>,
    /// By account: unix epoch of the last fetch attempt (success or fail). Throttles retries
    /// so we don't hammer the endpoint when it's per-minute rate-limited.
    last_fetch_attempt_at: HashMap<String, i64>,
    entries: Vec<SessionEntry>,
}

#[derive(Deserialize)]
struct ClaudeCreds {
    #[serde(rename = "claudeAiOauth")]
    claude_ai_oauth: ClaudeOauth,
}

#[derive(Deserialize)]
struct ClaudeOauth {
    #[serde(rename = "accessToken")]
    access_token: String,
}

fn cache_path() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".cache/claude-sessions-state.json"))
}

fn load_cache() -> CacheState {
    let Some(p) = cache_path() else { return CacheState::default() };
    let Ok(s) = fs::read_to_string(&p) else { return CacheState::default() };
    serde_json::from_str(&s).unwrap_or_default()
}

fn save_cache(cache: &CacheState) {
    let Some(p) = cache_path() else { return };
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(s) = serde_json::to_string(cache) {
        let _ = fs::write(&p, s);
    }
}

/// `percent` is already 0..100; `resets_at` is RFC3339 (always UTC).
#[derive(Deserialize)]
struct OauthUsage {
    /// One entry per active limit; the fable cap is the one scoped to model "Fable".
    limits: Vec<UsageLimit>,
}

#[derive(Deserialize)]
struct UsageLimit {
    percent: f64,
    /// Null for a scoped limit with no activity in the window (the fable cap
    /// reports `resets_at: null` while it sits at 0%). Required-String here
    /// failed the WHOLE body's parse, blanking both columns to "?".
    resets_at: Option<String>,
    scope: Option<LimitScope>,
}

#[derive(Deserialize)]
struct LimitScope {
    model: Option<LimitModel>,
}

#[derive(Deserialize)]
struct LimitModel {
    display_name: Option<String>,
}

fn rfc3339_epoch(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())
}

/// None on any failure, so the caller keeps the cached figure.
fn fetch_fable_usage(account: &Path) -> Option<FableUsage> {
    let creds_raw = fs::read_to_string(account.join(".credentials.json")).ok()?;
    let creds: ClaudeCreds = serde_json::from_str(&creds_raw).ok()?;

    let output = Command::new("curl")
        .args([
            // -f so an HTTP 429 (the endpoint sticky-throttles a token that
            // polls it too often) is a failure, not a body we try to parse.
            "-sf", "-m", "5",
            "-H", &format!("Authorization: Bearer {}", creds.claude_ai_oauth.access_token),
            "-H", "anthropic-beta: oauth-2025-04-20",
            "-H", "anthropic-version: 2023-06-01",
            "-H", "User-Agent: claude-cli/1.0.119 (external, cli)",
            "-H", "x-app: cli",
            "https://api.anthropic.com/api/oauth/usage",
        ])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let usage: OauthUsage = serde_json::from_slice(&output.stdout).ok()?;
    let fable = usage.limits.iter().find(|l| {
        l.scope
            .as_ref()
            .and_then(|s| s.model.as_ref())
            .and_then(|m| m.display_name.as_deref())
            == Some("Fable")
    });

    let fable = fable?;
    Some(FableUsage {
        used_pct: fable.percent,
        resets_at: fable.resets_at.as_deref().map(|r| rfc3339_epoch(r).expect("server sends RFC3339")),
        fetched_at: now_epoch(),
    })
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_duration_until(target: i64) -> String {
    let remaining = target - now_epoch();
    if remaining <= 0 {
        return "?".to_string();
    }
    let days = remaining / 86400;
    let hours = (remaining % 86400) / 3600;
    let mins = (remaining % 3600) / 60;
    if days > 0 {
        format!("{}d{:02}h", days, hours)
    } else if hours > 0 {
        format!("{}h{:02}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

/// One usage limit window. `compact` renders just "<time_left> · <pct_left>";
/// `full` prefixes the limit's name so a lone value can't be misread.
struct LimitView {
    name: &'static str,
    used_pct: Option<f64>,
    resets_at: Option<i64>,
}

impl LimitView {
    fn statusline(name: &'static str, w: Option<&StatuslineWindow>) -> Self {
        LimitView { name, used_pct: w.map(|w| w.used_percentage), resets_at: w.map(|w| w.resets_at) }
    }

    /// Too old to show: the endpoint has been refusing us, and a days-old percentage reads as current.
    fn fable(f: Option<FableUsage>) -> Self {
        let f = f.filter(|f| now_epoch() - f.fetched_at < FABLE_STALE_AFTER_SECS);
        LimitView { name: "fable", used_pct: f.map(|f| f.used_pct), resets_at: f.and_then(|f| f.resets_at) }
    }

    fn left_pct(&self) -> Option<f64> {
        match self.resets_at {
            Some(reset) if now_epoch() >= reset => Some(100.0),
            _ => self.used_pct.map(|u| (100.0 - u).max(0.0)),
        }
    }

    /// A reset moment already in the past means the window rolled over with no API call since — any
    /// call would have written a fresh window — so it is genuinely untouched.
    fn compact(&self) -> String {
        if let Some(reset) = self.resets_at {
            if now_epoch() >= reset {
                return "100%".to_string();
            }
        }
        let pct_left = match self.left_pct() {
            Some(left) => format!("{left:.0}%"),
            None => "?".to_string(),
        };
        let time_left = match self.resets_at {
            Some(t) => format_duration_until(t),
            None => "?".to_string(),
        };
        format!("{time_left} · {pct_left}")
    }

    fn full(&self) -> String {
        format!("{}: {}", self.name, self.compact())
    }
}

fn format_usage_header(account: &str, live: Option<&StatuslineLimits>, fable: Option<FableUsage>, compact: bool) -> String {
    let total = LimitView::statusline("total", live.and_then(|l| l.five_hour.as_ref()));
    let weekly = LimitView::statusline("weekly", live.and_then(|l| l.seven_day.as_ref()));
    let fable = LimitView::fable(fable);
    let limits = if compact {
        // Two cells: the second is whichever weekly binds first; unknown sorts last.
        let tighter = if weekly.left_pct().unwrap_or(f64::MAX) <= fable.left_pct().unwrap_or(f64::MAX) { weekly } else { fable };
        vec![total, tighter]
    } else {
        vec![total, weekly, fable]
    };
    let limits = limits.iter().map(|l| if compact { l.compact() } else { l.full() }).collect::<Vec<_>>().join(" | ");
    if compact { limits } else { format!("account {account} | {limits}") }
}

fn current_state_map(windows: &[ClaudeWindow]) -> HashMap<String, String> {
    windows
        .iter()
        .map(|w| (format!("{}:{}", w.session, w.window_index), w.state.as_str().to_string()))
        .collect()
}

/// Minimum seconds between fetch attempts. The /api/oauth/usage endpoint
/// applies a sticky per-token rate-limit — at 60s the eww pollers earned a
/// standing 429 and the header showed "?" for days. Windows are 5h/7d, so
/// nothing is lost by asking rarely.
const FETCH_THROTTLE_SECS: i64 = 600;
const FABLE_STALE_AFTER_SECS: i64 = 3600;

/// Refetch when:
/// - no prior state to compare against, or
/// - no fable figure cached yet, or its window elapsed, or
/// - a window just transitioned INTO active/finished/question.
/// Always gated by FETCH_THROTTLE_SECS since last attempt.
fn should_recompute(prev: &CacheState, windows: &[ClaudeWindow], account: &str) -> bool {
    // Throttle: respect minimum gap between attempts (success OR failure)
    if let Some(&last) = prev.last_fetch_attempt_at.get(account) {
        if now_epoch() - last < FETCH_THROTTLE_SECS {
            return false;
        }
    }

    if prev.window_states.is_empty() {
        return true;
    }
    let Some(fable) = prev.fable.get(account) else { return true };
    if fable.resets_at.is_some_and(|reset| now_epoch() >= reset) {
        return true;
    }
    for w in windows {
        let key = format!("{}:{}", w.session, w.window_index);
        let new_state = w.state.as_str();
        let old_state = prev.window_states.get(&key).map(|s| s.as_str()).unwrap_or("");
        if old_state != new_state
            && matches!(
                w.state,
                ClaudeState::Active
                    | ClaudeState::Planning
                    | ClaudeState::Finished
                    | ClaudeState::Question
                    | ClaudeState::Stuck
                    | ClaudeState::Partial
                    | ClaudeState::Answered
                    | ClaudeState::Ongoing
            )
        {
            return true;
        }
    }
    false
}

fn main() {
    let args = Args::parse();

    if args.cached {
        let mut sessions = Sessions::new(View::from(&args), args.markup);
        sessions.entries = load_cache().entries;
        assert!(!sessions.entries.is_empty(), "no cached rows: claude_sessions hasn't polled since the cache gained them");
        if !args.targets {
            println!("{sessions}");
            return;
        }
        colored::control::set_override(true); // piped into fzf --ansi
        let rendered = sessions.to_string();
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), sessions.entries.len(), "a row's trailing text spans lines");
        for (e, line) in sessions.entries.iter().zip(lines) {
            println!("{}\t{line}", e.target_id);
        }
        return;
    }

    let windows = get_claude_windows(args.vote);
    sync_sleep(&windows);

    // Group windows by session to find sessions with non-empty windows
    let mut session_windows: HashMap<String, Vec<&ClaudeWindow>> = HashMap::new();
    for window in &windows {
        session_windows
            .entry(window.session.clone())
            .or_default()
            .push(window);
    }

    // Find sessions that have at least one real session slot: a non-empty
    // window OR a live (if fresh) claude. Used below to hide shell-only
    // claude-named windows in sessions where actual claudes exist.
    let sessions_with_non_empty: HashSet<String> = session_windows
        .iter()
        .filter(|(_, wins)| {
            wins.iter()
                .any(|w| w.state != ClaudeState::Empty || w.claude_running)
        })
        .map(|(session, _)| session.clone())
        .collect();

    // Collect results. Empty DEDUP applies only to claude-named windows sitting
    // at a shell — a live claude on its welcome screen is a real session the
    // user opened and must always be shown ("skip empty" used to swallow it):
    //   - shell windows in sessions that have real claudes are hidden entirely
    //   - all-shell sessions collapse to a single empty row
    let mut results: Vec<&ClaudeWindow> = Vec::new();
    let mut seen_empty_session: HashSet<&str> = HashSet::new();

    for window in &windows {
        if window.state == ClaudeState::Empty && !window.claude_running {
            if sessions_with_non_empty.contains(&window.session) {
                continue;
            }
            if seen_empty_session.contains(window.session.as_str()) {
                continue;
            }
            seen_empty_session.insert(&window.session);
        }
        results.push(window);
    }

    // Sort by session name, then window index
    results.sort_by(|a, b| {
        a.session
            .cmp(&b.session)
            .then(a.window_index.cmp(&b.window_index))
    });

    // Build Sessions struct
    let mut sessions = Sessions::new(View::from(&args), args.markup);
    for window in results {
        sessions.add(SessionEntry {
            name: window.session.clone(),
            window_index: window.window_index,
            target_id: window.target_id.clone(),
            state: window.state,
            active_todo: window.active_todo.clone(),
            draft_content: window.draft_content.clone(),
            summary: window.summary.clone(),
            model: window.model.clone(),
            context: window.context,
            votes: window.votes,
        });
    }
    sessions.sort();

    let account_dir = ask_llm::providers::claude::accounts::Accounts::home().current().expect("every claude runs on an account, which `cl rotate-acc` sets");
    let account = account_dir.file_name().expect("an account is a dir").to_str().expect("account names are utf-8").to_string();
    let mut cache = load_cache();
    let did_attempt = should_recompute(&cache, &windows, &account);
    if did_attempt {
        if let Some(fresh) = fetch_fable_usage(&account_dir) {
            cache.fable.insert(account.clone(), fresh);
        }
        cache.last_fetch_attempt_at.insert(account.clone(), now_epoch());
    }
    let live = read_statusline_limits(&account);
    let header = format_usage_header(&account, live.as_ref(), cache.fable.get(&account).copied(), args.compact);
    cache.window_states = current_state_map(&windows);
    cache.entries = sessions.entries;
    save_cache(&cache);
    sessions.entries = cache.entries;

    if args.json {
        println!("{}", serde_json::to_string(&sessions.entries).unwrap());
    } else if args.markup {
        // Header is purely informational; left uncolored so it inherits the
        // widget's default text color (the eww label's own styling).
        println!("{}", pango_escape(&header));
        println!("{}", sessions);
    } else {
        println!("{}", header.dimmed());
        println!("{}", sessions);
    }
}

#[cfg(test)]
mod tests {
    //! Snapshot tests for the terminal-state classifier.
    //!
    //! Every regression this script has ever had lived in `classify_activity`:
    //! a real pane that got read as the wrong `ClaudeState`. These tests pin that
    //! function against REAL captured pane dumps — no tmux, no /proc, no mocks.
    //!
    //! ## Fixture layout (`tests/fixtures/<claude version>/`)
    //! The version directory is the claude code that drew the pane (its banner, or
    //! `"version"` in its transcript); ones below `OLDEST_CLAUDE_VERSION` are skipped.
    //! - `<state>__<name>.txt`  — plain `tmux capture-pane -p` output. The
    //!   `<state>` prefix (before `__`) is the EXPECTED state and is asserted.
    //! - `<state>__<name>.esc`  — OPTIONAL companion: escape-coded
    //!   `tmux capture-pane -p -e` output. Only the draft path consults it; if
    //!   absent the classifier is told the escaped capture is unavailable.
    //! - `<state>__<name>.jsonl` — OPTIONAL companion: tail of the session's
    //!   transcript. States now come from pane text AND the transcript (the
    //!   active↔finished deliberation), so fixtures for that path persist both.
    //!   The prefix names the FINAL state after `refine_finished`, letting one
    //!   pane dump pin both verdicts (same .txt, different .jsonl).
    //! - `<state>__<name>.start` — OPTIONAL companion: one RFC3339 line, when the
    //!   pane's claude started. Absent means "unknown", the same None production
    //!   passes when /proc won't say.
    //!
    //! ## Adding a case (the whole point — trivial, no code edit)
    //! Capture a live pane in the state you want to lock in:
    //!     tmux capture-pane -t <sess>:<win> -p -S -50   > tests/fixtures/<version>/question__askwidget.txt
    //!     # only for draft cases, also grab the escaped capture:
    //!     tmux capture-pane -t <sess>:<win> -p -e -S -10 > tests/fixtures/<version>/draft__typed.esc
    //!     # for active/finished deliberation cases, persist the transcript tail:
    //!     tail -n 15 ~/.claude/projects/<proj>/<session>.jsonl > tests/fixtures/<version>/finished__idle.jsonl
    //! Then `cargo insta accept` to record its full ActivityResult snapshot.
    //! The filename-prefix assertion runs automatically.

    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_resume_keeps_launch_flags_but_not_the_opening_prompt_or_what_the_transcript_restores() {
        let argv = [
            "/etc/profiles/per-user/v/bin/claude",
            "--dangerously-skip-permissions",
            "--append-system-prompt",
            "be terse",
            "--permission-mode",
            "plan",
            "Plan file: x.md. Select it and submit for approval",
            "--model",
            "opus",
            "--session-id",
            "d9010131-af87-4374-b100-1e90fd0ebf54",
            "--settings",
            "{}",
        ];
        let cmdline: Vec<u8> = argv.iter().flat_map(|a| a.bytes().chain([0])).collect();
        assert_eq!(
            resume_flags(&cmdline).unwrap(),
            ["--allow-dangerously-skip-permissions", "--append-system-prompt", "be terse", "--settings", "{}"]
        );
        assert_eq!(resume_flags(b"claude\0--resume\0"), Some(vec![]));
        assert_eq!(resume_flags(b"claude\0--worktree\0w\0"), None);
    }

    /// Cases captured under an older claude code are skipped: its UI is no longer what panes show.
    const OLDEST_CLAUDE_VERSION: [u32; 3] = [2, 1, 154];

    fn parse_version(s: &str) -> Option<[u32; 3]> {
        let mut parts = s.split('.').map(|p| p.parse().ok());
        let v = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(v)
    }

    /// Every `tests/<kind>/<claude version>/*.<ext>` case at or above `OLDEST_CLAUDE_VERSION`.
    pub(crate) fn versioned_cases(kind: &str, ext: &str) -> Vec<PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(kind);
        let mut cases = Vec::new();
        for entry in fs::read_dir(&root).unwrap_or_else(|e| panic!("read {root:?}: {e}")) {
            let path = entry.unwrap().path();
            if !path.is_dir() {
                assert!(
                    path.extension().is_none_or(|x| x != ext),
                    "{path:?} carries no claude code version; move it under {root:?}/<version>/"
                );
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy();
            let version = parse_version(&name)
                .unwrap_or_else(|| panic!("{path:?}: directory name must be a claude code version like 2.1.154"));
            if version < OLDEST_CLAUDE_VERSION {
                eprintln!("skipping {path:?}: older than cutoff {OLDEST_CLAUDE_VERSION:?}");
                continue;
            }
            cases.extend(
                fs::read_dir(&path)
                    .unwrap_or_else(|e| panic!("read {path:?}: {e}"))
                    .map(|e| e.unwrap().path())
                    .filter(|p| p.extension().is_some_and(|x| x == ext)),
            );
        }
        // Deterministic order so the snapshot review list is stable run-to-run.
        cases.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        assert!(!cases.is_empty(), "no *.{ext} cases in {root:?} at or above {OLDEST_CLAUDE_VERSION:?}");
        cases
    }

    /// `.start` companion: when the claude in the pane began, RFC3339. Stands in
    /// for the /proc read production does, so a fixture can pin whether a
    /// half-turn belongs to the process still sitting there or to a dead one.
    fn proc_start_companion(txt: &Path) -> Option<std::time::SystemTime> {
        let raw = fs::read_to_string(txt.with_extension("start")).ok()?;
        let secs = rfc3339_epoch(raw.trim()).expect("`.start` companion holds one RFC3339 stamp");
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64))
    }

    /// Parse the expected state out of a fixture filename's `<state>__` prefix.
    fn expected_state_from_name(stem: &str) -> ClaudeState {
        let prefix = stem.split("__").next().expect("fixture name has a prefix");
        match prefix {
            "empty" => ClaudeState::Empty,
            "active" => ClaudeState::Active,
            "planning" => ClaudeState::Planning,
            "finished" => ClaudeState::Finished,
            "draft" => ClaudeState::Draft,
            "question" => ClaudeState::Question,
            "accept" => ClaudeState::Accept,
            "merge" => ClaudeState::Merge,
            "input" => ClaudeState::Input,
            "error" => ClaudeState::Error,
            "limit" => ClaudeState::Limit,
            "interrupted" => ClaudeState::Interrupted,
            "ongoing" => ClaudeState::Ongoing,
            other => panic!(
                "fixture {stem:?} has unknown state prefix {other:?}; \
                 name it <state>__<desc>.txt"
            ),
        }
    }

    /// A limit hit appends a "<synthetic>" assistant turn billed at zero tokens.
    #[test]
    fn context_survives_a_limit_hit() {
        let path = std::env::temp_dir().join(format!("claude_sessions_limit_ctx_{}.jsonl", std::process::id()));
        let usage = |n: u64| serde_json::json!({"input_tokens": n, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 0});
        let records = [
            serde_json::json!({"type": "assistant", "message": {"model": "claude-opus-5-5", "usage": usage(900_000)}}),
            serde_json::json!({"type": "assistant", "message": {"model": "<synthetic>", "usage": usage(0)}}),
        ];
        fs::write(&path, records.map(|r| r.to_string()).join("\n")).unwrap();
        let context = context_tokens(&path);
        fs::remove_file(&path).unwrap();
        assert_eq!(context, Some(900_000));
    }

    /// A screenshot tool_result runs to hundreds of KB; the record before it must still be reached.
    #[test]
    fn a_record_larger_than_the_tail_window_is_still_read() {
        let path = std::env::temp_dir().join(format!("claude_sessions_huge_tail_{}.jsonl", std::process::id()));
        let records = [
            serde_json::json!({"type": "assistant", "timestamp": "2026-11-12T11:48:42Z", "message": {"model": "claude-opus-5-5", "role": "assistant", "stop_reason": "tool_use", "usage": {"input_tokens": 1000}}}),
            serde_json::json!({"type": "user", "timestamp": "2026-11-12T11:48:43Z", "message": {"role": "user", "content": [{"type": "tool_result", "content": "x".repeat(1024 * 1024)}]}}),
        ];
        fs::write(&path, records.map(|r| r.to_string()).join("\n")).unwrap();
        let restored_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(rfc3339_epoch("2026-11-12T12:05:48Z").unwrap() as u64);
        let read = (transcript_tail(&path, Some(restored_at)), latest_model(&path), context_tokens(&path));
        fs::remove_file(&path).unwrap();
        assert_eq!(read, (Some(Tail::Died), Some("opus-5-5".to_string()), Some(1000)));
    }

    /// Walk every `*.txt` fixture, classify it, and assert two things:
    ///   1. the classified state equals the filename's `<state>__` prefix, and
    ///   2. the full ActivityResult matches its recorded insta snapshot.
    /// Drop a new correctly-named `.txt` in and it's covered with zero code edits.
    #[test]
    fn fixtures_classify_to_their_named_state() {
        for txt in versioned_cases("fixtures", "txt") {
            let stem = txt.file_stem().unwrap().to_string_lossy().to_string();
            let plain = fs::read_to_string(&txt).unwrap_or_else(|e| panic!("read {txt:?}: {e}"));

            // Companion escaped capture, only present for draft fixtures.
            let esc = fs::read_to_string(txt.with_extension("esc")).ok();
            let result = classify_activity(&plain, esc.as_deref(), None);

            // Companion transcript tail, only present for fixtures pinning the
            // active↔finished deliberation. Replayed through the same
            // refine_finished the production Finished arm uses (todos-fallback
            // pinned to false — fixtures carry no todo files).
            let jsonl = txt.with_extension("jsonl");
            let (final_state, verdict) = if jsonl.exists() {
                let verdict = transcript_tail(&jsonl, proc_start_companion(&txt));
                // Production consults the transcript only for a Finished pane;
                // a pane that decides for itself keeps its own reading, and the
                // companion goes on pinning what the transcript says in case it
                // is the only reader (an unattributable transcript is the norm
                // once several claudes share a cwd).
                let state = if result.state == ClaudeState::Finished {
                    ClaudeState::refine_finished(verdict, false, result.plan_mode)
                } else {
                    result.state
                };
                (state, verdict)
            } else {
                (result.state, None)
            };

            let expected = expected_state_from_name(&stem);
            assert_eq!(
                final_state, expected,
                "fixture {stem:?} resolved to {final_state:?} (pane: {:?}, transcript: {verdict:?}), \
                 expected {expected:?}",
                result.state
            );

            // Full-result snapshot catches subtler drift (wrong extracted
            // question text, wrong truncation) the state check alone can't see.
            // Transcript-arbitrated fixtures also pin the verdict itself.
            if jsonl.exists() {
                insta::assert_debug_snapshot!(stem.clone(), (result, verdict));
            } else {
                insta::assert_debug_snapshot!(stem.clone(), result);
            }
        }
    }
}
