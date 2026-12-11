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
- **Binary patches, ~450ms to ready.** Patched modules lose their bytecode (`detach-claude-bytecode.py`) and parse from source:
  16 modules, 9.4MB, mostly chunk-e7v5b1rc (6.4MB) and chunk-mrszhca0 (2.2MB). Not recoverable: claude ships one JSC
  *linked* bytecode payload (`HAS_LINKED_BYTECODE_PAYLOAD`, shared string table), and bun's loader ignores any module bytecode
  outside it (oven-sh/bun `src/standalone_graph/StandaloneModuleGraph.rs` ~L1460, "an executable someone edited has no bytecode").
  Tried: recompiling each patched module with the binary's own bun (claude ELF with its `---- Bun! ----` trailer broken *is* plain
  bun 1.4.6+1ed812db0), appending source+bytecode to a grown `.bun` section, 128-aligned. Runs, but bytecode is never handed to JSC
  (corrupting it doesn't crash; corrupting a toy exe's does). Only way back: re-encode the whole linked payload = rebuild the app.
- **plugin-dev-fork marketplace broken (fixed 2026-12-11).** Fork lacked `.claude-plugin/`: 4× EISDIR + cache-miss per start, plugin
  never loaded. commands_load 337 → 69ms.
- **anthropics/claude-code emptied `plugins/` (2026-12-11)**: code-review / feature-dev / frontend-design moved to claude-plugins-official.
- **chrome-devtools MCP via npx**: ~1s CPU per session resolving the package; now a pinned fetchzip run by node, update check off.
- Code Mode: +2.3s CPU in the first seconds, off the ready path (user choice).
- ponytail SessionStart (node + codebase map) 1.2s, codex 0.24s: after ready.
- `cl` wrapper (ask_llm, systemd-run scope, jq on ~/.claude.json): ~150ms.
