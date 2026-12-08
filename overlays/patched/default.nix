# Packages we build from patched source, on their own nixpkgs pinned here rather than in flake.lock: a
# dependency bump leaves them untouched, and everything they build from lives in this directory, which
# is all the cachix workflow watches. `nixup --patches` rewrites the pin.
final: prev:
let
  nixpkgsRev = "22b3ccd8e6a37cf59337fbe39fbd8ca46b6e9a8a";
  nixpkgsNarHash = "sha256-7+iyaCIsEvwy0xT8jgLgEOp2eM/aYP2+75wrINl4bog=";
  base = import (builtins.fetchTree { type = "github"; owner = "NixOS"; repo = "nixpkgs"; rev = nixpkgsRev; narHash = nixpkgsNarHash; }) {
    localSystem = prev.stdenv.hostPlatform.system;
  };
in
{
  patched = {
    # wtype hands out keycodes 1..N in order of first use, and Chromium reads those as physical
    # keys: pasting text with enough distinct chars sent F5/Ctrl/Alt/Power/BrowserBack into Chrome.
    wtype = base.wtype.overrideAttrs (old: {
      patches = (old.patches or [ ]) ++ [ ./wtype-safe-keycodes.patch ];
    });

    # bare `49…`/`+49…` dials gain the `000` prefix
    baresip = base.baresip.overrideAttrs (old: {
      patches = (old.patches or [ ]) ++ [ ./baresip-de-000-prefix.patch ];
    });

    # a lone matching passkey answers without its confirm dialog
    keepassxc = base.keepassxc.overrideAttrs (old: {
      patches = (old.patches or [ ]) ++ [ ./keepassxc-passkey-no-confirm.patch ];
    });

    # Without systemd, panes are plain children of the server instead of tmux-spawn-*.scope units,
    # whose broken cgroup state made shutdown ride out the full stop timeout.
    # See ongoing_debug/2026-06-05_slow-shutdown.md.
    #WAIT: https://github.com/tmux/tmux/issues/5728 — 3.8 segfaults killing the session/window choose-tree runs over; fix is only on master, back to a release once one has it
    tmux = (base.tmux.override { withSystemd = false; }).overrideAttrs {
      version = "next-3.9";
      src = base.fetchFromGitHub {
        owner = "tmux";
        repo = "tmux";
        rev = "c36f6b23c79ee28c2d437f6d53322124aabe387e";
        hash = "sha256-RZjcJu/CoqMBmTVtadWyV15eKylTAnM4pcVpcWwIBKo=";
      };
    };

    # `{nix,flake}-profile*` also matches `flake-tmp-profile.*`, deleting the tmp profile before its GC root is made.
    #WAIT: https://github.com/nix-community/nix-direnv/issues/546
    #WAIT: https://github.com/direnv/direnv/issues/1181
    # Re-evaluates only when flake.nix/flake.lock content differs from the eval that made the cache (`<profile>.digest`), or
    # on `dirr`; never on mtime, other watched files or upstream. A cache without a matching digest is adopted iff its
    # `flake-inputs/` holds a source with the current content: that's the flake itself as of its last eval (an input
    # missing either file is just not it, hence its sha1sum stderr dropped).
    # The eval-failure fallback sources the old .rc without consulting `profile_missing`, so a cache whose closure was
    # GC'd would replay a shellHook of dangling store paths. Staleness may fall back, absence must rebuild.
    # A failed load (e.g. v_flakes' generation guard) keeps no `watch_file` — not even the .rc — so the reload
    # touches .envrc, the one file direnv still watches, for open shells to pick the rebuilt cache up.
    # Force has to rebuild on its own: unchanged content never invalidates.
    nix-direnv = base.nix-direnv.overrideAttrs (old: {
      # ahead of resholve, so commands introduced here get resolved too
      preFixup = ''
        chmod u+w $out/share/nix-direnv/direnvrc
        substituteInPlace $out/share/nix-direnv/direnvrc \
          --replace-fail '{nix,flake}-profile*' '{nix-profile-,flake-profile-}*' \
          --replace-fail '_nix_direnv_force_reload=1 direnv exec "$PWD" true' '_nix_direnv_force_reload=1 direnv exec "$PWD" true
touch "$PWD/.envrc"' \
          --replace-fail '_nix build --out-link "$symlink" "$storepath"' '_nix build --out-link "$symlink" "$(readlink -f "$storepath")"' \
          --replace-fail 'if [[ $_nix_direnv_allow_fallback -eq 1 ]]; then' 'if [[ $_nix_direnv_allow_fallback -eq 1 && $profile_missing -eq 0 && $profile_rc_missing -eq 0 ]]; then' \
          --replace-fail '  local flake_inputs="''${layout_dir}/flake-inputs/"' '  local flake_inputs="''${layout_dir}/flake-inputs/"
  local digest_files=("$flake_dir/flake.nix" "$flake_dir/flake.lock")' \
          --replace-fail '  profile="''${layout_dir}/nix-profile-''${version:-unknown}$(_nix_argsum_suffix "$*")"' '  profile="''${layout_dir}/nix-profile-''${version:-unknown}$(_nix_argsum_suffix "$*")"
  local -n digest_files=watches' \
          --replace-fail '  for file in "''${watches[@]}"; do
    if [[ $file -nt $profile_rc ]]; then
      newer_files+=("$file")
    fi
  done' '  local sums= got= line= src= existing=()
  for file in "''${digest_files[@]}"; do [[ -f $file ]] && existing+=("$file"); done
  [[ ''${#existing[@]} -eq 0 ]] || while read -r line _; do sums+=$line; done < <(sha1sum -- "''${existing[@]}")
  if [[ ! -e ''${profile}.digest || $(<"''${profile}.digest") != "$sums" ]]; then
    newer_files=("''${existing[@]}")
    [[ ''${#newer_files[@]} -gt 0 ]] || newer_files=("''${profile}.digest")
    if [[ $profile_rc_missing -eq 0 && ''${#existing[@]} -gt 0 ]]; then
      for src in "$layout_dir"/flake-inputs/*/; do
        got=
        while read -r line _; do got+=$line; done < <(sha1sum -- "''${existing[@]/#*\//$src}" 2>/dev/null)
        if [[ $got == "$sums" ]]; then
          newer_files=()
          echo -n "$sums" >"''${profile}.digest"
          break
        fi
      done
    fi
  fi' \
          --replace-fail 'cache invalidated: files newer than cache:' 'cache invalidated: changed since its eval:' \
          --replace-fail 'echo "$tmp_profile_rc" >"$profile_rc"' 'echo "$tmp_profile_rc" >"$profile_rc"
        echo -n "$sums" >"''${profile}.digest"' \
          --replace-fail '|| ''${#newer_files[@]} -gt 0 ]]; then' '|| ''${#newer_files[@]} -gt 0 || -n ''${_nix_direnv_force_reload-} ]]; then'
      '' + old.preFixup;
    });

    # the D-Bus handler blocked on the chooser script, so a second dialog waited for the first to close; now each runs in parallel off an sd-event loop
    xdg-desktop-portal-termfilechooser = base.xdg-desktop-portal-termfilechooser.overrideAttrs (old: {
      patches = (old.patches or [ ]) ++ [ ./termfilechooser-concurrent.patch ];
    });

    # files open in their xdg-mime default; the chooser only shows when there is none or the caller asks for it
    xdg-desktop-portal = base.xdg-desktop-portal.overrideAttrs (old: {
      postPatch = (old.postPatch or "") + ''
        substituteInPlace src/open-uri.c --replace-fail 'if (g_strv_contains (skipped_schemes, scheme) ||' 'if (TRUE || g_strv_contains (skipped_schemes, scheme) ||'
      '';
    });

    # canvas npm package doesn't build with nodejs v24's V8 API changes
    excalidraw_export = base.excalidraw_export.override { buildNpmPackage = base.buildNpmPackage.override { nodejs = base.nodejs_22; }; };

    # a 10+ min C++ build, hence the cachix workflow.
    # valeratrades/nixd@schema-directive reads a `#:schema <module>` first line and types that file
    # against the module's options. Drop once upstream has it; RFC at nix-community/nixd#889.
    nixd = base.callPackage (base.fetchFromGitHub {
      owner = "valeratrades";
      repo = "nixd";
      rev = "28852c6a11b1b1a7cbb0d109350cc3dc356b54c3"; # branch schema-directive-full: nix-community/nixd#917 + diagnostics
      hash = "sha256-ixSsMERh8uVftoZ7l6cv9dfRz03lUZlfbVPUTKxXjI0=";
    }) {
      # the versions nixd's own flake builds against
      nixComponents = base.nixVersions.nixComponents_2_34;
      llvmPackages = base.llvmPackages_21;
    };
  };
}
