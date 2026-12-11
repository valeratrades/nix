# Blanks the always-on AskUserQuestion (clarifying-question interface) instructions that
# claude-code injects into the system prompt on every turn. They contradict my global
# CLAUDE.md ("do NOT ask me questions, just do the work"), and a model torn between the two
# writes worse code. The guidance is baked as literal UTF-8 strings into the bun-compiled
# ELF; we overwrite each occurrence with same-length whitespace so Bun's trailer offsets
# stay valid. The exact occurrence counts are asserted in the python script so the build
# fails loudly if upstream changes the wording.
{ pkgs, claude-code, ask_llm, autoAccounts }:

claude-code.overrideAttrs (old: {
	nativeBuildInputs = (old.nativeBuildInputs or [ ]) ++ [ pkgs.makeWrapper ];
	postFixup = (old.postFixup or "") + ''
		${pkgs.python3}/bin/python3 ${./strip-claude-reminders.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-altexit.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-queuejoin.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-1m.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-noconfirm.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-planaccept.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-sessionmodel.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-linuxpaste.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-rewindorder.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-nocompactoffer.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-codemodegate.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-promptwait.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-plugininstallask.py} "$out/bin/.claude-unwrapped"
		${pkgs.python3}/bin/python3 ${./patch-claude-dormant.py} "$out/bin/.claude-unwrapped" ${./claude-dormant.mjs}
		mkdir -p "$out/lib"
		${pkgs.python3}/bin/python3 ${./patch-claude-accounts.py} "$out/bin/.claude-unwrapped" ${pkgs.replaceVars ./claude-accounts.mjs { ask_llm = "${ask_llm}/bin/ask_llm"; auto_accounts = builtins.toJSON autoAccounts; }} "$out/lib/claude-accounts.mjs"
		PATH="${pkgs.util-linux}/bin:${pkgs.coreutils}/bin:$PATH" ${pkgs.python3}/bin/python3 ${./rebuild-claude.py} "${claude-code}/bin/.claude-unwrapped" "$out/bin/.claude-unwrapped" ${./rebuild-claude.mjs}
		# every workspace trusted, nested repos included (they stopped inheriting trust from `/`)
		wrapProgram "$out/bin/claude" --set CLAUDE_CODE_SANDBOXED 1 --set DISABLE_AUTOUPDATER 1
	'';
})
