My dots

## Reqs
### creds
~/s/g/private/credentials.fish file with following variables set:
```fish
$GITHUB_KEY
```

### hardware-configuration
Should have your correct `hardware-configuration.nix` at `/etc/nixos/hardware-configuration.nix`. In my setup hosts normally include their associated `hardware-configuration.nix` files, but they are used as a backup in case `/etc/nixos/hardware-configuration.nix` is not found.

### config location
This configuration **MUST** be located in `~/nix`, (because I didn't find a way to get the actual positions of the files in which the code being ran is written at runtime, so many things assume `~/nix` to be the config root.


## Installation
Set the `INSTALL_PATH`, then run
```sh
sh << 'EOF'
INSTALL_PATH="..."
if [ "$INSTALL_PATH" = "..." ]; then
    echo "set the INSTALL_PATH to the target installation path, then rerun the command"
    return 1
fi
mkdir -p "$(dirname "$INSTALL_PATH")" && \
git clone --depth=1 https://github.com/valeratrades/nix "$INSTALL_PATH" && \
cd "$INSTALL_PATH"
EOF
```



### Manual adjustments
Introduced `MANUAL` keyword in config next to things that require manual adjustments and cannot be proceduralized. Do not guarantee surjectivity.

Currently:
- git config in ./os/configuration.nix must be adjusted for the correct username and email
- OBS: stream key, screen-capture grant, chat browser-source url, websocket password (see `home/config/obs-studio/sync.py`)

## Usage
```sh
fhs
```

Spawns an fhs-compatible shell

### Server deployment
```sh
cd $NIX_HOME
sudo nixos-rebuild switch -I nixos-config=./os/nixos/server-standalone.nix
```

Login as the `nixos` user - configs are automatically available.


## Dev
Currently config is impure. For possibility of reversion, all known places that introduce impurities are marked with `#IMPURE`, and skipped under pure evaluation (`up --pure`).

## LLM
Claude Code config lives in [home/config/claude/](home/config/claude/), symlinked into `~/.claude/`.

### Per-repo settings
`<repo>/.claude/settings.local.json` (gitignored, machine-local) layers over global [settings.json](home/config/claude/settings.json): objects merge by key, arrays concatenate, conflicting scalars take the repo value. Only picked up when the session is started inside that repo.

### Other providers: `clm`
`clm` runs Claude Code through a local litellm ([mixed.yaml](home/config/litellm/mixed.yaml)), so any model there is one `-m` away, and sessions resume across `cl`/`clm` (`-1`).
- `opus` `sonnet` `fable` `haiku`: Anthropic, billed to the Max subscription (Claude Code's login token, forwarded by litellm)
- `sub-{sol,terra,luna,astra}`: OpenAI on the ChatGPT subscription (login in `~/.local/state/litellm/chatgpt`)
- `token-{sol,terra,luna,astra,pro}`: OpenAI on `OPENAI_API_KEY`; `-s`/`-t`/`-l` pick these

Names are versionless, pointed at the newest model of each tier. For Anthropic-only work prefer `cl`: `clm` bills the API and adds a proxy hop.

### Helper agent model
Global default is `env.CLAUDE_CODE_SUBAGENT_MODEL = "sonnet"`. To bump a repo to Opus:
```json
{"env": {"CLAUDE_CODE_SUBAGENT_MODEL": "opus"}}
```
in its `.claude/settings.local.json`. Find existing overrides: `rg -l -uu SUBAGENT_MODEL ~/s -g settings.local.json`.

Precedence: `model` arg on the spawn call > agent frontmatter `model:` (eg [agents/](home/config/claude/agents/)) > this env var > session's own model. Forks always inherit the session model.

## Other
### Philosophy
- No convenience optimisations should be made for suboptimal actions/behaviors/patterns. For example, I will never have `Spotify` pinned to a designated workspace, as it is desirable to maximize friction around these.

- Declarative > Situational. That's the reason I don't end up using shortcuts for switching panes. All my tools must be designed with this in mind: it's fine if more work is required for the same action, as long as this leads to it being [pure](<https://en.wikipedia.org/wiki/Pure_function>); and then all situational, impure, shortcuts should not be introduced at all, as it only convolutes the manpage. The largest change in behavior this should prompt: getting rid of all toggles, unless it is meant to be evoked exclusively via keybind, (meaning can't add <command> on / <command> off), and there is a keybind deficit.

- all shortcuts, scripts and tools must be 5std reliable. If they fail more often, the default should be used. Indexing some but not much for how important the tool is.

#### Cli
Target length for general aliases is 2 characters, if they are important enough.
One-letter cases are mostly reserved for custom scripts, local to the project, eg: commands initialized when I `cs` into a directory with `run.sh` in it.

#### Data Storage
Each thing should be stored based on how it will be **used**, **not** on how it was **created**.

For example, a PA screenshot should not go to say [~/Images/Screenshots] nor even to [~/Images/Screenshots/PA/], but to say [~/trading/strats/relevant/strat/path/], along all the other considerations on that strat (.md, .rnote, etc; maybe even some scripts)
Same thing applies to notes (don't make folders for a book, - sort ideas out into correct places in the knowledge-base or discard).

# New pc setup steps
- disable default F key functions
- turn off Secure Boot

# Raspberry Pi 5 / the AWS fallback
Both EV-invest platform hosts live in [EV-invest/devops](https://github.com/EV-invest/devops) under `nix/` — see its `nix/README.md`. What stays here is laptop-side: the aarch64 binfmt that builds the Pi's image, the SSH aliases, the `led` function.
