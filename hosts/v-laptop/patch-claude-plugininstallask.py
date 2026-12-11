#!/usr/bin/env python3
"""Never ask "Turn on the plugins ...? They were installed while this session was open"; post the non-interactive
"/reload-plugins to activate" notice instead (the one upstream posts when the reload is held).

The asking function's bail-out (no host, remote, too long a list...) now always fires, after posting the notice.

Same-length overwrite so Bun's compiled-ELF trailer offsets stay valid; takes effect only through
rebuild-claude.py. Anchor is verbatim from claude-code 2.1.337; minified names churn every release.

Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-plugininstallask.py (in your nix config)"
HINT = "grep -ao '.\\{0,400\\}installed while this session was open' <binary>   # the guard opens the function holding it"

ANCHOR = b'if(!g||Wd()||Mu()!==void 0||Ad()||y.length+w.length>200)return!1;'
NOTICE = b'if(F4("Plugins",`${y}: /reload-plugins to activate.`),1)return!1;'
REPLACEMENT = NOTICE[:-len(b")return!1;")] + b" " * (len(ANCHOR) - len(NOTICE)) + b")return!1;"
assert len(REPLACEMENT) == len(ANCHOR)

path = sys.argv[1]
with open(path, "rb") as f:
	data = f.read()
original_len = len(data)

count = data.count(ANCHOR)
if count != 1 or data.count(b'return F4("Plugins",`${q.join(", ")}: /reload-plugins to activate.`)') != 1:
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		"  claude-code plugin-install-ask patch FAILED\n"
		"================================================================================\n"
		f"  expected 1 occurrence of the anchor (and of the notice it borrows F4 from) in {path}, found {count}.\n"
		"\n"
		"  Upstream has likely changed the minified code or its variable names.\n"
		f"  1. Edit {THIS_FILE}\n"
		f"  2. Locate the new spelling:\n"
		f"       {HINT}\n"
		"  3. Update ANCHOR/NOTICE (same-length overwrite), or drop the patch if the ask is gone.\n"
		"================================================================================\n"
	)
	sys.exit(1)
data = data.replace(ANCHOR, REPLACEMENT)
print("patched plugin install ask", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(path, "wb") as f:
	f.write(data)
