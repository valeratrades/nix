{ ... }:
{
  services.earlyoom = {
    enable = true;
    # Kill when available memory + swap falls below 5%
    freeMemThreshold = 5;
    freeSwapThreshold = 5;
    # Send SIGTERM first, then SIGKILL after 10s
    enableNotifications = true;
    extraArgs = [
      "--avoid" "^(\\.claude-unwrapp|fish|nvim|tmux: server|sway|Xwayland)$" # a dead shell closes its tmux window; among the avoided, the biggest (a bloated claude) still goes first
      "--prefer" "^(rustc|cc1|cc1plus|ld|ld\\.mold|rust-analyzer|tree-sitter)$"
    ];
  };
}
