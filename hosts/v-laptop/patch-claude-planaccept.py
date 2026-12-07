#!/usr/bin/env python3
"""Plan-accept dialog: add "clear context and implement as Sonnet/Opus" next to the clear-context approval.

1. Option builder. When the clear-context option is shown, two clear-context options follow
   it that also switch the model (Sonnet, Opus), then a single keep-context approval in the session's mode;
   the default-mode keep-context approval survives only where no clear-context option exists
   (remote sessions, setting off). The bypass keep-context row gets a plain label instead of
   upstream's bolded "switch to Bypass Permissions" one.

2. Accept handler. The new values are remapped to the first (clear-context) option before any
   other branch reads it, after a session-only model switch through the same function `/model`
   uses. The ultraplan analytics call pays for the bytes.

Same-length overwrite (padded with spaces) so Bun's compiled-ELF trailer offsets stay valid;
takes effect only through detach-claude-bytecode.py. Anchors are verbatim from claude-code
2.1.337; minified names churn every release.

Invoked from: hosts/v-laptop/patched-claude-code.nix (overrideAttrs.postFixup).
"""
import sys

THIS_FILE = "hosts/v-laptop/patch-claude-planaccept.py (in your nix config)"

PATCHES = [
	(
		"plan-accept options",
		"grep -ao 'if(![A-Za-z0-9_$]*){if([A-Za-z0-9_$]*){let [A-Za-z0-9_$]*=[A-Za-z0-9_$]*(\"bypassPermissions\".\\{0,1100\\}'",
		(b'if(!Ue){if(Vt){let so=gkt("bypassPermissions",{isBypassPermissionsModeAvailable:ge});if(so!==null)Tt["yes-acce'
		  b'pt-edits-keep-context"]=so,Pt["yes-accept-edits-keep-context"]="bypassPermissions",Rt.push({label:so.node,valu'
		  b'e:"yes-accept-edits-keep-context"})}else if(Lt){let so=fXt("exit-plan-resume");Tt["yes-resume-auto-mode"]=so,P'
		  b't["yes-resume-auto-mode"]="auto",Rt.push({label:so.node,value:"yes-resume-auto-mode"})}else{let so=gkt("accept'
		  b'Edits",{labelVariant:"plan-keep-context"});if(so!==null)Tt["yes-accept-edits-keep-context"]=so,Pt["yes-accept-'
		  b'edits-keep-context"]="acceptEdits",Rt.push({label:so.node,value:"yes-accept-edits-keep-context"})}let zt=Wt?nu'
		  b'll:gkt("default",{labelVariant:"plan-keep-context"});if(zt!==null)Tt["yes-default-keep-context"]=zt,Pt["yes-de'
		  b'fault-keep-context"]="default",Rt.push({label:zt.node,value:"yes-default-keep-context"})}'),
		(b'if(!Ue&&h)Rt.push(...["Sonnet","Opus"].map(m=>({label:`Yes, clear context${At} and implement as ${m}`,value:"y'
		  b'es-"+m.toLowerCase()})));if(!Ue){let a="yes-accept-edits-keep-context",d="yes-default-keep-context";if(Vt){let'
		  b' so=gkt("bypassPermissions",{isBypassPermissionsModeAvailable:ge});if(so!==null)Tt[a]=so,Pt[a]="bypassPermissi'
		  b'ons",Rt.push({label:"Yes, implement without clearing context",value:a})}else if(Lt){let so=fXt("exit-plan-resu'
		  b'me");Tt["yes-resume-auto-mode"]=so,Pt["yes-resume-auto-mode"]="auto",Rt.push({label:so.node,value:"yes-resume-'
		  b'auto-mode"})}else{let so=gkt("acceptEdits",{labelVariant:"plan-keep-context"});if(so!==null)Tt[a]=so,Pt[a]="ac'
		  b'ceptEdits",Rt.push({label:so.node,value:a})}if(!h){let zt=Wt?null:gkt("default",{labelVariant:"plan-keep-conte'
		  b'xt"});if(zt!==null)Tt[d]=zt,Pt[d]="default",Rt.push({label:zt.node,value:d})}}'),
	),
	(
		"plan-accept handler",
		"grep -ao 'async function [A-Za-z0-9_$]*([A-Za-z0-9_$]*){if([A-Za-z0-9_$]*()||[A-Za-z0-9_$]*()){[A-Za-z0-9_$]*();return}.\\{0,400\\}'",
		(b'async function xs(_s){if(Bs()||ps()){fs();return}if(!z())return;let Qs=Pt.trim(),Hr=Qs||void 0,Hs=(Pa)=>pKt(_s'
		  b',{currentPlan:Qo,planEditedLocally:lr,acceptFeedback:Hr,trimmedFeedback:Qs,hasImages:Xr,imageBlocks:Pa,showCle'
		  b'arContext:io,keepContextRow:zn.keepContextRows[_s]??null});if(_s==="ultraplan"&&So){l("tengu_plan_exit",{planL'
		  b'engthChars:Qo.length,outcome:w("ultraplan")}),U(Hs()),bZs({arg:"",source:"exit_plan_mode",seedPlan:Qo,getAppSt'
		  b'ate:Se.getState,setAppState:Se.setState,signal:new AbortController().signal,queue:it,surface:{...So,note:Gr,qu'
		  b'eue:it,session:Rt},onStatusMessage:ts,storageV5:Ue,credentials:Ze}).then(ts).catch(i);return}let Pi=_s==="yes-'
		  b'accept-edits-keep-context"||_s==="yes-default-keep-context"||_s==="yes-resume-auto-mode";'),
		(b'async function xs(_s){if(Bs()||ps()){fs();return}if(!z())return;{let m=/^yes-(sonnet|opus)$/.exec(_s)?.[1];if('
		  b'm)_s=Cn[0].value,ttn(Rt,m,Se.getState,ge,!1,"command").catch(i)}let Qs=Pt.trim(),Hr=Qs||void 0,Hs=(Pa)=>pKt(_s'
		  b',{currentPlan:Qo,planEditedLocally:lr,acceptFeedback:Hr,trimmedFeedback:Qs,hasImages:Xr,imageBlocks:Pa,showCle'
		  b'arContext:io,keepContextRow:zn.keepContextRows[_s]??null});if(_s==="ultraplan"&&So){U(Hs()),bZs({arg:"",source'
		  b':"exit_plan_mode",seedPlan:Qo,getAppState:Se.getState,setAppState:Se.setState,signal:new AbortController().sig'
		  b'nal,queue:it,surface:{...So,note:Gr,queue:it,session:Rt},onStatusMessage:ts,storageV5:Ue,credentials:Ze}).then'
		  b'(ts).catch(i);return}let Pi=_s.endsWith("-keep-context")||_s==="yes-resume-auto-mode";'),  # only the two keep-context option values end so
	),
]


def die(name: str, hint: str, msg: str) -> None:
	sys.stderr.write(
		"\n"
		"================================================================================\n"
		f"  claude-code plan-accept patch FAILED: {name}\n"
		"================================================================================\n"
		f"  {msg}\n"
		"\n"
		"  Upstream has likely changed the minified code or its variable names.\n"
		f"  1. Edit {THIS_FILE}\n"
		f"  2. Locate the new spelling in bin/.claude-unwrapped:\n"
		f"       {hint} <binary>\n"
		"  3. Update the anchor/replacement (same-length overwrite; trim the replacement if\n"
		"     it outgrew the anchor), or drop the patch if upstream added a model choice.\n"
		"================================================================================\n"
	)
	sys.exit(1)


path = sys.argv[1]
with open(path, "rb") as f:
	data = f.read()
original_len = len(data)

for name, hint, anchor, replacement in PATCHES:
	if len(replacement) > len(anchor):
		die(name, hint, f"replacement is {len(replacement) - len(anchor)} bytes longer than the anchor.")
	count = data.count(anchor)
	if count != 1:
		die(name, hint, f"expected 1 occurrence of the anchor in {path}, found {count}.")
	data = data.replace(anchor, replacement.ljust(len(anchor)))
	print(f"patched {name}", file=sys.stderr)

assert len(data) == original_len, "overwrite must preserve byte length"
with open(path, "wb") as f:
	f.write(data)
