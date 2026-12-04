# make `direnv allow` / `nix develop` never touch network unless cache is fully missing

## Goal
Entering an env whose inputs did not change costs nothing: no re-evaluation, no network.
Network only when the env has no local cache at all, or its watched files' content changed.

## Tried and dropped: manual reload (2026-07-11 → 2026-12-04)
`_nix_direnv_manual_reload=1` pinned any existing cache even after a real `flake.lock` bump. The stale
env's v_flakes generation guard then exited, leaving editors (tinymist) with no env at all: a
misleading "package version does not exist" instead of a reload prompt. The real complaint was
mtime invalidation (checkouts, rebases, `touch` all re-evaluated), not invalidation itself.

## The fix
1. **`overlays/patched/default.nix`** — `nix-direnv`: staleness is the sha1 of each watched file
   against `<profile>.digest`, written next to the .rc on every rebuild. Unchanged content: cache hit
   (~0.3s on a scratch flake). Also kept: the eval-failure fallback refuses a GC'd cache (absence
   must rebuild); force reload rebuilds on its own.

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
