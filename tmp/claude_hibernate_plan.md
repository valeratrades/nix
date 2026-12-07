# claude hibernation

## Why
Idle claudes hold 0.5-13 GB each; freezing (cgroup freezer) stops their CPU but keeps every page, so a dozen
settled sessions out of sight still pushed the machine into earlyoom today. A claude that is out of sight and
settled for long should hold nothing, and come back by itself, as the same session with the same settings, the
moment its window is shown (or something types into it).

## Shape

```
            visible / busy / waiting / input queued / live bg work
   awake  <-----------------------------------------------------+
     |  out of sight, awaits_me, transcript idle >= FREEZE_AFTER |
     v                                                           |
   frozen (cgroup freezer, RAM kept)  -- thaw.sh on switch, poll --+
     |  + hidden >= HIBERNATE_AFTER, registry status idle,
     |    state settled, argv understood, cwd unmoved, no queued input
     v
   hibernated: claude_sessions writes marker, SIGTERM -> claude's own graceful shutdown (1.6 s, transcript flushed)
     fish `claude` loop sees marker -> stty raw -echo -> tmux wait-for claude-wake-<key>
     wake = rename marker -> .woken + wait-for -S   (thaw.sh on switch | poll: visible or tty input queued)
     relaunch: marker's flags + --resume <registry id> + --model/--effort/--permission-mode from the transcript
```

Roles: `claude_sessions` decides WHEN (policy, display, input rescue); fish `claude` owns HOW (loop, relaunch);
`claude_thaw.sh` is the instant wake on window switch. Marker: `$XDG_RUNTIME_DIR/claude-hibernate/<tmux server pid><pane id>`,
NUL-separated: session id, transcript, state, resume flags. Exactly one wake signal per hibernation: the waker that wins
the atomic rename signals; fish waits exactly once per hibernation, so no stale tmux wait-for flag survives.

## Evidence (claude 2.1.326, isolated tmux server, haiku throwaways)
- SIGTERM -> `shutdown(143)`: graceful path (cleanup, SessionEnd hooks, transcript flush incl. a final permission-mode record,
  registry json removed, resume hint printed), exits in 1.6 s. SIGINT is the same path with code 0. No patch needed.
- Plain `--resume` with the launch argv restores the conversation view but NOT session-only switches: /model, /effort and
  shift+tab mode reverted (sonnet->haiku, high->medium, auto->bypass). Transcript carries the truth: last
  `permission-mode` record (written at turn end and at shutdown, not on toggle) and the last `repl_main_thread`
  api-request's params.model / output_config.effort. Read after exit, so the shutdown record is included.
- Positional prompt (clp, cl review, `cl "..."`) would be re-sent by --resume: stripped. Flags outside a known table -> never hibernated.
- Bytes queued in the pty while claude can't read (frozen, starting up) arrive as one chunk; text+Enter over ~100 chars is
  taken as a paste and NOT submitted (reproduced; short ones submit). Live claude reading text then Enter separately submits.
  -> claude_sessions drains queued input (FIONREAD + read on the pane tty) of frozen/hibernated claudes, thaws/wakes, and
     re-types it via `send-keys -H` with Enter sent separately once claude can read (frozen: at once; resumed: registry idle).
- Startup on wake: ~4-5 s to first paint (fullscreen alt screen; until then the pane shows the exit hint).
- Registry `~/.claude/sessions/<pid>.json` `status` = busy | waiting (dialog/question/elicitation) | idle: claude's own signal,
  same as 2.1.333+ mod event `session.state`; used instead of pane scraping for busy/waiting.

## Never hibernate (each loses state that lives only in the process)
- busy (live turn), waiting (dialog/question/plan-accept answer would be lost), Ongoing (bg shells/agents/monitors die with it)
- Draft/Input: unsent text in the input box is not persisted
- Empty: no transcript to resume
- Error/Limit: retrying / account rotation resumes them
- ScheduleWakeup/CronCreate issued by this process: in-process timers die with it (scan transcript since process start)
- registry cwd != launch cwd (EnterWorktree): resume would land in the launch dir
- claude not launched by the loop-capable fish wrapper (no CLAUDE_HIBERNATE_MARK in its environ): it would just exit
- pty input queued

## Trade-offs
- SIGTERM over a binary patch: claude's own shutdown already flushes and prints the hint; a patch would only add
  capturing in-memory model/effort/mode, which the transcript gives post-exit for free (loss: a /model or /effort switch
  made after the last request and never used). Patches churn every release (another agent is porting them now).
- Marker + fish loop over tmux respawn/send-keys of a resume command: keeps env (clc/clm proxies, account, memory dir),
  cwd, pane, history; no typed command in fish history.
- tmux wait-for over a stdin-reading waiter: no custom binary; input arriving while hibernated is handled by the poll
  (<= 3 s, only while the eww bar polls).
- Hidden-time tracked as pane option @claude_seen (set by thaw.sh on switch, by the poll while visible): a glance
  resets the clock, no cache schema.
- Peer messages (SendMessage over cc-socks): a hibernated session has no socket and no registry entry, so it is absent
  from ListAgents until shown; senders fail loudly instead of hanging. Frozen: pending connections on its socket thaw it.
  A 2.1.333+ mod (session.send/session.receive/prompt.change) could route messages to a hibernated session; deferred
  until the 2.1.337 port lands.

## Constants
FREEZE_AFTER 2 min (unchanged), HIBERNATE_AFTER 10 min out of sight and transcript-idle: wake costs ~5 s, so it should
only hit sessions not glanced at recently. On 2.1.337 an idle claude no longer burns CPU (0.3%, ~365 MB flat), so the payoff is
RAM only: 0.4-0.5 GB per settled fresh claude, several GB for long ones; frozen and hibernated now differ mostly in that.

## Status
Done. E2E on 2.1.326 and again on 2.1.337 (isolated tmux server, haiku throwaways, MemoryMax=3G): hibernate, wake on window
switch with mode/model/effort restored, reply works; keys typed into a hibernated pane wake it and get retyped + submitted;
keys into a frozen pane and a peer connect to a frozen socket thaw it; a draft-holding claude never hibernates; a claude being
hibernated stays thawed until it exits (marker excludes it from freezing).
