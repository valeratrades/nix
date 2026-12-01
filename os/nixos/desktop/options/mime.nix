{ config, lib, pkgs, ... }:
{
  xdg = {
    mime = {
      enable = true;
      defaultApplications = {
        "application/pdf" = "org.pwmt.zathura.desktop";
        "text/markdown" = "nvim_alacritty.desktop";
        "text/plain" = "nvim_alacritty.desktop";
        "inode/directory" = "nvim_alacritty.desktop"; # vscodium claims both in its .desktop
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" = "libreoffice-calc.desktop";
      };
    };
  };

  # GTK_USE_PORTAL sends opens through the portal, which asks until an app was picked `threshold` times; "" is the host app id
  systemd.user.services.portal-trust-mime-defaults = {
    wantedBy = [ "graphical-session.target" ];
    partOf = [ "graphical-session.target" ];
    serviceConfig.Type = "oneshot";
    script = lib.concatStrings (lib.mapAttrsToList (mime: app: ''
      ${pkgs.glib.bin}/bin/gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
        --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore.SetPermission \
        desktop-used-apps true ${lib.escapeShellArg mime} "" "['${lib.removeSuffix ".desktop" app}', '0', '0']"
    '') config.xdg.mime.defaultApplications);
  };
}
