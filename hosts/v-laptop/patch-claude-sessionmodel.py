#!/usr/bin/env python3
"""`/model`, `/effort` and `/autocompact` switch the current session only, never the saved default in settings.json.

1. Picker Enter. It called onSetDefault before applying the pick; now it applies only,
   same as the picker's built-in `s` (use this session only). Covers both pickers that
   render the shared model-picker component (`/model` and the footer one).

2. Inline `/model <name>`. Persisting was gated on the session being interactive; the gate
   is pinned to false.

3. `/autocompact`. Its userSettings writes are dropped; the per-session window layer upstream keeps
   for hosted sessions (`auto_compact_windows`) now records without a metadata sink, so the
   apply_flag_settings re-read that follows picks the window up for this session only.

Same-length overwrite (padded with spaces) so Bun's compiled-ELF trailer offsets stay valid;
takes effect only through detach-claude-bytecode.py. Anchors are verbatim from claude-code
2.1.337; minified names churn every release.

Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-sessionmodel.py (in your nix config)"

PATCHES = [
	(
		"model picker enter",
		"grep -ao 'if([A-Za-z0-9_$]*)[A-Za-z0-9_$]*([A-Za-z0-9_$]*===[A-Za-z0-9_$]*?null:[A-Za-z0-9_$]*);[A-Za-z0-9_$]*([A-Za-z0-9_$]*)}'",
		b'if(de)de(mi===ax?null:mi);Ki(mi)}',
		b'Ki(mi)}',
	),
	(
		"inline /model <name>",
		"grep -ao '=([A-Za-z0-9_$]*,[A-Za-z0-9_$]*)=>{let [A-Za-z0-9_$]*=![A-Za-z0-9_$]*();[A-Za-z0-9_$]*(null);.\\{0,80\\}\"command\"'",
		b'le=(oe,ve)=>{let Fe=!gt();se(null);',
		b'le=(oe,ve)=>{let Fe=!1;se(null);',
	),
	(
		"effort writer",
		"grep -ao 'let [A-Za-z0-9_$]*=[A-Za-z0-9_$]*!==void 0?[A-Za-z0-9_$]*([A-Za-z0-9_$]*):void 0;if([A-Za-z0-9_$]*&&([A-Za-z0-9_$]*===void 0||'",
		b'let d=e!==void 0?qgt(e):void 0;if(s&&(e===void 0||d!==void 0)&&!sr())',
		b'let d=e!==void 0?qgt(e):void 0;if(0&&(e===void 0||d!==void 0)&&!sr())',
	),
	(
		"/effort persist flag",
		"grep -ao 'async function [A-Za-z0-9_$]*([A-Za-z0-9_$,]*=!0,[A-Za-z0-9_$]*){let [A-Za-z0-9_$]*=!1,[A-Za-z0-9_$]*=null,[A-Za-z0-9_$]*=await [A-Za-z0-9_$]*([A-Za-z0-9_$,]*('",
		b'c=await M(e,t,f,(u)=>',
		b'c=await M(e,t,0,(u)=>',
	),
	(
		"/autocompact <size> writer",
		"grep -ao '.\\{0,80\\}await [A-Za-z0-9_$]*(\"userSettings\",[A-Za-z0-9_$]*([A-Za-z0-9_$.]*,{autoCompactWindow:'",
		b'{error:_}=await Rr("userSettings",H9a(o.loopModel,{autoCompactWindow:d},{autoCompactWindow:c}),void 0,o.storageV5);',
		b'{error:_}={};',
	),
	(
		"/autocompact auto all|auto model|keep all writer",
		"grep -ao '.\\{0,80\\}await [A-Za-z0-9_$]*(\"userSettings\",{modelSettings:Object.fromEntries('",
		b'let{error:_}=await Rr("userSettings",{modelSettings:Object.fromEntries(d.map(([s,m])=>[s,{autoCompactWindow:m}]))},void 0,o.storageV5);',
		b'let{error:_}={};',
	),
	(
		"session window layer without a sink",
		"grep -ao 'function [A-Za-z0-9_$]*([A-Za-z0-9_$,]*){let [A-Za-z0-9_$]*=[A-Za-z0-9_$]*.peek([A-Za-z0-9_$]*());if([A-Za-z0-9_$]*?.sink===void 0'",
		b'function awa(e,o){let s=OSe.peek(N());if(s?.sink===void 0||Object.hasOwn(Object.prototype,e))return;try{s.windows={...s.windows,[e]:o},s.sink.notifyInternalMetadataChanged(',
		b'function awa(e,o){let s=OSe.of(N());if(Object.hasOwn(Object.prototype,e))return;try{s.windows={...s.windows,[e]:o},s.sink?.notifyInternalMetadataChanged(',
	),
]


def die(name: str, hint: str, msg: str) -> None:
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		f"  claude-code session-model patch FAILED: {name}\n"
		"================================================================================\n"
		f"  {msg}\n"
		"\n"
		"  Upstream has likely changed the minified code or its variable names.\n"
		f"  1. Edit {THIS_FILE}\n"
		f"  2. Locate the new spelling in bin/.claude-unwrapped:\n"
		f"       {hint} <binary>\n"
		"  3. Update the anchor/replacement (same-length overwrite), or drop the entry if\n"
		"     upstream made /model, /effort or /autocompact session-scoped by default.\n"
		"================================================================================\n"
	)
	sys.exit(1)


path = sys.argv[1]
with open(path, "rb") as f:
	data = f.read()
original_len = len(data)

for name, hint, anchor, replacement in PATCHES:
	assert len(replacement) <= len(anchor), name
	count = data.count(anchor)
	if count != 1:
		die(name, hint, f"expected 1 occurrence of the anchor in {path}, found {count}.")
	data = data.replace(anchor, replacement.ljust(len(anchor)))
	print(f"patched {name}", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(path, "wb") as f:
	f.write(data)
