# LearnHarness: agent harness for learning (github.com/amosblomqvist/learnharness), official Linux AppImage.
final: prev:
let
  pname = "learnharness";
  version = "0.9.0";
  src = prev.fetchurl {
    url = "https://github.com/amosblomqvist/learnharness/releases/download/v${version}/LearnHarness-${version}-x86_64.AppImage"; # sha512 from the release's latest-linux.yml
    hash = "sha512-0IyjaMvUddMx08uKPYu+BmS9HsNtKfR31Ia7r++7HrXX+R3HPNsARwQ0AfgcLguGsmI4kHFJAyPpIdr2lfGSIQ==";
  };
  contents = prev.appimageTools.extract { inherit pname version src; };
in {
  learnharness = prev.appimageTools.wrapType2 {
    inherit pname version src;
    extraBwrapArgs = [ "--unsetenv" "ANTHROPIC_API_KEY" ]; # credentials.fish exports it session-wide; it outranks the claude.ai login of the Claude Code provider
    extraInstallCommands = ''
      install -Dm444 ${contents}/learnharness.desktop $out/share/applications/learnharness.desktop
      substituteInPlace $out/share/applications/learnharness.desktop --replace-fail 'Exec=AppRun' 'Exec=learnharness'
      install -Dm444 ${contents}/learnharness.png $out/share/icons/hicolor/512x512/apps/learnharness.png
    '';
  };
}
