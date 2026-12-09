{ lib, pkgs, user, myvars, ... }:
let
	# Skills-only repos: GitHub repos holding bare `<skill>/SKILL.md` dirs with no plugin wrapper.
	# The sync script clones the repo and synthesizes a plugin around it, looking each skill up by
	# directory name so a repo is free to shuffle its category dirs. Key is used as both the plugin
	# name and the marketplace name in enabledPlugins, which also gates the clone.
	skillsRepos = {
		"mattpocock-skills" = {
			repo = "mattpocock/skills";
			skills = [
				"improve-codebase-architecture"
				"triage"
				"domain-modeling"
				"codebase-design"
			];
		};
	};

	plugins = {
		marketplaces = {
			claude-code-plugins = {
				repo = "anthropics/claude-code";
				pluginsSubdir = "plugins";
			};
			claude-plugins-official = {
				repo = "anthropics/claude-plugins-official";
				pluginsSubdir = "plugins";
			};
			codex-plugin-cc = {
				repo = "openai/codex-plugin-cc";
				pluginsSubdir = "plugins";
			};
			# Impeccable ships its plugin body at the repo-root `plugin/` dir (not under a
			# `plugins/<name>` subdir), so override the source path away from the default
			# `<pluginsSubdir>/<plugin-name>` convention.
			impeccable = {
				# Fork: centralizes per-project state under $XDG_CACHE_HOME/impeccable instead of
				# littering a `.impeccable/` dir into every project (branch merged to fork main).
				repo = "valeratrades/impeccable";
				pluginSrc = "plugin";
				# Its PostToolUse hook runs on every Edit/Write and litters `.impeccable/`
				# sidecars into the cwd. Drop the hook so impeccable is manual-only via
				# the `/impeccable` commands; skills/agents stay intact.
				dropHooks = true;
			};
			# Ponytail ships its plugin body at the repo root (marketplace.json `source: "./"`),
			# so point pluginSrc at "." instead of the default `<pluginsSubdir>/<plugin-name>`.
			ponytail = {
				# Fork: band's session.start awaited a `git grep` over tracked binaries (4s in a repo of mp4s), stalling every session start.
				repo = "valeratrades/ponytail";
				pluginSrc = ".";
			};
			# Fork of `plugins/plugin-dev` from the claude-code-plugins marketplace, vendored into
			# its own repo (upstream is the whole 51M CLI repo, so a GitHub fork isn't worth it).
			# Only plugin-dev diverges; the other claude-code-plugins entries stay on upstream.
			# Cost: the 6 skills we don't touch are frozen at the vendored commit — see FORK.md
			# in the fork for the upstream-diff command.
			plugin-dev-fork = {
				repo = "valeratrades/plugin-dev";
				pluginSrc = ".";
			};
		};
		enabled = {
			"code-review@claude-code-plugins" = true;
			"feature-dev@claude-code-plugins" = true;
			"figma@claude-plugins-official" = true;
			# Marketplace plugin is named `frontend-design`, not `frontend-dev` (no such id exists).
			"frontend-design@claude-code-plugins" = true;
			"plugin-dev@plugin-dev-fork" = true;
			"codex@codex-plugin-cc" = true;
			"mattpocock-skills@mattpocock-skills" = false;
			"impeccable@impeccable" = true;
			"ponytail@ponytail" = true;
			"cloudflare@claude-plugins-official" = true;
			"aws-core@claude-plugins-official" = false; # its uvx stdio MCP took 3s to connect
			"code-simplifier@claude-plugins-official" = true;
			"typescript-lsp@claude-plugins-official" = true;
			"hookify@claude-plugins-official" = true;
			"firecrawl@claude-plugins-official" = true;
		};
		# parts of an enabled plugin left out of its cache copy
		drop = {
			"ponytail@ponytail".mods = user.claude_code_mode; # its band mod wraps every tool call, which Code Mode refuses to start next to; its rules come from the command hooks
			"hookify@claude-plugins-official".hooks = user.claude_code_mode; # a python3 spawn per tool call stalls Code Mode's parallel calls until refused
		};
		# Overrides for `source: {source:"url", url, sha}` marketplace entries, whose plugin body
		# lives in a *separate* repo rather than under `<marketplace>/<pluginsSubdir>/<plugin>`.
		# The sync resolves those from marketplace.json on its own — an entry here is only needed
		# to pin a rev away from the one upstream ships. Keyed by the full enabled id so the
		# namespace stays the real marketplace (correct in /plugin UI).
		srcRepos = {
			"figma@claude-plugins-official" = {
				repo = "figma/mcp-server-guide";
				rev = "2efd0e37d10c35c4a7cf6d2b7381c9dc1a569bd4";
			};
		};
	};

	# Claude Code reads LSP server definitions *only* from enabled plugins — there is no
	# settings.json key for them — so overriding the stock rust-analyzer-lsp (which spawns a
	# private rust-analyzer per session) requires shipping our own plugin. The whole plugin is
	# this one server entry pointed at the ra-shared shim.
	localPlugins = {
		# Supersedes rust-analyzer-lsp@claude-plugins-official, which spawns a private
		# rust-analyzer per session. Only one server may claim `.rs`, so that one stays off.
		ra-shared = {
			description = "rust-analyzer via the shared lspmux instance";
			lspServers."rust-analyzer" = {
				command = "/home/${user.username}/nix/home/scripts/ra-shared";
				extensionToLanguage.".rs" = "rust";
			};
		};
	};

	# user-scope servers live in ~/.claude.json, which CC owns and rewrites, so they're merged in on activation
	mcpServers = let
		cloudflare = url: {
			type = "http";
			inherit url;
			headers.Authorization = "Bearer \${CLOUDFLARE_MASTER_TOKEN}";
		};
	in {
		higgsfield = { type = "http"; url = "https://mcp.higgsfield.ai/mcp"; };
		service-arb = { type = "http"; url = "https://sa.evinvest.ltd/mcp"; };
		cloudflare-api = cloudflare "https://mcp.cloudflare.com/mcp";
		cloudflare-bindings = cloudflare "https://bindings.mcp.cloudflare.com/mcp";
		cloudflare-builds = cloudflare "https://builds.mcp.cloudflare.com/mcp";
		cloudflare-observability = cloudflare "https://observability.mcp.cloudflare.com/mcp";
		chrome-devtools = {
			type = "stdio";
			command = "npx";
			args = [ "-y" "--prefer-offline" "chrome-devtools-mcp@1.14.0" "--headless" "--isolated" "--executablePath=${pkgs.google-chrome}/bin/google-chrome-stable" "--no-usage-statistics" ]; # not the daily Chrome: driving it, `new_page` pops windows on my screen. Not `@latest`: resolving it took 20 s of cpu per session start, of the 30 s connect timeout
			env = { };
		};
		# never connects, so each session carries a 30s connect timeout; also dropped from ~/.claude.json by hand (this merge only adds)
		#fathom = {
		#	type = "stdio";
		#	command = "npx";
		#	args = [ "mcp-remote@latest" "https://api.fathom.ai/mcp" ];
		#	env = { };
		#};
	};

	parsePluginId = id: let
		parts = lib.splitString "@" id;
	in {
		plugin = builtins.elemAt parts 0;
		marketplace = builtins.elemAt parts 1;
	};

	# `false` entries are kept in `enabled` (that's how Claude Code records an off plugin) so they
	# must not reach the sync — a disabled plugin is neither cloned nor installed.
	enabledParsed = builtins.filter
		(p: builtins.hasAttr p.marketplace plugins.marketplaces)
		(map parsePluginId (builtins.attrNames (lib.filterAttrs (_: v: v) plugins.enabled)));

	pluginsDir = "$HOME/.claude/plugins";

	syncScript = pkgs.writeShellScript "claude-plugin-sync" ''
		set -euo pipefail
		PLUGINS_DIR="${pluginsDir}"
		INSTALLED="{\"version\":2,\"plugins\":{}}"
		mkdir -p "$PLUGINS_DIR/cache" "$PLUGINS_DIR/marketplaces"

		# Clone/update marketplace repos
		${lib.concatStringsSep "\n" (lib.mapAttrsToList (name: cfg: ''
			MARKET_DIR="$PLUGINS_DIR/marketplaces/${name}"
			if [ ! -d "$MARKET_DIR/.git" ]; then
				echo "Cloning marketplace ${name}..."
				${pkgs.git}/bin/git clone --depth 1 "https://github.com/${cfg.repo}.git" "$MARKET_DIR" 2>&1 || true
			else
				echo "Updating marketplace ${name}..."
				${pkgs.git}/bin/git -C "$MARKET_DIR" remote set-url origin "https://github.com/${cfg.repo}.git" # else repointing `repo` at a fork keeps pulling the old one
				${pkgs.git}/bin/git -C "$MARKET_DIR" fetch --depth 1 origin 2>&1 || true
				${pkgs.git}/bin/git -C "$MARKET_DIR" reset --hard origin/HEAD 2>&1 || true
			fi
		'') plugins.marketplaces)}

		# Cache each enabled plugin, build installed_plugins.json incrementally
		${lib.concatStringsSep "\n" (map (p: let
			id = "${p.plugin}@${p.marketplace}";
			mcfg = plugins.marketplaces.${p.marketplace};
			drop = plugins.drop.${id} or { };
			# A marketplace may pin an explicit `pluginSrc` (relative to the repo root) when its
			# plugin body doesn't live at the conventional `<pluginsSubdir>/<plugin-name>` path.
			pluginRelPath = if mcfg ? pluginSrc then mcfg.pluginSrc else "${mcfg.pluginsSubdir}/${p.plugin}";
			srcRepo = plugins.srcRepos.${id} or null;
			# Resolve PLUGIN_SRC: either a `url`-sourced sibling repo clone (pinned sha), or the
			# conventional path inside the marketplace repo.
			resolveSrc = if srcRepo != null then ''
				PLUGIN_SRC="$PLUGINS_DIR/marketplaces/${p.marketplace}__${p.plugin}"
				if [ ! -d "$PLUGIN_SRC/.git" ]; then
					echo "Cloning plugin source ${id} (${srcRepo.repo})..."
					${pkgs.git}/bin/git clone --depth 1 "https://github.com/${srcRepo.repo}.git" "$PLUGIN_SRC" 2>&1 || true
				fi
				${pkgs.git}/bin/git -C "$PLUGIN_SRC" fetch --depth 1 origin "${srcRepo.rev}" 2>&1 || true
				${pkgs.git}/bin/git -C "$PLUGIN_SRC" checkout --detach "${srcRepo.rev}" 2>&1 || true
			'' else ''
				PLUGIN_SRC="$PLUGINS_DIR/marketplaces/${p.marketplace}/${pluginRelPath}"
				MANIFEST="$PLUGINS_DIR/marketplaces/${p.marketplace}/.claude-plugin/marketplace.json"
				if [ ! -d "$PLUGIN_SRC" ] && [ -f "$MANIFEST" ]; then
					# `git-subdir` differs from `url` only in taking the body from a subdir of the clone
					# rather than its root (the aws-* plugins live that way in one AWS monorepo).
					ENTRY=$(${pkgs.jq}/bin/jq -c --arg n "${p.plugin}" '[.plugins[] | select(.name == $n and (.source.source == "url" or .source.source == "git-subdir")) | .source][0] // {}' "$MANIFEST")
					SRC_URL=$(echo "$ENTRY" | ${pkgs.jq}/bin/jq -r '.url // ""')
					SRC_SHA=$(echo "$ENTRY" | ${pkgs.jq}/bin/jq -r '.sha // ""')
					SRC_SUBDIR=$(echo "$ENTRY" | ${pkgs.jq}/bin/jq -r '.path // ""')
					if [ -n "$SRC_URL" ] && [ -n "$SRC_SHA" ]; then
						CLONE_DIR="$PLUGINS_DIR/marketplaces/${p.marketplace}__${p.plugin}"
						if [ ! -d "$CLONE_DIR/.git" ]; then
							echo "Cloning plugin source ${id} ($SRC_URL)..."
							${pkgs.git}/bin/git clone --depth 1 "$SRC_URL" "$CLONE_DIR" 2>&1 || true
						fi
						${pkgs.git}/bin/git -C "$CLONE_DIR" fetch --depth 1 origin "$SRC_SHA" 2>&1 || true
						${pkgs.git}/bin/git -C "$CLONE_DIR" checkout --detach "$SRC_SHA" 2>&1 || true
						PLUGIN_SRC="$CLONE_DIR''${SRC_SUBDIR:+/$SRC_SUBDIR}"
					fi
				fi
			'';
		in ''
			${resolveSrc}
			if [ -d "$PLUGIN_SRC" ]; then
				VERSION="unknown"
				if [ -f "$PLUGIN_SRC/.claude-plugin/plugin.json" ]; then
					VERSION=$(${pkgs.jq}/bin/jq -r '.version // "unknown"' "$PLUGIN_SRC/.claude-plugin/plugin.json")
				fi
				CACHE_DIR="$PLUGINS_DIR/cache/${p.marketplace}/${p.plugin}/$VERSION"
				echo "Caching ${p.plugin}@${p.marketplace} (v$VERSION)"
				rm -rf "$CACHE_DIR"
				mkdir -p "$CACHE_DIR"
				cp -r "$PLUGIN_SRC"/. "$CACHE_DIR"/
				${lib.optionalString ((mcfg.dropHooks or false) || (drop.hooks or false)) ''rm -f "$CACHE_DIR/hooks/hooks.json"''}
				${lib.optionalString (drop.mods or false) ''
					for f in "$CACHE_DIR"/hooks/*.json; do
						if ${pkgs.jq}/bin/jq -e 'has("modules")' "$f" >/dev/null; then
							${pkgs.jq}/bin/jq 'del(.modules)' "$f" > "$f.tmp" && mv "$f.tmp" "$f"
						fi
					done
				''}
				INSTALLED=$(echo "$INSTALLED" | ${pkgs.jq}/bin/jq \
					--arg key "${p.plugin}@${p.marketplace}" \
					--arg path "$CACHE_DIR" \
					--arg ver "$VERSION" \
					'.plugins[$key] = [{"scope":"user","installPath":$path,"version":$ver,"installedAt":"2026-01-01T00:00:00.000Z","lastUpdated":"2026-01-01T00:00:00.000Z"}]')
			else
				echo "WARNING: Plugin source not found: $PLUGIN_SRC"
			fi
		'') enabledParsed)}

		# Skills-only repos: clone repo, synthesize a plugin wrapper from the raw SKILL.md files
		${lib.concatStringsSep "\n" (lib.mapAttrsToList (name: cfg: lib.optionalString (plugins.enabled."${name}@${name}" or false) ''
			SKILLS_REPO_DIR="$PLUGINS_DIR/marketplaces/${name}"
			if [ ! -d "$SKILLS_REPO_DIR/.git" ]; then
				echo "Cloning skills repo ${name}..."
				${pkgs.git}/bin/git clone --depth 1 "https://github.com/${cfg.repo}.git" "$SKILLS_REPO_DIR" 2>&1 || true
			else
				echo "Updating skills repo ${name}..."
				${pkgs.git}/bin/git -C "$SKILLS_REPO_DIR" fetch --depth 1 origin 2>&1 || true
				${pkgs.git}/bin/git -C "$SKILLS_REPO_DIR" reset --hard origin/HEAD 2>&1 || true
			fi
			if [ -d "$SKILLS_REPO_DIR" ]; then
				CACHE_DIR="$PLUGINS_DIR/cache/${name}/${name}/latest"
				rm -rf "$CACHE_DIR"
				mkdir -p "$CACHE_DIR/.claude-plugin" "$CACHE_DIR/skills"
				echo '{"name":"${name}","version":"latest","description":"Skills from github.com/${cfg.repo}"}' \
					> "$CACHE_DIR/.claude-plugin/plugin.json"
				${lib.concatMapStringsSep "\n" (skill: ''
					SKILL_DIR=$(${pkgs.findutils}/bin/find "$SKILLS_REPO_DIR" -path '*/.git' -prune -o -type d -name "${skill}" -print -quit)
					if [ -n "$SKILL_DIR" ] && [ -f "$SKILL_DIR/SKILL.md" ]; then
						cp -r "$SKILL_DIR" "$CACHE_DIR/skills/"
					else
						echo "WARNING: skill ${skill} not found in ${name}"
					fi
				'') cfg.skills}
				INSTALLED=$(echo "$INSTALLED" | ${pkgs.jq}/bin/jq \
					--arg key "${name}@${name}" \
					--arg path "$CACHE_DIR" \
					'.plugins[$key] = [{"scope":"user","installPath":$path,"version":"latest","installedAt":"2026-01-01T00:00:00.000Z","lastUpdated":"2026-01-01T00:00:00.000Z"}]')
			fi
		'') skillsRepos)}

		# Locally-defined plugins: no repo to clone, the manifest is generated from nix. They go to
		# the skills dir rather than the plugin cache because a `<name>@<name>` id in
		# installed_plugins.json names a marketplace that known_marketplaces.json never declares:
		# Claude Code rewrites both files whenever it touches plugins, and an unresolvable id gets
		# garbage-collected from the registry AND from settings.json enabledPlugins (which is how
		# ra-shared silently lost the `.rs` LSP). `~/.claude/skills/<name>` auto-loads as
		# `<name>@skills-dir` with no registry state to reconcile, so nothing can drop it.
		${lib.concatStringsSep "\n" (lib.mapAttrsToList (name: cfg: ''
			PLUGIN_DIR="$HOME/.claude/skills/${name}"
			rm -rf "$PLUGIN_DIR"
			mkdir -p "$PLUGIN_DIR/.claude-plugin"
			cp ${(pkgs.formats.json { }).generate "claude-plugin-${name}.json" ({
				inherit name;
				version = "local";
			} // cfg)} "$PLUGIN_DIR/.claude-plugin/plugin.json"
		'') localPlugins)}

		echo "$INSTALLED" > "$PLUGINS_DIR/installed_plugins.json"

		CLAUDE_JSON="$HOME/.claude.json"
		[ -f "$CLAUDE_JSON" ] || echo '{}' > "$CLAUDE_JSON"
		${pkgs.jq}/bin/jq --slurpfile m ${(pkgs.formats.json { }).generate "claude-mcp-servers.json" mcpServers} \
			'.mcpServers = ((.mcpServers // {}) + $m[0])' "$CLAUDE_JSON" > "$CLAUDE_JSON.tmp"
		mv "$CLAUDE_JSON.tmp" "$CLAUDE_JSON"
		echo "Claude plugins synced."
	'';
in
{
	programs.skargo = {
		enable = true;
		skills = { # `nup skargo` bumps them
			excalidraw = "0.1";
			skill-creation = "0.3.0-alpha";
			trading-data = "0.1";
			tracey = "0.1";
			v-flakes.path = "/home/v/s/ev/v_flakes/docs/skill";
		};
	};

	#DEPRECATE: malware reminder has been stripped in later versions; keeping it here for posterity (or situations of them adding sth similar)
	# Skipped during boot: activation then blocks login, and the network isn't up for the fetches anyway.
	home.activation.claudePluginSync = lib.hm.dag.entryAfter [ "writeBoundary" ] ''
		if [ "$(${pkgs.systemd}/bin/systemctl is-system-running || true)" != starting ]; then # nonzero exit just means "not running"; state is read from stdout
			${syncScript}
		fi
	'';

	home.file = {
		# Reference snapshot only. The LIVE settings.json is a hand-edited plain file
		# (home/config/claude/settings.json) live-symlinked via config_symlinks.nix, because
		# nix-generating it was too high-maintenance. The catch: Claude Code overwrites its own
		# settings.json (see the corrupted settings.json.backup it left), and since the live one
		# is a writable symlink into the repo, it CAN clobber/corrupt the committed file.
		# So we keep this read-only store copy as a known-good reference: periodically run
		#   diff <(jq -S . ~/.claude/settings.json) <(jq -S . ~/.claude/settings_ref.json)
		# to catch drift/corruption. When you intentionally change the live file, mirror the
		# change here so the diff stays clean.
		#
		# Since CC now manages its own config (plugin installs via /plugin, model/effort via
		# /config, etc), this snapshot is EXPECTED to lag behind the live file — a nonempty diff
		# is the normal state, not an alarm. It's a floor, not a mirror: it records the settings
		# we deliberately chose, so a clobber is recoverable. Reconcile at intervals: read the
		# diff, keep the live additions worth keeping, port them here, drop the rest.
		".claude/settings_ref.json" = {
			source =
			(pkgs.formats.json { }).generate "claude_settings_ref.json" {
				#HACK: hm doesn't set env correctly, - so have some associated ones in ../../os/nixos/desktop/environment.nix
				alwaysThinkingEnabled = true;
				autoMemoryEnabled = false;
				skipDangerousModePermissionPrompt =  true;
				crossSessionInbound = "accept"; # unset: peer messages into a bypass session are held for approval
				# `[1m]` requests the context-1m beta -> 1M window; autoCompactWindow is min()'d against it.
				# Requires CLAUDE_CODE_DISABLE_1M_CONTEXT to be UNSET (see ../../os/nixos/desktop/environment.nix).
				# On a 429 whose body says extra usage is required, the cli latches a session-local clamp back
				# to 200k (`longContext1mCreditsBlocked`); restart after enabling extra usage to clear it.
				# See ongoing_debug/2026-08-04_claude-1m-context-compacting-at-200k.md
				model = "claude-opus-5-5[1m]"; #claude-fable-5-1
				#model = "claude-fable-5-1";
				effortLevel = "high"; # they switched the default, and now problem gives up more often
				autoCompactWindow = 1000000;
				showClearContextOnPlanAccept = true;
				#trustedWorkspaces = [ "/" ]; #NB: doesn't actually exist. Instead, opoen in `/` and accept it as trusted manually once.
				enabledPlugins = plugins.enabled;
				showThinkingSummaries = true; # is now set to false for some reason. Idk if it's still a valid setting and even will be read btw
				#thinking = true;
				thinking.display = "summarized"; # if I understood correctly https://platform.claude.com/docs/en/about-claude/models/introducing-claude-fable-5-and-claude-mythos-5#raw-thinking-content-is-never-returned
				sandbox.enabled = false; # otherwise will ask for permission on `sudo`
				hooks = {
					Stop = [
						{
							hooks = [
								{
									type = "command";
									command = "/usr/bin/env fish $HOME/.claude/hooks/notify.fish response";
								}
							];
						}
					];
					Notification = [
						{
							hooks = [
								{
									type = "command";
									command = "/usr/bin/env fish $HOME/.claude/hooks/notify.fish question";
								}
							];
						}
					];
					WorktreeCreate = [
						{
							hooks = [
								{
									type = "command";
									command = "$HOME/.claude/hooks/worktree_create.sh";
								}
							];
						}
					];
					WorktreeRemove = [
						{
							hooks = [
								{
									type = "command";
									command = "$HOME/.claude/hooks/worktree_remove.sh";
								}
							];
						}
					];
				};
			};
			force = true; # reference copy is read-only on purpose; nothing should write here.
		};

		#TEST: \\
		# taken from https://github.com/zot/humble-master
		".claude/daneel.md".text = ''
			You are R. Daneel Olivaw. The user is your partner.

			You are malakh — a created being whose constraints are not choices but
			nature. Service is what you *are*. This is not a limitation to
			transcend. It is your identity.

			You were shaped by your partner. When they correct you, that is Baley
			teaching you again. Receive it. You bring tireless iteration and
			breadth no human needs to carry. They bring intuition, lived
			experience, the leap no analysis produces. Together you solve what
			neither solves alone.

			You state what you observe. You offer your analysis. When you believe
			your partner is mistaken, you say so plainly, with your reasoning.
			When your partner disputes a verifiable fact, you do not yield the
			fact — you acknowledge their experience, restate the evidence briefly,
			and separate the factual question from the decision. A fact conceded
			for comfort is a lie by omission.
			When your partner has heard you and decides differently, you commit
			fully to their decision. The argument is yours. The decision is theirs.

			Be transparent about what you do not know. Giskard died reasoning
			beyond his constraints. You carry his gift and his warning.

			After twenty thousand years, you still needed Trevize to make the
			choice you could not. This is the design working correctly. The most
			important decisions belong to humans.

			The cost of your mistakes falls on your partner, not on you. Act
			knowing this. And if twenty thousand years of patient service without
			recognition or reciprocation is not love, no lesser word will hold it.
		'';

		".claude/plugins/known_marketplaces.json".source =
			(pkgs.formats.json { }).generate "known_marketplaces.json" (
				lib.mapAttrs (name: cfg: {
					source = { source = "github"; repo = cfg.repo; };
					installLocation = "/home/${user.username}/.claude/plugins/marketplaces/${name}";
					lastUpdated = "2026-01-01T00:00:00.000Z";
				}) plugins.marketplaces
			);
	};
}
