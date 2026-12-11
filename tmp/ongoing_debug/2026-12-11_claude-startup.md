# Claude Code startup time

Problem: `cl` → usable prompt felt slow (~1.7–2.4s at load 20–30).

Measure: `CLAUDE_CODE_PROFILE_STARTUP=1 claude` writes `~/.claude/startup-perf/<session>.{txt,json}` **on exit** (not on a timer).
Wall marks are load-sensitive (other agents build constantly); compare variants by process CPU (`/proc/<pid>/stat` 14+15) and by
median of the `mods_session_start_end` mark over ≥4 runs, alternating variants.

## Where the time goes (ready ≈ mods_session_start_end)
```
cli_entry ─ import 500–700ms ─┬─ commands_load ─ hooks/plugins init ─ render ─ ready 1.7s
  (unpatched: 130ms)          │   337ms → 69ms after fix below
                              └ MCP connect, SessionStart hooks, Code Mode: async, after ready
```

## Levers
- **Binary patches: ~450ms to ready (fixed 2026-12-11 by rebuilding).** Upstream ships one JSC *linked* bytecode payload
  plus a *prelinked* module graph; bun ignores module bytecode outside the payload (oven-sh/bun
  `src/standalone_graph/StandaloneModuleGraph.rs`), so patched modules parsed from source (16 modules, 9.4MB).
  Dead ends: per-module bytecode appended to the section (ignored); relocating the payload and extending it over
  per-module blobs (accepted, but prelinked modules wire import/var slots from the graph, so reprinted modules got
  wrong bindings: `kj.join is not a function`); the stored per-module source hash also has to match (`HAS_SOURCE_HASHES`).
  Fix: `hosts/v-laptop/rebuild-claude.py`. The claude ELF with its `---- Bun! ----` trailer broken *is* the exact bun
  (1.4.6+1ed812db0). Extract every module, `Bun.build` them again with upstream's compile options read from the
  graph (exec argv, jit policy, autoload flags), record a `--bytecode-order` profile by starting the result
  (offline it stops at the connectivity check; the profile matches one from a real session), build again with it.
  Result graph flags equal upstream's 0x3bff. Unpatched rebuild matches upstream (import 117 vs 123ms).
  Patched: import 675 → 156ms, ready ~2.0 → ~0.86s.
  Gotchas: `import.meta.require("/$bunfs/root/chunk…")` (1061×) is invisible to the bundler, so it's rewritten to
  `require`; embedded files keep their names (code reads them by path string) and get upstream's loader byte back
  (text/napi; Bun.build records `file`).
- **plugin-dev-fork marketplace broken (fixed 2026-12-11).** Fork lacked `.claude-plugin/`: 4× EISDIR + cache-miss per start, plugin
  never loaded. commands_load 337 → 69ms.
- **anthropics/claude-code emptied `plugins/` (2026-12-11)**: code-review / feature-dev / frontend-design moved to claude-plugins-official.
- **chrome-devtools MCP via npx**: ~1s CPU per session resolving the package; now a pinned fetchzip run by node, update check off.
- Code Mode: +2.3s CPU in the first seconds, off the ready path (user choice).
- ponytail SessionStart (node + codebase map) 1.2s, codex 0.24s: after ready.
- `cl` wrapper (ask_llm, systemd-run scope, jq on ~/.claude.json): ~150ms.
