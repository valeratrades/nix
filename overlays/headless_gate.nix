# Caps headless browsers machine-wide: each `chromium` / `google-chrome-stable` launch with `--headless*` takes a slot first (home/scripts/headless_gate.sh).
# overrideAttrs, not a symlinkJoin: `.override` must survive (electron builds from `chromium.override`, hosts/hm-shared/home.nix sets the daily Chrome's flags through it)
final: prev:
let
  gate = prev.writeText "headless-gate" (builtins.replaceStrings [ "@max@" "@flock@" "@tmux@" "@ps@" ] [
    "5"
    "${prev.util-linux}/bin/flock"
    "${prev.tmux}/bin/tmux"
    "${prev.procps}/bin/ps"
  ] (builtins.readFile ../home/scripts/headless_gate.sh));
in
{
  chromium = prev.chromium.overrideAttrs (old: {
    buildCommand = old.buildCommand + ''
      wrapProgram $out/bin/chromium --run ". ${gate}"
    '';
  });
  google-chrome = prev.google-chrome.overrideAttrs (old: {
    postFixup = (old.postFixup or "") + ''
      wrapProgram $out/bin/google-chrome-stable --run ". ${gate}"
    '';
  });
}
