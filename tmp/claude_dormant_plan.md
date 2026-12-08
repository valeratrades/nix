# claude dormancy

## Why
A settled claude out of sight must keep its screen and every bit of in-process state (draft, background work, wakeups, MCP and
peer connections), hold no RAM, and come back the moment it is shown, typed into or messaged. Exiting (hibernation) freed the RAM
but closed the GUI and lost in-process state (~5 s resume); the freezer kept the GUI but all its RAM, and needed a 3 s poll to
notice input (and retyping, since queued text+Enter reads as a paste).

## Shape
See home/scripts/claude_sessions/README.md, "Dormancy". In short: SIGUSR1 -> full GC, main thread blocks in poll(2) on the tty
and the process's listening sockets; claude_sessions then sets the scope's memory.zswap.max=0 and writes memory.reclaim.
Input / peer connect / SIGUSR2 -> MADV_WILLNEED readahead of all anonymous memory, event loop resumes.

## Evidence (2.1.337, haiku throwaways, MemoryMax=3G, isolated tmux server)
| | memory.current | anon | disk swap | zswap pool |
|-|-|-|-|-|
| settled, awake | 310-385 MB | 300-340 MB | 0 | 0 |
| memory.reclaim alone (no patch), right after | 87 MB | 2 MB | 318 MB | 78 MB (313 MB compressed 4:1) |
| same, 1-10 min later | 200-215 MB | 150-160 MB | 260 MB | 40 MB |
| dormant + reclaim, zswap.max=0 | 5-8 MB | 0-2 MB | 290-330 MB | 0 |
| dormant, 15 min later | ~40 MB | ~30 MB | | 0 | (fs.watch thread: events from other sessions' files; re-reclaimed past 16 MB)

- No patch: the idle event loop (plugin-update watch every 2 s, stall detector, heartbeats, 135 setIntervals) and its GC fault
  ~150 MB back within a minute, and keep it.
- Dormant: main thread does nothing; remaining activity is bun's fs.watch thread (inotify on ~/.claude, settings, cwd: ~80 B
  per distinct event, bursts of ~10 MB), mi-scavenger, HTTP client. CPU over 60 s dormant: 1 tick.
- Wake latency, keystroke to echo (tmux capture): awake 24-56 ms; dormant, from disk swap, without readahead 2675 ms, with
  MADV_WILLNEED readahead 493 ms; woken by window switch (SIGUSR2) 1 s before typing: 48 / 56 ms; from zswap with readahead 931 ms
  (zswap decompresses synchronously, so disk is both less RAM and faster).
- 300-char send-keys into a dormant claude: complete in the input box after 601 ms, nothing lost; Enter sent apart submits.
- Peer SendMessage to a dormant claude: wakes on its listening socket, handles and answers at once.
- Draft typed, window hidden, dormant + reclaimed to 5 MB, window shown: draft intact, typing appends (26 ms).
- Screen (capture-pane -e) identical before dormancy, while dormant and after a wake that is not typed into.

## Trade-offs
- Timers that come due while dormant fire late (on wake), as under the freezer; claudes with ScheduleWakeup/CronCreate armed in
  this process never go dormant (transcript scan), so wakeups keep their time.
- wchan (`poll_schedule_timeout`) as the dormancy flag: kernel symbol, but stateless and atomic with the process; a rename would
  make claude_sessions re-signal every poll (visible as a GC per poll), not hang anything.
- Disk swap over zswap: ~300 MB of swap partition per dormant claude, ~0.5 s cold first keystroke (window switch prewarms).
- No in-process cache dropping or Bun.shrink(): RAM is the target, swap holds the cold pages; shrink would discard JIT code and
  slow the wake.
- Exit + pty waiter alternative: 0 RAM and 0 swap, but loses in-process state and pays ~5 s startup (measured under hibernation:
  4-6.5 s): fails "everything intact, back instantly".
- `tengu_event_loop_stall` telemetry fires once per wake (the stall detector reads the poll as a stall), as after laptop suspend.
