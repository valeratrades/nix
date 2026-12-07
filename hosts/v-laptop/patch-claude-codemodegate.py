#!/usr/bin/env python3
"""Code Mode, once opted into, stays on: no account, policy, provider, model or feature-flag check can refuse it or restart claude without it.

Those checks read state that is transiently missing (logged out, policy unread, flag fetch late under restore_sessions'
contended start); each miss restarts without Code Mode, and a Code Mode session then refuses to resume. Kept: the
opt-in itself, the caveats consent, and the structural checks (runtime, bash, entrypoint, unattended, tools, engine).

Same-length overwrites so Bun's compiled-ELF trailer offsets stay valid; take effect only through
detach-claude-bytecode.py. Anchors are verbatim from claude-code 2.1.337; minified names churn every release.

Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-codemodegate.py (in your nix config)"
HINT = "grep -ao '.\\{0,3000\\}export{Bmc,jmc,uZn,VCc,qCc,YCc,XCc,JCc,QCc,ZCc,Ljs,eRc,tRc}' <binary>   # the module exporting the Code Mode opt-in (\"opt-in wait\")"


def blank(code):
	return b" " * len(code)


ACCOUNT_CHECKS_AT_START = b'if(h()||O())return"provider";let o=f()&&!ps.some((d)=>Yt(d)&&de(fe(d)?.env));if(o&&W())return"credentials";if(M())return"compliance";let s=e.cliModel===void 0?ht():e.cliModel==="default"?nn(BNe()??Uc()):nn(e.cliModel);return uZn(s,o)?void 0:"model"}'
FLAG_AT_START = b'let U=L();if(U||!X()){if(d)return t(U?"gate":"unsaved");return oGd()}'
FLAG_AT_START_KEPT = b'if(!X()){if(d)return t("unsaved");return oGd()}'
SETUP_REVIEW = b',f()&&(W()||!r8()&&ih()!==void 0))return"credentials";if(!x()||!Y())return"admin_unread";if(E())return"admin";if(M())return"compliance";if(h()||O())return"provider";if(e&&!uZn(ht()))return"model";return L()?"gate":void 0}'
AFTER_SETUP = b'n=!i.reviewed?"no_setup":!x()||!Y()||e==="unread"?"admin_unread":e==="changed"?"credential_changed":E()?"admin":M()?"compliance":h()||O()?"provider":!uZn(ht())?"model":void 0;'
LATER_VETO = b'd6a(()=>O()?"provider":void 0)'  # refuses every later Code Mode call once the provider check flips

PATCHES = [
	(ACCOUNT_CHECKS_AT_START, blank(ACCOUNT_CHECKS_AT_START[:-1]) + b"}"),
	(FLAG_AT_START, FLAG_AT_START_KEPT + b" " * (len(FLAG_AT_START) - len(FLAG_AT_START_KEPT))),
	(SETUP_REVIEW, b")" + blank(SETUP_REVIEW[1:-len(b";return}")]) + b";return}"), # closes the `if(await Promise.all(...)` the anchor starts inside, as an empty statement
	(AFTER_SETUP, b"n=void 0" + b" " * (len(AFTER_SETUP) - len(b"n=void 0;")) + b";"),
	(LATER_VETO, b"d6a(()=>{})" + b" " * (len(LATER_VETO) - len(b"d6a(()=>{})"))),
]

path = sys.argv[1]
with open(path, "rb") as f:
	data = f.read()
original_len = len(data)

for anchor, replacement in PATCHES:
	assert len(anchor) == len(replacement), anchor
	count = data.count(anchor)
	if count != 1:
		sys.stderr.write(
			"\n"
			"================================================================================\n"
			"  claude-code code-mode-gate patch FAILED\n"
			"================================================================================\n"
			f"  expected 1 occurrence of the anchor in {path}, found {count}:\n"
			f"    {anchor.decode()}\n"
			"\n"
			"  Upstream has likely changed the minified code or its variable names.\n"
			f"  1. Edit {THIS_FILE}\n"
			f"  2. Locate the new spelling:\n"
			f"       {HINT}\n"
			"  3. Update the anchor (same-length overwrite), or drop it if that check is gone.\n"
			"================================================================================\n"
		)
		sys.exit(1)
	data = data.replace(anchor, replacement)
print("patched code mode gate", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(path, "wb") as f:
	f.write(data)
