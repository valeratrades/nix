function sudo; command sudo -E $argv; end

function chh
    sudo chmod -R 777 ~/
end

function usb
    set partition (or $argv[1] "/dev/sdb1")
    sudo mkdir -p /mnt/usb
    sudo chown (whoami):(whoami) /mnt/usb
    sudo mount -o rw $partition /mnt/usb
    cd /mnt/usb
    exa -A
end

function creds
    set _dir "$HOME/s/g/private/"
    git -C $argv[1] pull > /dev/null 2>&1
    nvim "$_dir/credentials.fish"
    git -C $_dir add -A; and git -C $_dir commit -m "."; and git -C $_dir push
end

function lg
    if test (count $argv) = 1
        ls -lA | rg $argv[1]
    else if test (count $argv) = 2
        ls -lA $argv[1] | rg $argv[2]
    end
end

function fz
    fd $argv | jfind
end

# sync dots
function sd
    $HOME/.dots/main.sh sync $argv > /tmp/dots_log.txt 2>&1 &
end

function chess
    source $HOME/envs/Python/bin/activate
    py -m cli_chess --token lip_sjCnAuNz1D3PM5plORrC
end

function matrix
    function cleanup
        sed -i "s/#import =/import =/" ~/.config/alacritty/alacritty.toml
    end

    trap cleanup EXIT
    trap cleanup INT

    sed -i "s/import =/#import =/" ~/.config/alacritty/alacritty.toml
    unimatrix -s96 -fa
    cleanup
end

function fd; command fd -I --full-path $argv; end # Ignores .gitignore, etc.
function rg; command rg -I --glob '!.git' -H $argv; end # Ignores case sensitivity and .git directories.
function pkill
    for arg in $argv
        if string match -qr -- '^[^-]' $arg
            if test (string length $arg) -le 2
                echo "Warning: pattern '$arg' is very short (<=2 chars) and may match unintended processes."
                read -P "Continue? [y/N] " confirm
                if not string match -qir '^y' $confirm
                    echo "Aborted."
                    return 1
                end
            end
            break
        end
    end
    command pkill $argv
end

function ureload; pkill -u (whoami) $argv; end # Kill all processes of the current user.
function rf --wraps 'sudo rm -rf'; sudo rm -rf $argv; end
#alias massren="py $HOME/clone/massren/massren -d '' $argv"
function jp --wraps 'jupyter lab -y'; jupyter lab -y $argv; end
#alias tree="tree -I 'target|debug|_*'"
function lhost; nohup chromium http://localhost:8080/ >/dev/null 2>&1 &; end
function sound --wraps qpwgraph; qpwgraph $argv; end
function video_cut --wraps video-cut; video-cut $argv; end
function ss --wraps 'sudo systemctl'; sudo systemctl $argv; end
function wl_copy --wraps wl-copy; wl-copy $argv; end
function gz --wraps 'tar -xvzf -C'; tar -xvzf -C $argv; end
function tokej; tokei -o json | jq . >/tmp/tokei.json $argv; end
function book --wraps 'booktyping run --myopia'; booktyping run --myopia $argv; end
function tokio-console; command tokio-console --lang en_US.UTF-8 $argv; end
function tokio_console --wraps tokio-console; tokio-console $argv; end
function fm --wraps yazi; yazi $argv; end # File manager
function dragon-drop
	if set -q argv[1]
		command dragon-drop $argv
		return
	end
	set -l picked (mktemp)
	nvim . "+TermFileChooserOpen $picked"
	and test -s $picked
	and command dragon-drop --all (cat $picked)
	set -l ret $status
	rm $picked
	return $ret
end
function t # `t -N`: Nth newest, 1-indexed like `cl -N`
    set -l n 1
    if string match -qr '^-[1-9]$' -- $argv[1]
        set n (string sub -s 2 -- $argv[1])
    else if set -q argv[1]
        echo "t: expected -N (1-9), got $argv[1]" >&2
        return 1
    end
    eza --no-quotes -snew -r | sed -n {$n}p  # --no-quotes: else eza wraps space-containing names in '' when piped, breaking `unzip (t)` etc.
end
function mongodb --wraps mongosh; mongosh "mongodb+srv://test.di2kklr.mongodb.net/" --apiVersion 1 --username valeratrades --password $MONGODB_PASSWORD $argv; end
function sql --wraps sqlite3; sqlite3 $argv; end
function poetry; POETRY_KEYRING_DISABLED=true command poetry $argv; end
function dk --wraps 'sudo docker'; sudo docker $argv; end
function hardware --wraps 'sudo lshw'; sudo lshw $argv; end
function keys --wraps 'xev -event keyboard'; xev -event keyboard $argv; end
function audio --wraps qpwgraph; qpwgraph $argv; end
function test_mic --wraps 'arecord -c1 -vvv /tmp/mic.wav'; arecord -c1 -vvv /tmp/mic.wav $argv; end
function neofetch --wraps fastfetch; fastfetch $argv; end
function pro_audio --wraps pulsemixer; pulsemixer $argv; end
function pfind; procs --tree | fzf $argv; end
function tree; fd . | as-tree $argv; end
function bak --wraps XDG_CONFIG_HOME=/home/v/.dots/home/v/.config; XDG_CONFIG_HOME=/home/v/.dots/home/v/.config $argv; end
function as_term --wraps 'script -qfc'; script -qfc $argv; end
function wget --wraps 'aria2c -x16'; aria2c -x16 $argv; end
function cdd; cd .. && cd - $argv; end # effectively just reloads `direnv`
function monkey --wraps smassh; smassh $argv; end
function bbeats; sudo -Es nice -n -20 /etc/profiles/per-user/v/bin/bbeats $argv; end # otherwise any demanding process will produce bad breaks in sound
function workspaces --wraps 'swaymsg -t get_tree'; swaymsg -t get_tree $argv; end # shortcut for ease of remembrance by Ania and Tima
function q --wraps 'ask_llm -f'; ask_llm -f $argv; end
function ytd --wraps yt-dlp; yt-dlp -x --audio-format mp3 --cookies-from-browser firefox $argv; end # downloads audio from yt; you provide <URL>
function dr --wraps 'deno run -A ./tmp/cmd.ts'; deno run -A ./tmp/cmd.ts $argv; end # `dr` for `deno run`; follows https://matklad.github.io/2026/01/27/make-ts.html
function accounting --wraps 'nix run ~/s/ev/_sa/accounting'; nix run ~/s/ev/_sa/accounting $argv; end

function oclaw; cd ~/.openclaw/workspace && tn openclaw $argv; end # openclaw agent workspace in a named tmux session
function oc --wraps 'node ~/g/openclaw/openclaw.mjs'; node ~/g/openclaw/openclaw.mjs $argv; end # openclaw CLI, same invocation as configureOpenclaw's local helper

function ubuntu_vm
	set -l iso_dir "$HOME/.cache/gnome-boxes/isos"

	# Find existing ISO if already downloaded
	set -l existing (ls "$iso_dir"/ubuntu-24.04*-desktop-amd64.iso 2>/dev/null | head -1)
	#if test -n "$existing"
	if [ -n "$existing" ]
		gnome-boxes "$existing"
		return
	end

	# Resolve current point release from the directory listing
	echo "Resolving latest Ubuntu 24.04 ISO..."
	set -l iso_name (curl -sL https://releases.ubuntu.com/24.04/ | string match -r 'ubuntu-24\.04\.[0-9]+-desktop-amd64\.iso' | head -1)
	if test -z "$iso_name"
		echo "Failed to find Ubuntu 24.04 desktop ISO on releases.ubuntu.com"
		return 1
	end

	set -l iso_url "https://releases.ubuntu.com/24.04/$iso_name"
	echo "Downloading $iso_name..."
	mkdir -p "$iso_dir"
	aria2c -x16 -d "$iso_dir" -o "$iso_name" "$iso_url"
	or return 1

	gnome-boxes "$iso_dir/$iso_name"
end


function phone_wifi
	sudo nmcli dev wifi connect Valera password 12345678
end

function age_key
	# Deps: nix
	# Ex: age_key -s; age_key -g

	set set false
	set get false
	if [ "$argv[1]" = "-s" ] || [ "$argv[1]" = "--set" ]
		set set true
	end
	if [ "$argv[1]" = "-g" ] || [ "$argv[1]" = "--get" ]
		set get true
	end

	if [ "$set" = true ]
		set private_key (nix run nixpkgs#ssh-to-age -- -private-key -i ~/.ssh/id_ed25519)
		mkdir -p ~/.config/sops/age
		echo $private_key > ~/.config/sops/age/keys.txt
		echo "Key generated and saved to ~/.config/sops/age/keys.txt"
	else if [ "$get" = true ]
		nix shell nixpkgs#age -c age-keygen -y ~/.config/sops/age/keys.txt
	else
		return 1
	end
end

function sway_mv; $NIXOS_CONFIG/home/config/sway/sway_mv.sh $argv; end
# closes the focused top-level tab, else everything tiled on the workspace
function sway_close
	for id in (swaymsg -t get_tree | jq '
		def tiling_focus: [.focus[] as $f | .nodes[] | select(.id == $f)][0];
		first(.. | objects | select(.type == "workspace" and any(..; .focused? == true)))
		| (if .layout == "tabbed" then . else tiling_focus | select(.layout == "tabbed") end | tiling_focus | .id) // .nodes[].id')
		swaymsg "[con_id=$id] kill" >/dev/null
	end
end
function sway_rect
	if string match -qr '^[0-9]+$' $argv[1]
		swaymsg -t get_tree | jq '.. | select(.pid?=='$argv[1]') | .rect'
	else
		swaymsg -t get_tree | jq '.. | select(.app_id?=="'$argv[1]'") | .rect'
	end
end
function position_window
	# Args
	# 1. select_with: query to select the window, e.g. "app_id='nyxt'"
	# 2. rect: JSON string with x, y, width, height; matches swaymsg output for the `rect` field
	# # Ex
	# position_window 'app_id="nyxt"' '{"x": 1525, "y": 2225, "width": 956, "height": 437}'

	set select_with $argv[1]
	set rect $argv[2]

	set x (echo $rect | jq '.x')
	set y (echo $rect | jq '.y')
	set width (echo $rect | jq '.width')
	set height (echo $rect | jq '.height')

	# First resize, then move
	swaymsg "[$select_with] resize set $width $height; [$select_with] move absolute position $x $y"
end
function position_over_tmux_pane
	#Ex: position_over_tmux_pane 'app_id="nyxt"'

	set outer_shell_rect (swaymsg -t get_tree | jq '.. | select(.focused?) | .rect')
	set outer_shell_x (echo $outer_shell_rect | jq '.x')
	set outer_shell_y (echo $outer_shell_rect | jq '.y')
	set outer_shell_width (echo $outer_shell_rect | jq '.width')
	set outer_shell_height (echo $outer_shell_rect | jq '.height')

	set tmux_window_width (tmux display-message -p '#{window_width}')
	set tmux_window_height (tmux display-message -p '#{window_height}')
	set tmux_scale_x (math "$outer_shell_width / $tmux_window_width")
	set tmux_scale_y (math "$outer_shell_height / $tmux_window_height")

	set tmux_pane_width (tmux display-message -p '#{pane_width}')
	set tmux_pane_height (tmux display-message -p '#{pane_height}')
	set _width (math "round($tmux_pane_width * $tmux_scale_x)")
	set _height (math "round($tmux_pane_height * $tmux_scale_y)")

	set tmux_pane_x (tmux display-message -p '#{e|+:#{window_x},#{pane_left}}')
	set tmux_pane_y (tmux display-message -p '#{e|+:#{window_y},#{pane_top}}')
	set _x (math "round($outer_shell_x + ($tmux_pane_x * $tmux_scale_x))")
	set _y (math "round($outer_shell_y + ($tmux_pane_y * $tmux_scale_y))")

	echo "$_width $_height $_x $_y"

	position_window $argv[1] "{\"x\": $_x, \"y\": $_y, \"width\": $_width, \"height\": $_height}"
end

function selfie
	fswebcam /tmp/selfie.jpg
	if [ $status != 0 ]
		return $status
	end

	set args $argv
	if [ (count $args) > 0 ]
		if [ $args[1] = "-c" ] || [ $args[1] = "--copy" ] || [ $args[1] = "c" ]
			wl-copy --type image/jpeg < /tmp/selfie.jpg
			set args $args[2..-1]
		end
	end
	if [ (count $args) > 0 ]
		if [ $args[1] = "-q" ] || [ $args[1] = "--quiet" ] || [ $args[1] = "q" ]
			:
		else
			chafa /tmp/selfie.jpg
		end
	end
end

# # fish
function where
    set cmd $argv[1]

    # Always show original type output (including failures)
    type $cmd

    # Only continue if command exists
    if not command -sq $cmd
        return 1
    end

    set kind (type -t $cmd ^/dev/null)
    set details (functions --details $cmd ^/dev/null)

    if test "$kind" = function
        if test -n "$details" -a "$details" != "-" -a -f "$details"
            echo "defined in: $details"
        end

        set src (string match -r -g 'source ([^ \n]+)' -- (type $cmd ^/dev/null))
        if test -n "$src"
            echo "defined via source: $src"
        end

        set search_dirs
        if test -n "$NIXOS_CONFIG"
            set search_dirs "$NIXOS_CONFIG/home/config/fish"
        end
        set -a search_dirs $__fish_config_dir ~/.config/fish $XDG_CONFIG_HOME/fish

        set pat_func "^[ \t]*function[ \t]+"$cmd"([ \t]|\$)"
        set pat_alias "^[ \t]*alias[ \t]+"$cmd"([ \t=]|\$)"

        for d in $search_dirs
            if test -d $d
                rg -n -H --no-heading -m1 -e "$pat_func" $d ^/dev/null
                and break
                rg -n -H --no-heading -m1 -e "$pat_alias" $d ^/dev/null
                and break
            end
        end
    end

    if test "$kind" = alias
        set pat_alias "^[ \t]*alias[ \t]+"$cmd"([ \t=]|\$)"
        if test -n "$NIXOS_CONFIG"
            rg -n -H --no-heading -m1 -e "$pat_alias" "$NIXOS_CONFIG/home/config/fish" ^/dev/null
        end
        rg -n -H --no-heading -m1 -e "$pat_alias" $__fish_config_dir ~/.config/fish $XDG_CONFIG_HOME/fish ^/dev/null
    end

    if test "$kind" = file
        echo "brought in by:"
        set lines (nix-store --query --references (command -v $cmd))
        set line_count (count $lines)
        if test $line_count -gt 5
            for i in (seq 3)
                echo $lines[$i]
            end
            echo "..."
            for i in (seq (math $line_count - 1) $line_count)
                echo $lines[$i]
            end
        else
            printf '%s\n' $lines
        end
    end
end

function sr; source $NIXOS_CONFIG/home/config/fish/__main__.fish $argv; end # Fish equivalent for reloading configuration.
#

# # waydroid
function wui --wraps 'waydroid show-full-ui'; waydroid show-full-ui $argv; end # default way to open it, after initiating the session with `waydroid session start`
#

#gpg id = gpg --list-keys --with-colons | awk -F: '/uid/ && /valeratrades@gmail.com/ {getline; print $5}'

# # keyd
function rkeyd; sudo keyd reload && sudo journalctl -eu keyd $argv; end
function lkeyd --wraps 'sudo keyd -m'; sudo keyd -m $argv; end
#

# # lean
function lr
	#TODO!: inference of binary name
	lake build && printf '\n' && .lake/build/bin/$argv[1]
end
#

function loop_ffplay
	set -l file $argv[1]
	while ffplay -nodisp -autoexit -loglevel quiet "$file"
	end
end

function loop_mpv
	set -l file $argv[1]
	while mpv --no-terminal --no-video --loop-file "$file"
	end
end


function wipe
	#! wipe secondary browsers
	pkill firefox
	rm -rf ~/.mozilla

	pkill chromium
	rf ~/.config/chromium
end


function cpf
	# Force-copy file (automatically repeats part of the file path)
	# Ex:
	# cpf -t ../dst root/path/to/file     → cp -f root/path/to/file ../dst/root/path/to/file
	# cpf -f ../src root/path/to/file     → cp -f ../src/root/path/to/file root/path/to/file

	set -l target_dir_root ""
	set -l source_dir_root ""
	set -l relative_filepath ""

	set -l i 1
	while test $i -le (count $argv)
		switch $argv[$i]
			case "-t"
				set target_dir_root $argv[(math $i + 1)]
				set i (math $i + 2)
				continue
			case "-f"
				set source_dir_root $argv[(math $i + 1)]
				set i (math $i + 2)
				continue
		end

		if test -z "$relative_filepath"
			set relative_filepath $argv[$i]
		end
		set i (math $i + 1)
	end

	if test -n "$target_dir_root" -a -n "$relative_filepath"
		set src "$relative_filepath"
		set dest "$target_dir_root/$relative_filepath"
	else if test -n "$source_dir_root" -a -n "$relative_filepath"
		set src "$source_dir_root/$relative_filepath"
		set dest "$relative_filepath"
	else
		echo "Usage: cpf -t <target_dir_root> <relative_filepath>"
		echo "   or: cpf -f <source_dir_root> <relative_filepath>"
		return 1
	end

	if not test -f "$src"
		echo "Source file does not exist: $src"
		return 1
	end

	set dest_dir (dirname "$dest")
	mkdir -p "$dest_dir"
	echo "INFO: Running: cp -f $src $dest"
	cp -f "$src" "$dest"
end


function ngrok_open -d "expose sshd over ngrok; prints the guest's command to attach to this tmux session"
	ngrok tcp 22 --log=stdout > /tmp/ngrok_open.log 2>&1 &
	set -l pid $last_pid

	for i in (seq 10)
		sleep 1
		set -l url (curl -s http://localhost:4040/api/tunnels 2>/dev/null | jq -r '.tunnels[0].public_url // empty' 2>/dev/null) # api is down until ngrok boots
		if test -n "$url"
			set -l hp (string replace 'tcp://' '' $url | string split ':')
			if set -q TMUX
				echo "ssh -t -p $hp[2] v@$hp[1] tmux attach -t "(tmux display -p '#S')
			else
				echo "ssh -p $hp[2] v@$hp[1]"
			end
			return 0
		end
	end

	echo "Failed to start ngrok tunnel"
	tail -5 /tmp/ngrok_open.log
	kill $pid 2>/dev/null
	return 1
end

function ngrok_close
	pkill -x ngrok
end

function log
	set -l guess_project_name (basename (pwd))
	set -l log_file "$XDG_STATE_HOME/$guess_project_name/.log"
	echo "INFO: will be logging to $log_file"
	if not test -d (dirname $log_file)
		mkdir -p (dirname $log_file)
		echo "INFO: Created directory: $(dirname $log_file)"
	end

	#TODO: add `^| tee -a $log_file` once certain it works as-is
	#eval "$argv" ^| tee -a $log_file
	eval "$argv" > $log_file
end

function meet_cam
	# Sandboxed chromium for Meet/Zoom: hides /dev/video0 (real cam, typically held
	# by OBS) so chromium falls back to /dev/video1 (OBS Cam). Uses a dedicated
	# profile dir so it runs alongside the normal chromium session.
	set -l profile $HOME/.config/chromium-meet
	set -l url $argv[1]
	test -z "$url"; and set url "https://meet.google.com/"

	bwrap --dev-bind / / \
		--bind /dev/null /dev/video0 \
		chromium --user-data-dir=$profile $url >/dev/null 2>&1 &
	disown
end

# The green ACT led only ever lights via its `mmc0` (sd-card io) trigger — driving
# brightness directly leaves it dark whatever the gpio says — so "on" means
# flickering on io, which is the only lit state the hardware offers.
function led -a mode -d "rpi5 ACT led: (off) | on"
	switch "$mode"
		case on
			ssh rpi5-ts 'sudo sh -c "echo mmc0 >/sys/class/leds/ACT/trigger"'
		case "" off
			ssh rpi5-ts 'sudo sh -c "echo none >/sys/class/leds/ACT/trigger; echo 0 >/sys/class/leds/ACT/brightness"'
		case "*"
			echo "led [off|on]"; return 1
	end
end

function active_agents -d "count busy claude panes in the current tmux session"
	if not set -q TMUX
		echo "not in a tmux session"
		return 1
	end
	$NIXOS_CONFIG/home/config/tmux/claude_sessions.rs -c | rg -cI "^"(tmux display-message -p '#S')'\s+(active|limit)\s*$'; or echo 0
end

function vb --wraps vpn_browser; vpn_browser $argv; end
complete -c vpn_browser -f -a '(ls ~/.local/state/vpn_browser/profiles 2>/dev/null)'
