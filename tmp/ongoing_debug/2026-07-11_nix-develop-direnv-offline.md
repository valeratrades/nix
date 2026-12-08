# make `direnv allow` / `nix develop` never touch network unless cache is fully missing

## Goal
Entering an env costs no evaluation and no network unless flake.nix/flake.lock content differs from
the eval that built its cache (or the cache is absent, or `dirr` forces it).

## Tried and dropped
- **manual reload** (2026-07-11 → 2026-12-04): pinned caches across real `flake.lock` bumps; the stale
  env's v_flakes generation guard then exited, editors got no env at all.
- **all watched files, content digest, mtime rule for digest-less caches** (2026-12-04 → 2026-12-08):
  `.envrc`/direnvrc edits re-evaluated; mtime still judged pre-digest caches (a checkout or rebase of
  flake.nix with no content change re-evaluated).

## The fix
1. **`overlays/patched/default.nix`** — `nix-direnv`: stale iff sha1 of flake.nix+flake.lock differs
   from `<profile>.digest`. No digest / non-matching digest: adopt the cache iff some
   `.direnv/flake-inputs/*` (wiped on every rebuild, so only the last eval's) holds identical
   flake.nix+flake.lock — that's the flake's own source as evaluated. No mtime anywhere.
   Scratch-flake check (2026-12-08): touch, .envrc edit, missing digest, garbage digest → cached;
   content change and revert-to-older → eval.

2. **`home/config/fish/app_aliases/nix/__main__.fish`** — `nix` function wrapping
   `nix develop`: probe `print-dev-env --offline --max-jobs 0`; on success run
   `nix develop --offline`, else fall through to online. `--offline` can never
   hit the network by definition, so the worst online case is a genuinely
   missing env. (Direnv is the daily path; this only covers manual `nix develop`.)

3. **`home/config/fish/app_aliases/direnv.fish`** — `dirr` now force-reloads via
   `.direnv/bin/nix-direnv-reload` (rebuild in place, keeps gcroots) instead of
   `rm -r .direnv` (which also nukes the gcroots). This is THE manual update path
   now that auto-reload is off.

4. **`os/nixos/configuration.nix`** — `nix.settings`:
   - `tarball-ttl = 4294967295` — stop the hourly registry/tarball re-fetch.
   - `keep-outputs = true` — GC keeps the build closure of gcrooted dev shells,
     so direnv caches stay usable offline after `nix-collect-garbage`.

## Verified empirically (2026-07-11, all under `unshare -rn` = zero network)
Scratch flake pinning the repo's locked nixpkgs, real `pkgs.nix-direnv` lib +
the stdlib snippet, real `direnv`:
- **First load, no cache**: `_nix_direnv_manual_reload=0` → builds, "Renewed cache",
  `flake-profile-*.rc` created. ✅ (fresh project still works)
- **Second load, `flake.nix`/`lock`/`.envrc` touched newer, no network**:
  → "cache is out of date. use nix-direnv-reload to reload" and the **cached env
  loads** (`MARKER=odtest_v1`), rc=0. ✅ (the whole point — stale sources, still
  offline, still get the env)
- Gating glob unit-checked against `flake-profile-deadbeef.rc`: present→1, absent→0. ✅
- All four edited files parse (`nix-instantiate --parse`, `fish -n`). ✅

## Not yet done / caveats
- **Not applied to the live system** — needs a `nixos-rebuild switch` (or
  `home-manager switch`) to take effect. The stdlib and nix.conf changes only
  land after a rebuild.
- `nix develop` probe under-predicts: a shell that was `print-dev-env`'d but
  never *realized* passes the probe, then `nix develop --offline` source-builds
  its closure **offline** (observed: 217 derivs on the bootstrap-stdenv scratch
  flake). No network is touched (goal met), but it's slow. Not a normal state
  for a real project (either fully built+gcrooted, or nothing). Left as is.
- The rpi5/server hosts use their own `programs.direnv` blocks
  (`hosts/rpi5/home.nix`, `os/nixos/server-standalone.nix`) — the stdlib gate is
  only in `hm-shared`. Add the same `stdlib` there if those hosts need it.
- Related prior work: `rust-scripts-offline.md` (same "cached but wants network"
  class of bug for `cargo -Zscript`), and the gcroot patch for nix-direnv
  issue #546 already in `hm-shared/home.nix`.
