# up/down walk this session's own commands; shift-/ctrl-up/down walk fish's global history
set -g __local_history # newest first
set -g __local_history_pos 0

function __local_history_record --on-event fish_postexec
    set -g __local_history_pos 0
    set -e __local_history_shown
    test -n "$fish_private_mode"; and return
    string match -qr '^(\s|$)' -- $argv[1]; and return # fish keeps space-prefixed commands out of its history too
    set -l i (contains -i -- $argv[1] $__local_history); and set -e __local_history[$i]
    set -g __local_history $argv[1] $__local_history
end

function __local_history_reset --on-event fish_cancel
    set -g __local_history_pos 0
    set -e __local_history_shown
end

function __local_history_step -a dir # dir: 1 older, -1 newer
    if commandline --paging-mode # fish's own up/down enter the shown pager (down: first, up: last) and walk its columns
        if test $dir -eq 1
            commandline -f up-line
        else
            commandline -f down-line
        end
        return
    end
    set -l cur (commandline | string collect)
    if not set -q __local_history_shown; or test "$cur" != "$__local_history_shown"
        set -g __local_history_query $cur
        set -g __local_history_shown $cur
        set -g __local_history_pos 0
    end
    if test $__local_history_pos -eq 0
        if test $dir -eq 1; and test (commandline --line) -gt 1
            commandline -f up-line; return
        else if test $dir -eq -1; and test (commandline --line) -lt (count (commandline))
            commandline -f down-line; return
        end
    end
    set -l i (math $__local_history_pos + $dir)
    while test $i -ge 1 -a $i -le (count $__local_history)
        if test -z "$__local_history_query"; or string replace -q -- $__local_history_query '' $__local_history[$i]
            set -g __local_history_pos $i
            set -g __local_history_shown $__local_history[$i]
            commandline -r -- $__local_history[$i]
            return
        end
        set i (math $i + $dir)
    end
    test $dir -eq 1; and return
    set -g __local_history_pos 0
    set -g __local_history_shown $__local_history_query
    commandline -r -- $__local_history_query
end

bind up '__local_history_step 1'
bind down '__local_history_step -1'
bind shift-up up-or-search
bind shift-down down-or-search
bind ctrl-up up-or-search
bind ctrl-down down-or-search
