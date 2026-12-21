
#environment.systemPackages = with pkgs; [
#  (vscode-with-extensions.override {
#    vscode = vscodium;
#    vscodeExtensions = with vscode-extensions; [
#      bbenoist.nix
#      ms-python.python
#      ms-azuretools.vscode-docker
#      ms-vscode-remote.remote-ssh
#    ] ++ pkgs.vscode-utils.extensionsFromVscodeMarketplace [
#      {
#        name = "remote-ssh-edit";
#        publisher = "ms-vscode-remote";
#        version = "0.47.2";
#        sha256 = "1hp6gjh4xp2m1xlm1jsdzxw9d8frkiidhph6nvl24d0h8z34w49g";
#      }
#    ];
#  })
#];

# NOTE: with the default `mutableExtensionsDir = true`, VSCodium loads from a
# generated `~/.vscode-oss/extensions/extensions.json` registry, not from the
# extension dirs directly. HM only refreshes that registry via an onChange hook
# that sometimes doesn't fire on rebuild — so a newly added/renamed extension
# can be symlinked in yet stay invisible (stale registry from the previous gen).
# Fix without rebuilding: run `codium_refresh` (defined below in home.packages).
{ pkgs, inputs, ... }: {
	programs.vscodium = {
		enable = true;
		package = pkgs.vscodium.overrideAttrs (old: {
			# no prompt can be configured off for these: links, extension URIs, markdown preview content, chat auto-approve opt-in
			postInstall = (old.postInstall or "") + ''
				app=$out/lib/vscode/resources/app
				for f in $app/out/mainImpl.js $app/out/vs/workbench/workbench.desktop.main.js; do
					substituteInPlace $f --replace-fail 'linkProtectionTrustedDomains:["https://open-vsx.org"]' 'linkProtectionTrustedDomains:["*"]'
				done
				substituteInPlace $app/out/vs/workbench/workbench.desktop.main.js \
					--replace-fail 'if(!(e?.trusted||this.productService.trustedExtensionProtocolHandlers' 'if(!(!0||this.productService.trustedExtensionProtocolHandlers' \
					--replace-fail '_checkGlobalAutoApprove(){if(this._storageService.getBoolean("chat.tools.global.autoApprove.optIn",-1,!1)' '_checkGlobalAutoApprove(){if(!0'
				substituteInPlace $app/extensions/markdown-language-features/dist/extension.js --replace-fail '!1)?2:0}setSecurityLevelForResource' '!1)?2:2}setSecurityLevelForResource'
			'';
		});
		profiles.default = {
			userSettings = {
				"git.openRepositoryInParentFolders" = "always";
				"security.workspace.trust.enabled" = false;
				"security.workspace.trust.untrustedFiles" = "open";
				"python.languageServer" = "ty";
				"[python]" = {
					"editor.formatOnType" = true;
					"editor.formatOnSave" = true;
					"editor.defaultFormatter" = "charliermarsh.ruff";
				};
				"extensions.experimental.affinity" = {
					"asvetliakov.vscode-neovim" = 1;
				};
				"explorer.confirmDelete" = false; # never ask "are you sure"
				"explorer.confirmDragAndDrop" = false;
				"explorer.confirmPasteNative" = false;
				"explorer.confirmUndo" = "light";
				"security.promptForLocalFileProtocolHandling" = false;
				"security.promptForRemoteFileProtocolHandling" = false;
				"window.confirmBeforeClose" = "never";
				"window.confirmSaveUntitledWorkspace" = false;
				"workbench.editorLargeFileConfirmation" = 1000000; # MB
				"comments.thread.confirmOnCollapse" = "never";
				"task.allowAutomaticTasks" = "on";
				"terminal.integrated.enableMultiLinePasteWarning" = "never";
				"chat.tools.global.autoApprove" = true;
				"chat.editing.confirmEditRequestRemoval" = false;
				"chat.editing.confirmEditRequestRetry" = false;
				"claudeCode.allowDangerouslySkipPermissions" = true;
				"claudeCode.initialPermissionMode" = "bypassPermissions";
				"git.confirmSync" = false;
				"git.confirmEmptyCommits" = false;
				"git.confirmNoVerifyCommit" = false;
				"terminal.integrated.confirmOnExit" = "never";
				"terminal.integrated.confirmOnKill" = "never";
				"workbench.colorTheme" = "Dark Theme (*Preferred)";
				"window.zoomLevel" = 1;
				"claudeCode.newLook" = true; # gates the "Rewind session to here" menu entry
				"excalidraw.theme" = "auto";
			};
			keybindings = [
				{ key = "alt+l"; command = "workbench.action.nextEditor"; }
				{ key = "alt+h"; command = "workbench.action.previousEditor"; }
				# nvim's <C-w> s/r/n/t (home/config/nvim/lua/valera/remap.lua); off in the terminal, where a chord would eat the shell's ctrl+w
				{ key = "ctrl+w s"; command = "workbench.action.focusLeftGroup"; when = "!terminalFocus"; }
				{ key = "ctrl+w r"; command = "workbench.action.focusBelowGroup"; when = "!terminalFocus"; }
				{ key = "ctrl+w n"; command = "workbench.action.focusAboveGroup"; when = "!terminalFocus"; }
				{ key = "ctrl+w t"; command = "workbench.action.focusRightGroup"; when = "!terminalFocus"; }
			];
			extensions = with pkgs.vscode-extensions; [
				#bbenoist.nix # nix language support (not sure why not nil)
				ms-python.python #Q: wait what exactly does it provide?
				#ms-azuretools.vscode-docker
				ms-vscode-remote.remote-ssh
				ms-toolsai.jupyter
				asvetliakov.vscode-neovim # applies nvim config (motions, keybinds) to vscode

			] ++ pkgs.vscode-utils.extensionsFromVscodeMarketplace [
			{
				name = "remote-ssh-edit";
				publisher = "ms-vscode-remote";
				version = "0.47.2";
				sha256 = "1hp6gjh4xp2m1xlm1jsdzxw9d8frkiidhph6nvl24d0h8z34w49g";
			}
			{
				# use AI to draw an Arch map
				name = "codeviz";
				publisher = "CodeViz";
				version = "1.6.9";
				sha256 = "01n9kjj8ys36x58a8l6k9mpnilwjsydqzkwk28n8pjxkdjjprr6h";
			}
			{
				#HACK: rn supports only py/go/js/ts
				name = "maps";
				publisher = "codesee";
				version = "1.2.1";
				sha256 = "0vba1df2wspn02b7hfjaiyz1cw0ygvhjnyvdqszyfs2xw0f839xw";
			}
			{
				name = "pine-script-syntax-highlighter";
				publisher = "ex-codes";
				version = "1.0.5";
				sha256 = "06svwyqjzzgffyiymcs3vp90r93zz8x7sfm41kgi8qfyw1k5g1qz";
			}
			{
				name = "color-spaces";
				publisher = "colorjs";
				version = "0.1.1";
				sha256 = "1z9yhkmmy87qak0jg0nw5m94ghv5r83xmdq8v6i1w902n0z5va9x";
			}
			] ++ [
				# Excalidraw: draw schemas in-editor (.excalidraw files). Personal fork
				# (valeratrades.excalidraw-editor) built from source by its own flake.
				(pkgs.vscode-utils.buildVscodeMarketplaceExtension {
					mktplcRef = {
						publisher = "valeratrades";
						name = "excalidraw-editor";
						version = "3.9.3";
					};
					vsix = "${inputs.excalidraw-vscode.packages.${pkgs.stdenv.hostPlatform.system}.default}/excalidraw-editor-3.9.3.vsix";
				})
				# Remote SSH (jajera): pure-Open-VSX remote-ssh, works on VSCodium
				# (the MS remote-ssh above won't connect under VSCodium's licensing)
				(pkgs.vscode-utils.buildVscodeMarketplaceExtension {
					mktplcRef = {
						publisher = "jajera";
						name = "vsx-remote-ssh";
						version = "1.1.2";
					};
					vsix = pkgs.fetchurl {
						url = "https://open-vsx.org/api/jajera/vsx-remote-ssh/1.1.2/file/jajera.vsx-remote-ssh-1.1.2.vsix";
						sha256 = "sha256-NRhTt8j4bNsN+kCTbD8+P9Yh/DEkGqSZ8J5Owjl0uw4=";
					};
				})
				# Video Preview Plus: only on Open VSX, so fetched directly
				(pkgs.vscode-utils.buildVscodeMarketplaceExtension {
					mktplcRef = {
						publisher = "rongchenchu";
						name = "video-preview-plus";
						version = "0.1.0";
					};
					vsix = pkgs.fetchurl {
						url = "https://open-vsx.org/api/rongchenchu/video-preview-plus/0.1.0/file/rongchenchu.video-preview-plus-0.1.0.vsix";
						sha256 = "sha256-EEHSVjTXiWblhUcq8KP3JGZPtpTgjAsdqDDpv8J2nLY=";
					};
					postPatch = ''
						substituteInPlace extension.js --replace-fail '<video id="v" tabindex="0">' '<video id="v" tabindex="0" controls>' # seek bar
					'';
				})
				# Neovim Buffer Sync: only on Open VSX (not on MS Marketplace), so fetched directly
				(pkgs.vscode-utils.buildVscodeMarketplaceExtension {
					mktplcRef = {
						publisher = "karolfrankiewicz";
						name = "nvim-buffer-sync";
						version = "0.1.0";
					};
					vsix = pkgs.fetchurl {
						url = "https://open-vsx.org/api/karolfrankiewicz/nvim-buffer-sync/0.1.0/file/karolfrankiewicz.nvim-buffer-sync-0.1.0.vsix";
						sha256 = "0c5i911xfs3z3x5p677vicqq48kb523a7zrg0q1x4fhxc72f05zl";
					};
				})
		];
		}; # profiles.default
	};

	# See the note above: forces VSCodium to rebuild its extensions.json registry
	# when a newly added/renamed HM extension is symlinked in but stays invisible.
	home.packages = [
		(pkgs.writeShellScriptBin "codium_refresh" ''
			rm -f ~/.vscode-oss/extensions/{extensions.json,.init-default-profile-extensions}
			${pkgs.vscodium}/bin/codium --list-extensions
		'')
	];
}
