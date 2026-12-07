#!/usr/bin/env python3
"""REPL wall-clock cap stops counting while a call waits on the user.

Upstream stops a REPL script 10m (async: 2h) after it starts. It holds that clock while a
dialog is up, but not in the async lane, and in bypassPermissions/auto mode only for tools that
require user interaction, so a permission prompt left unanswered there for 10m still dies with
"Stopped at the 10m limit while the ... call was waiting to run". A 1s tick holds upstream's own
pausable timer whenever `Ao` (upstream's "calls waiting to run" list) is non-empty.
The script's own work keeps the cap.

Same-length overwrite (padded with spaces) so Bun's compiled-ELF trailer offsets stay valid;
takes effect only through detach-claude-bytecode.py. Anchor verbatim from claude-code
2.1.337; minified names churn every release.

Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-promptwait.py (in your nix config)"
HINT = "grep -ao '[A-Za-z0-9_$]*=[A-Za-z0-9_$]*([A-Za-z0-9_$]*,()=>{let [A-Za-z0-9_$]*=[A-Za-z0-9_$]*(.\\{0,350\\}wall_clock_limit.\\{0,120\\}'"
ANCHOR = (b'Re=fo(yi,()=>{let le=Ao(G,Se,qe,Date.now(),zn),Fe="call";try{Fe=Vr([...G.values()].filter((it)=>it.phase==="ex'
		  b'ecuting").map((it)=>it.toolName),a)}catch(it){i(it)}let Tt=le.map((it)=>({toolName:it.toolName,ranBefore:Ve.ge'
		  b't(it.toolUseId)==="sandboxRetry",...Ve.get(it.toolUseId)==="pluginHook"&&{rerunByHook:!0}}));xe("wall_clock_li'
		  b'mit",sde(Error(Gr(Y,Tt,Fe,me)),Xzl(Y,Tt,Fe,me)))},I>$sr?Math.max(0,Y-I):Y)')
REPLACEMENT = (b'Re=((t,H,T)=>(T=setInterval(()=>{let w=Ao(G,Se,qe,Date.now(),zn).length;if(w&&!H)H=t.hold();else if(!w&&H)H(),'
		  b'H=0},1e3),T.unref(),{...t,clear:()=>{clearInterval(T),t.clear()}}))(fo(yi,()=>{let Fe="call";try{Fe=Vr([...G.v'
		  b'alues()].filter((it)=>it.phase==="executing").map((it)=>it.toolName),a)}catch(it){i(it)}xe("wall_clock_limit",'
		  b'sde(Error(Gr(Y,[],Fe,me)),Xzl(Y,[],Fe,me)))},I>$sr?Math.max(0,Y-I):Y))')


def die(msg: str) -> None:
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		"  claude-code prompt-wait patch FAILED\n"
		"================================================================================\n"
		f"  {msg}\n"
		"\n"
		"  Upstream has likely changed the minified code or its variable names.\n"
		f"  1. Edit {THIS_FILE}\n"
		f"  2. Locate the new spelling in bin/.claude-unwrapped:\n"
		f"       {HINT} <binary>\n"
		"  3. Update anchor/replacement (same-length overwrite), or drop the patch if upstream\n"
		"     stopped counting permission waits toward the REPL wall clock.\n"
		"================================================================================\n"
	)
	sys.exit(1)


path = sys.argv[1]
with open(path, "rb") as f:
	data = f.read()
original_len = len(data)

if len(REPLACEMENT) > len(ANCHOR):
	die(f"replacement is {len(REPLACEMENT) - len(ANCHOR)} bytes longer than the anchor.")
count = data.count(ANCHOR)
if count != 1:
	die(f"expected 1 occurrence of the anchor in {path}, found {count}.")
data = data.replace(ANCHOR, REPLACEMENT.ljust(len(ANCHOR)))
print("patched prompt-wait wall clock", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(path, "wb") as f:
	f.write(data)
