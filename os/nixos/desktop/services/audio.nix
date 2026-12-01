{ pkgs, lib, user, ... }:
let
  # Max SPL (dB) each headphone model produces at 0 dBFS, full hardware volume — a
  # measured hardware constant (manufacturer spec / Reference Audio Analyzer), not a
  # user preference. Keyed by PipeWire node.description.
  calibration = {
    "WH-1000XM4" = 117;
  };
  limiters = user.sound.device_limiters or { };

  ln10 = 2.302585092994046;
  # exp(x) via Taylor series (term_n = term_{n-1}*x/n); 40 terms is far more than
  # enough for the |x| <= ~7 our dB range produces. Nix has no pow/exp natively.
  exp = x:
    (lib.foldl' (a: n: let t = a.t * x / n; in { t = t; s = a.s + t; })
      { t = 1.0; s = 1.0; } (lib.range 1 40)).s;
  dbToGain = db: exp (db / 20.0 * ln10); # linear gain of a dBFS value: 10^(dB/20)

  # IEC 61672 A-weighting: analog poles through the bilinear transform, 0 dB at 1 kHz; biquad sections per rate
  weighting = builtins.fromJSON (builtins.readFile ./headphone-weighting.json);

  # RMS threshold in dBFS: calibration is a full-scale sine, whose RMS is -3 dBFS
  threshold = desc: limit:
    let maxSpl = calibration.${desc} or (throw
      "no headphone calibration for '${desc}' — add its max-SPL-at-0dBFS to the `calibration` set in os/nixos/desktop/services/audio.nix");
    in
    assert lib.assertMsg (limit <= maxSpl)
      "sound.device_limiters: ${desc} ceiling ${toString limit} dB exceeds its ${toString maxSpl} dB physical max — no limiting would apply";
    dbToGain (limit - maxSpl - 3);

  # Runs inside the device sink's own audioconvert, before its volume, so the volume slider only ever lowers the capped signal.
  graph = desc: limit: {
    nodes = lib.concatMap (channel: [
      { type = "builtin"; name = "in_${channel}"; label = "copy"; }
    ] ++ lib.genList (stage: {
      type = "builtin";
      name = "a_${channel}_${toString stage}";
      label = "bq_raw";
      config.coefficients = map (rate: builtins.elemAt rate stage) weighting;
    }) 3) [ "L" "R" ] ++ [{
      type = "ladspa";
      name = "cap";
      plugin = "lsp-plugins-ladspa"; # filter-graphs inside audioconvert only load from LADSPA_PATH
      label = "http://lsp-plug.in/plugins/ladspa/sc_compressor_stereo";
      control = {
        "Sidechain type" = 2; # external: the A-weighted copy
        "Sidechain mode" = 1; # RMS
        "Sidechain source" = 5; # max of both ears
        "Sidechain reactivity (ms)" = 125; # SPL meter "fast" time weighting
        "Sidechain lookahead (ms)" = 10;
        "Attack threshold (G)" = threshold desc limit;
        "Attack time (ms)" = 5;
        "Release threshold (G)" = 0;
        "Release time (ms)" = 100;
        "Ratio" = 100;
        "Knee (G)" = 1;
        "Makeup gain (G)" = 1;
      };
    }];
    links = lib.concatMap (channel: let side = if channel == "L" then "Left" else "Right"; in [
      { output = "in_${channel}:Out"; input = "cap:Input ${channel}"; }
      { output = "in_${channel}:Out"; input = "a_${channel}_0:In"; }
      { output = "a_${channel}_0:Out"; input = "a_${channel}_1:In"; }
      { output = "a_${channel}_1:Out"; input = "a_${channel}_2:In"; }
      { output = "a_${channel}_2:Out"; input = "cap:Sidechain input ${side}"; }
    ]) [ "L" "R" ];
    inputs = [ "in_L:In" "in_R:In" ];
    outputs = [ "cap:Output L" "cap:Output R" ];
  };

  # The sink starts at max-volume 0; it is only opened once its Props show the cap loaded, since a graph that fails to load would pass audio uncapped.
  script = ''
    local cutils = require ("common-utils")
    local log = Log.open_topic ("s-headphone-safety")

    SimpleEventHook {
      name = "headphone-safety/open-when-capped",
      interests = {
        EventInterest { Constraint { "event.type", "=", "node-params-changed" }, Constraint { "event.subject.param-id", "=", "Props" } },
      },
      execute = function (event)
        local node = event:get_subject ()
        if node.properties ["headphone.safety"] ~= "true" then return end
        local capped, max_volume = false, nil
        for p in node:iterate_params ("Props") do
          local props = cutils.parseParam (p, "Props")
          if props and props.params then
            for i = 1, #props.params, 2 do
              if props.params [i] == "cap:Attack threshold (G)" then capped = true end
              if props.params [i] == "channelmix.max-volume" then max_volume = props.params [i + 1] end
            end
          end
        end
        local wanted = capped and 1.0 or 0.0
        if max_volume == wanted then return end
        if not capped then log:warning (node, "hearing cap missing from the sink's Props; keeping it silent") end
        node:set_params ("Props", Pod.Object { "Spa:Pod:Object:Param:Props", "Props",
          params = Pod.Struct { "channelmix.max-volume", Pod.Float (wanted) } })
      end
    }:register ()
  '';

  # The limiter's calibration is at full hardware volume, so the headset's own level is pinned there.
  # The headset keeps it, so the phone starts from it too.
  pinHwVolume = pkgs.writeShellApplication {
    name = "pin-headphone-hw-volume";
    runtimeInputs = [ pkgs.systemd pkgs.glib pkgs.gnugrep pkgs.coreutils ];
    text = ''
      pin() {
        dev=$(busctl get-property org.bluez "$1" org.bluez.MediaTransport1 Device | cut -d'"' -f2)
        alias=$(busctl get-property org.bluez "$dev" org.bluez.Device1 Alias | cut -d'"' -f2)
        case "$alias" in
          ${lib.concatMapStringsSep "|" (d: ''"${d}"'') (lib.attrNames limiters)})
            busctl set-property org.bluez "$1" org.bluez.MediaTransport1 Volume q 127
            echo "pinned $alias ($1) to 127" ;;
        esac
      }
      # a fresh transport takes writes only once AVRCP is up, which its first Volume report (the headset's stored level) marks; later reports are its own buttons
      declare -A fresh
      stdbuf -oL gdbus monitor --system --dest org.bluez | while read -r line; do
        case "$line" in
          "The name org.bluez is owned by"*) # subscribed by now, so a transport added meanwhile isn't missed
            for t in $(busctl --list tree org.bluez | grep -E '/fd[0-9]+$'); do pin "$t"; done ;;
          *InterfacesAdded*MediaTransport1*)
            t=${"$"}{line#*objectpath \'}; t=${"$"}{t%%\'*}; fresh[$t]=1 ;;
          *MediaTransport1*Volume*)
            t=${"$"}{line%%:*}
            if [[ -n ${"$"}{fresh[$t]:-} ]]; then unset "fresh[$t]"; pin "$t"; fi ;;
        esac
      done
    '';
  };
in
{
  services.pipewire = {
    enable = true;
    alsa = {
      enable = true;
      support32Bit = true;
    };
    pulse.enable = true;
    jack.enable = true;
    wireplumber.enable = true;
    # bluez sinks, and so their audioconvert, live in the WirePlumber process
    wireplumber.extraLadspaPackages = [ pkgs.lsp-plugins ];
    # sway runs Xwayland with `-terminate`; when it exits, x11-bell's IO-error handler segfaults pipewire (1.6.9)
    extraConfig.pipewire."10-no-x11-bell"."context.properties"."module.x11.bell" = false;
    wireplumber.extraScripts = lib.mkIf (limiters != { }) { "headphone-safety.lua" = script; };
    wireplumber.extraConfig."50-headphone-safety" = lib.mkIf (limiters != { }) {
      "wireplumber.components" = [{ name = "headphone-safety.lua"; type = "script/lua"; provides = "custom.headphone-safety"; }];
      "wireplumber.profiles".main."custom.headphone-safety" = "required";
      "monitor.bluez.rules" = lib.concatLists (lib.mapAttrsToList (desc: limit: [
        {
          matches = [{ "device.description" = desc; }];
          # software volume: pipewire never overwrites the pinned hardware level
          actions.update-props."bluez5.hw-volume" = [ ];
        }
        {
          matches = [{ "node.description" = desc; "node.name" = "~bluez_output.*"; }]; # every output profile, A2DP and HFP alike
          actions.update-props = {
            "audioconvert.filter-graph.0" = graph desc limit;
            "audioconvert.filter-graph.disable" = true; # no client may swap the cap out at runtime
            "channelmix.max-volume" = 0;
            "headphone.safety" = true;
          };
        }
      ]) limiters);
    };
  };

  systemd.user.services.pin-headphone-hw-volume = lib.mkIf (limiters != { }) {
    wantedBy = [ "default.target" ];
    serviceConfig = { ExecStart = lib.getExe pinHwVolume; Restart = "on-failure"; };
  };

  # Chromium's audio service never reconnects to a restarted pulse server; killed, it respawns on the new one. `-`: no Chromium running is fine.
  systemd.user.services.pipewire-pulse.serviceConfig.ExecStartPost = "-${pkgs.procps}/bin/pkill -f utility-sub-type=audio.mojom.AudioService";
}
