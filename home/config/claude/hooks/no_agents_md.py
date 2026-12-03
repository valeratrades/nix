#!/usr/bin/env python3
"""PreToolUse(Write|Edit|Bash): no new AGENTS.md. Instructions live in CLAUDE.md, architecture in docs/ARCHITECTURE.md, invariants in docs/spec/."""
import json
import os
import re
import sys

e = json.load(sys.stdin)
tool, inp, cwd = e.get("tool_name"), e.get("tool_input", {}), e.get("cwd", os.getcwd())


def creates(path):
	return os.path.basename(path) == "AGENTS.md" and not os.path.exists(os.path.join(cwd, os.path.expanduser(path)))


if tool in ("Write", "Edit"):
	hit = creates(inp.get("file_path", ""))
else:
	cmd = inp.get("command", "")
	targets = re.findall(r"""(?:>>?|\btee\s+(?:-\S+\s+)*|\btouch\s+|\b(?:cp|mv|ln|install)\s+(?:-\S+\s+)*\S+\s+)["']?([^\s;&|"']*AGENTS\.md)""", cmd)
	hit = any(creates(t) for t in targets)

if hit:
	print("Blocked: no AGENTS.md. Agent instructions go in CLAUDE.md; architecture in docs/ARCHITECTURE.md; invariants in docs/spec/.", file=sys.stderr)
	sys.exit(2)
