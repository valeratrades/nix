# Claude TUIs eat the machine: idle CPU burn, RSS growth, earlyoom kills

Problem: claude-code 2.1.326 TUIs (bun) burned 1-2.5 cores each on GC even idle for days and grew RSS to 4-13 GB; with ~10 sessions plus horizon builds, RAM+swap ran out and earlyoom killed processes.

## Established
- Cause fixed upstream; 2.1.337 deployed (bbac8585): fresh idle session 0.3% CPU, RSS flat ~365 MB (2.1.326: ~250% CPU, growing). Changelog 2.1.333: idle CPU when a settings file links into /nix/store; multi-GB growth while builds churn files.
- earlyoom policy (os/nixos/desktop/services/earlyoom.nix): avoiding claude alone made it SIGKILL ~100 fish/nvim, closing their tmux windows. Avoid list now covers fish/nvim/tmux/sway too, so among the avoided the biggest (a bloated claude) goes first; builds preferred.
- cgroup freeze of the per-claude scope: 0 CPU, fish job control intact (SIGSTOP is not: fish takes the terminal back). Keeps RAM.
- Frozen claude + input (send-keys, peer messages): bytes queue in the pty; text+Enter over ~100 chars arrives as one paste chunk and is not submitted. SIGTERM to a frozen claude stays pending; the 3 s poll re-freezes it unless excluded.
- Unifying GC across sessions: impossible, heaps are per-process.

## Status
- Hibernation live (4fc8a459): verified in production 23:40, four settled out-of-sight sessions exited (0 RAM); window switch brought one back in 6.5 s, same session. Claudes launched before 4fc8a459 lack CLAUDE_HIBERNATE_MARK and only freeze until relaunched.
- After the fixes, claudes total ~4 GB; the remaining pressure is rust-analyzer (6 instances, ~15 GB via lspmux) and horizon rustc (~9 GB per crate build).
