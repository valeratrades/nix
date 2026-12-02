{ pkgs, ... }: {
  # a file chooser's nvim outlives its window inside this cgroup and ignores SIGTERM, holding shutdown 15s
  systemd.user.services.xdg-desktop-portal-termfilechooser = {
    serviceConfig.KillMode = "mixed";
    enableDefaultPath = false; # else the drop-in pins PATH to coreutils, termfilechooser.sh exits 127 on alacritty
  };
  systemd.user.services.xdg-desktop-portal.serviceConfig.ExecStart = [ "" "${pkgs.patched.xdg-desktop-portal}/libexec/xdg-desktop-portal" ]; # see overlays/patched
  xdg.portal = {
    enable = true;
    extraPortals = with pkgs; [
      xdg-desktop-portal
      xdg-desktop-portal-wlr
      xdg-desktop-portal-gtk
      #xdg-desktop-portal-gnome #dbg: may be bringning in `webkitgtk`
      xdg-desktop-portal-shana
      lxqt.xdg-desktop-portal-lxqt
      patched.xdg-desktop-portal-termfilechooser # see overlays/patched
    ];
    wlr = {
      enable = true;
      settings.screencast = {
        chooser_type = "simple"; # default chain skips slurp whenever the client also accepts windows (xdpw >=0.8)
        chooser_cmd = "${pkgs.slurp}/bin/slurp -f 'Monitor: %o' -or";
      };
    };
  };
}
