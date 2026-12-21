{ pkgs, ... }:
let port = 8090;
in {
  # phone <-> laptop file transfer: `qrcp send <file>` / `qrcp receive`, phone scans the terminal QR, no app on it
  environment.systemPackages = [
    (pkgs.writeShellScriptBin "qrcp" ''
      iface=$(${pkgs.iproute2}/bin/ip -o route get 1.1.1.1 | ${pkgs.gawk}/bin/awk '{for(i=1;i<NF;i++) if($i=="dev") print $(i+1)}') # the uplink, which is also where a tethering phone sits
      exec ${pkgs.qrcp}/bin/qrcp -i "$iface" -p ${toString port} "$@"
    '')
  ];
  networking.firewall.allowedTCPPorts = [ port ];
}
