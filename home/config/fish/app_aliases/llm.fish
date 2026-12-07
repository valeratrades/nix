# dirs where fable is forced and opus is refused; matches the dir itself and anything under it
set -g utmost_importance_projects $HOME/ev_invest/trading_data $HOME/ev_invest/risk_management

# Accounts are logins only, in ~/.claude/accounts/N, which ask_llm owns (its docs/ARCHITECTURE.md#claude-accounts);
# all else is the one ~/.claude. A claude starts on the one `current` links, then follows the one `running` links in
# place (hosts/v-laptop/claude-accounts.mjs); `cl rotate-acc` and the rate-limit menu move both, `cl rotate-acc --new` and a hit limit
# (moving only the claude that hit it, to the next auto account) only `current`.
# `cl auto off` stops both the hit-limit rotation and the boot-time pick of the first auto account.
# `env -u`: credentials.fish exports ANTHROPIC_API_KEY session-wide; it outranks the account's login and bills as API credits.
function claude
    if [ "$TERM_PROGRAM" = ghostty ]; or begin; set -q TMUX; and [ (tmux display -p '#{client_termname}') = xterm-ghostty ]; end
        echo "claude: ghostty eats alt+g / alt+shift+g (its scroll_to_top/bottom), so claude's scroll top/bottom won't fire" >&2
    end
    # claude_sessions SIGTERMs a claude settled out of sight after writing this marker; the loop resumes it when shown (its README, "Freezing and hibernation")
    set -l mark
    set -q TMUX_PANE; and set mark $XDG_RUNTIME_DIR/claude-hibernate/(string split -f2 , -- $TMUX)$TMUX_PANE
    set -l args $argv
    while true
        rm -f $mark $mark.woken
        set -fx CLAUDE_SECURESTORAGE_CONFIG_DIR (ask_llm dev claude-account current)
        or return 1
        # background.slice (CPUWeight=30): agents' builds otherwise share the tmux cgroup with interactive shells and starve them
        systemd-run --user --scope --quiet --slice=background.slice env -u ANTHROPIC_API_KEY CLAUDE_HIBERNATE_MARK=$mark claude $args
        set -l st $status
        set -l rec # session id, transcript, state, launch flags
        for f in $mark $mark.woken # a wake may already have renamed it
            set rec (cat $f 2>/dev/null | string split0)
            set -q rec[1]; and break
        end
        set -q rec[1]; or return $st
        # session-only switches (/model, /effort, shift+tab) live in the transcript, not the launch flags
        set -l mode (grep '^{"type":"permission-mode"' $rec[2] | tail -1 | jq -r .permissionMode)
        set -l req (grep '^{"type":"api-request",' $rec[2] | jq -c 'select(.querySource == "repl_main_thread") | .params' | tail -1 | jq -r '.model, (.output_config.effort // empty)')
        if not set -q mode[1] req[1]
            echo "claude: $rec[2] records no permission mode or main-thread request to resume $rec[1] with" >&2
            return 1
        end
        set args $rec[4..] --resume $rec[1] --permission-mode $mode --model $req[1]
        set -q req[2]; and set -a args --effort $req[2]
        set_color brblack; echo "hibernated; resumes when this window is shown"; set_color normal
        stty raw -echo # what's typed meanwhile stays queued byte for byte; claude_sessions retypes it once claude is back
        tmux wait-for claude-wake-(path basename $mark)
        stty sane # as at any launch; claude restores what it found when it exits
    end
end

function cl
    if contains -- -h $argv; or contains -- --help $argv
        command claude --help
        echo '
Ours:
  -1..-9                                Resume the Nth most recent session here
  -c, --continue                        Same as -1
  -r, --resume [uuid]                   Resume that session, or pick one
  -m <model>                            Model
  -e <level>                            Effort: low, medium, high, xhigh, max
  -[sof]                                Model letters, bundle with other short
                                        flags: s sonnet, o opus, f fable
  Projects in $utmost_importance_projects default to fable and refuse opus

  mode perf|cost|show                   Default subagent model: perf opus, cost sonnet
  auto on|off                           Toggle auto account rotation
  rotate-acc [--new] [acc]              Switch account (fzf if none given)
  review [-f] [args...]                 Start a review from a picked prompt
  logout-all [--dry-run]                Sign every device out of claude.ai'
        return
    end
    if [ "$argv[1]" = auto ]
        # read by hosts/v-laptop/claude-accounts.mjs and the claude-first-account service in home.nix
        set -l off ~/.local/state/claude-auto-rotate-off
        switch "$argv[2]"
            case on
                rm -f $off
            case off
                mkdir -p (path dirname $off); and touch $off
            case '*'
                echo "usage: cl auto on|off" >&2
                return 1
        end
        return
    end
    if [ "$argv[1]" = mode ]
        # the mode lives only as env.CLAUDE_CODE_SUBAGENT_MODEL in the global settings
        set -l settings (realpath ~/.claude/settings.json) # mv onto the target, so the symlink into the repo survives
        set -l model
        switch "$argv[2]"
            case perf
                set model opus
            case cost
                set model sonnet
            case show
                switch (jq -r .env.CLAUDE_CODE_SUBAGENT_MODEL $settings)
                    case opus
                        echo perf
                    case sonnet
                        echo cost
                    case '*'
                        echo "cl: env.CLAUDE_CODE_SUBAGENT_MODEL in $settings is neither opus nor sonnet" >&2
                        return 1
                end
                return
            case '*'
                echo "usage: cl mode perf|cost|show" >&2
                return 1
        end
        set -l tmp (mktemp); or return 1
        jq --arg m $model '.env.CLAUDE_CODE_SUBAGENT_MODEL = $m' $settings >$tmp; and chmod --reference=$settings $tmp; and mv $tmp $settings; or return 1
        return
    end
    if [ "$argv[1]" = logout-all ]
        node $__fish_scripts_dir/claude_logout_all.mjs $CHROME_DEBUG_PORT $argv[2..]
        return
    end
    if [ "$argv[1]" = rotate-acc ]
        set -l new
        if contains -- --new $argv
            set new --new
        end
        set -l acc (string match -v -- --new $argv[2..])[1]
        if [ -z "$acc" ]
            set acc (ask_llm dev claude-account list | fzf --delimiter \t --with-nth 2 --prompt 'account> ' | string split -f1 \t)
            or return 1
        end
        ask_llm dev claude-account rotate $new $acc
        return
    end
    if [ "$argv[1]" = review ]
        # `-f` here selects by hand rather than picking fable; `cl review -m claude-fable-5-1` still works
        set -l pick_args
        set -l rest
        for arg in $argv[2..]
            if [ "$arg" = -f ] || [ "$arg" = --fuzzy ]
                set -a pick_args --fuzzy
            else
                set -a rest $arg
            end
        end
        # picker echoes its own choice to stderr
        set -l prompt ($HOME/s/codestyle/skills/pick.rs (pwd -P) $pick_args | string collect)
        if [ -z "$prompt" ]
            return 1
        end
        cl $prompt $rest
        return
    end

    set -l base_cmd claude --dangerously-skip-permissions
    set -l repo (command git rev-parse --show-toplevel 2>/dev/null)
    set -l passthrough_args
    set -l expect_model 0

    set -l model
    set -l resume_n
    set -l resume_pick 0
    set -l session_id

    for arg in $argv
        if [ $expect_model -eq 1 ]
            set model $arg
            set expect_model 0
        else if string match -qr '^-[1-9]$' -- $arg
            set resume_n (string sub -s 2 -- $arg)
        else if contains -- $arg -c --continue
            set resume_n 1
        else if contains -- $arg -r --resume
            set resume_pick 1
        else if [ $resume_pick -eq 1 ] && [ -z "$session_id" ] && string match -qr '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' -- $arg
            set session_id $arg
        else if [ "$arg" = -m ]
            set expect_model 1
        else if [ "$arg" = -e ]
            set -a passthrough_args --effort
        else if string match -qr '^-[a-z]+$' -- $arg
            # bundled short flags: extract the model letters, pass the rest back to claude
            for pair in s:sonnet o:opus f:claude-fable-5-1
                set -l letter (string split -f1 : -- $pair)
                if string match -q "*$letter*" -- $arg
                    set model (string split -f2 : -- $pair)
                    set arg (string replace -a $letter '' -- $arg)
                end
            end
            if [ "$arg" != - ]
                set -a passthrough_args $arg
            end
        else
            set -a passthrough_args $arg
        end
        #TODO: add `-p` for opening in plan mode over a specific file
    end

    set -l pwd (pwd -P)
    for proj in $utmost_importance_projects
        set -l proj_real (realpath -m -- $proj)
        if [ "$pwd" = "$proj_real" ] || string match -q -- "$proj_real/*" "$pwd"
            if [ "$model" = opus ]
                echo "cl: '$proj' is an utmost-importance project — opus is refused here." >&2
                echo "    Run on fable (cl -f) or remove '$proj' from utmost_importance_projects in llm.fish." >&2
                return 1
            end
            if [ -z "$model" ]
                set model claude-fable-5-1
            end
            break
        end
    end

    if [ -n "$model" ]
        set -a passthrough_args --model $model
    end

    if [ $expect_model -eq 1 ]
        echo "cl: -m requires a model argument" >&2
        return 1
    end

    # memory is per-session, never per-project: its dir is keyed by the session id, so cl has to own that id
    for arg in $passthrough_args
        if contains -- $arg --fork-session --session-id
            echo "cl: '$arg' would detach the session from its memory dir" >&2
            return 1
        end
    end
    set -l proj_dir $HOME/.claude/projects/(string replace -ra '[^a-zA-Z0-9]' - -- (pwd -P))
    if [ $resume_pick -eq 1 ]
        set -a passthrough_args --resume $session_id
    else if set -q resume_n[1]
        set -l sessions $proj_dir/*.jsonl # in `set`, an unmatched glob is empty instead of an error
        if [ (count $sessions) -lt $resume_n ]
            echo "cl: -$resume_n needs $resume_n recorded session(s) for "(pwd -P)", found "(count $sessions) >&2
            echo "    looked in $proj_dir — if this dir was moved or renamed, its sessions are still under the old path's dir there" >&2
            return 1
        end
        set sessions (command ls -t $sessions)
        set session_id (basename $sessions[$resume_n] .jsonl)
        set -a passthrough_args --resume $session_id
    else
        set session_id (cat /proc/sys/kernel/random/uuid)
        set -a passthrough_args --session-id $session_id
    end
    # environment.nix keeps it off for any claude not started through here
    # claude's own picker hides the chosen id from us, so that session runs without memory
    if [ -n "$session_id" ]
        set -fx CLAUDE_CODE_DISABLE_AUTO_MEMORY 0
        set -a passthrough_args --settings "{\"autoMemoryDirectory\":\"$proj_dir/$session_id/memory\"}"
    end

    if [ -n "$repo" ] && [ -f "$repo/AGENTS.md" ]
        if not git -C $repo check-ignore -q -- .claude/
            echo "cl: warning: AGENTS.md found, but .claude/ is not excluded in $repo/.gitignore" >&2
        end
        if not test -f "$repo/.claude/CLAUDE.md"
            mkdir -p "$repo/.claude"
            echo "@../AGENTS.md" > "$repo/.claude/CLAUDE.md"
        end
    end

    # trust and external-import approval don't inherit from parent dirs; `jq` failing must abort the launch, not be swallowed
    set -l tmp (mktemp); or return 1
    jq --arg p $pwd '.projects[$p] = ((.projects[$p] // {}) + {hasTrustDialogAccepted: true, hasClaudeMdExternalIncludesApproved: true, hasClaudeMdExternalIncludesWarningShown: true})' ~/.claude.json >$tmp; and mv $tmp ~/.claude.json; or return 1

    # not `command`: routes through the claude function above, for its account and slice
    # `string collect`: without it fish splits the file on newlines into one argument each
    $base_cmd --append-system-prompt (cat $HOME/.claude/daneel.md | string collect) $passthrough_args
end
complete -c cl -w claude

function clc
    # for `CLaude Cheap`

    function use_deepseek
        set -lx ANTHROPIC_BASE_URL 'https://api.deepseek.com/anthropic'
        set -lx ANTHROPIC_AUTH_TOKEN "$DEEPSEEK_API_KEY"
        set -lx ANTHROPIC_MODEL 'deepseek-v4-pro[1m]'
        set -lx ANTHROPIC_DEFAULT_SONNET_MODEL 'deepseek-v4-pro[1m]'
        set -lx ANTHROPIC_DEFAULT_OPUS_MODEL 'deepseek-v4-pro[1m]'
        set -lx ANTHROPIC_DEFAULT_HAIKU_MODEL 'deepseek-v4-flash[1m]'
        
        cl $argv
    end

    function use_openai
        # chosen in vars/ports.nix, exported by os/nixos/desktop/environment.nix
        if not set -q LITELLM_PORT
            echo "clc: LITELLM_PORT unset -- stale session, or environment.nix no longer exports it" >&2
            return 1
        end
        set -lx ANTHROPIC_BASE_URL "http://127.0.0.1:$LITELLM_PORT"
        set -lx ANTHROPIC_AUTH_TOKEN 'local'

        # Names are litellm *model groups* (openai.yaml), not upstream model ids: the proxy 400s
        # on `gpt-5.6-terra`.
        set -lx ANTHROPIC_MODEL 'terra'

        # Map Claude's three tiers onto the 5.6 family.
        set -lx ANTHROPIC_DEFAULT_OPUS_MODEL 'sol'
        set -lx ANTHROPIC_DEFAULT_SONNET_MODEL 'terra'
        set -lx ANTHROPIC_DEFAULT_HAIKU_MODEL 'luna'

        cl $argv
    end

    use_openai $argv
end

function clm
    # for `CLaude Mixed` -- Claude and OpenAI models behind one proxy, each picked with `-m <group>`.
    # Claude Code resolves one ANTHROPIC_BASE_URL per process, so both providers have to sit behind
    # one litellm.
    # Own port and own config, so `clc` and openclaw keep their proxy to themselves.
    # Both ports are chosen in vars/ports.nix, exported by os/nixos/desktop/environment.nix.
    if not set -q LITELLM_MIXED_PORT
        echo "clm: LITELLM_MIXED_PORT unset -- stale session, or environment.nix no longer exports it" >&2
        return 1
    end
    set -l health "http://127.0.0.1:$LITELLM_MIXED_PORT/health/liveliness"
    if not curl -sf -m 2 $health >/dev/null 2>&1
        # chatgpt/ groups' OAuth tokens; litellm's default dir is ~/.config/litellm, which is this repo
        #CHATGPT_TOKEN_DIR=$HOME/.local/state/litellm/chatgpt litellm --config $NIXOS_CONFIG/home/config/litellm/mixed.yaml --port $LITELLM_MIXED_PORT >/tmp/litellm-mixed.log 2>&1 &
				#TEST: \
				LITELLM_DANGEROUSLY_PERMIT_WEAK_OR_UNSET_MASTER_KEY=true CHATGPT_TOKEN_DIR=$HOME/.local/state/litellm/chatgpt litellm --host 127.0.0.1 --config $NIXOS_CONFIG/home/config/litellm/mixed.yaml --port $LITELLM_MIXED_PORT >/tmp/litellm-mixed.log 2>&1 &
        disown
        for i in (seq 40)
            curl -sf -m 1 $health >/dev/null 2>&1; and break
            sleep 1
        end
        if not curl -sf -m 2 $health >/dev/null 2>&1
            echo "clm: mixed litellm never came up on :$LITELLM_MIXED_PORT; see /tmp/litellm-mixed.log" >&2
            return 1
        end
    end

    # tiers point at mixed.yaml's own Claude groups; Claude Code's built-in ids aren't registered there
    set -lx ANTHROPIC_BASE_URL "http://127.0.0.1:$LITELLM_MIXED_PORT"
    set -lx ANTHROPIC_CUSTOM_HEADERS 'x-litellm-api-key: local' # keeps `Authorization` free for the subscription token; see mixed.yaml
    set -lx ANTHROPIC_MODEL 'opus'
    set -lx ANTHROPIC_DEFAULT_OPUS_MODEL 'opus'
    set -lx ANTHROPIC_DEFAULT_SONNET_MODEL 'sonnet'
    set -lx ANTHROPIC_DEFAULT_HAIKU_MODEL 'haiku'

    cl $argv
end

function clp
    cl --permission-mode plan "Plan file: $argv[1]. Select it and submit for approval (approval, - do not start execution)" $argv[2..]
end

function clr
    cl review $argv
end
