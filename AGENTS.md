# Junk Collector development

Read [architecture](docs/architecture.md) before changing a subsystem.

## Invariants

- Keep the layering: domain/core code has no HTTP, filesystem, database, GUI or
  device dependencies; application services own policy; adapters own mechanisms;
  HTTP handlers call application services, not the Store.
- Never lose user data. Preserve exact originals, physical inventory facts,
  manual metadata/artwork choices, accepted provider sources, recorded evidence
  and unknown module data. Changing a stored format needs a conversion or a clear
  refusal before writing — never a silent reset. Identical repeated lookups do
  not need to be kept forever.
- Keep integrity hashes, structural checks, provisional metadata, MusicBrainz
  identity and catalog/AccurateRip verification as separate claims. Never claim
  more coverage than was computed.
- Public vs private access comes from the listener, never source IP or forwarded
  headers. Roles are enforced regardless of exposure.
- Browsing, polling and job admission must not hash or read full payloads; do
  byte validation in cancellable background work.
- Shared parsing and audio algorithms belong in narrow `junk-libs` crates (or
  `crates/junk-libs-pcm`), not in application crates. Check other consumers when
  changing them.
- Don't ship a mock that looks like a working feature.
- Before a stable release, interfaces and storage formats may change together
  without compatibility shims, as long as existing data is preserved.

## Reviews and tests

Aim for good, not perfect. Judge every review finding, however severe it
sounds, by how likely it is that a real user runs into it.

- Fix plausible problems: ones a user can reach through normal use, real files
  and devices, a slow or failing provider, or one crash or restart at any point.
  Anything reachable from the public listener is plausible if a deliberate
  attacker could trigger it.
- Report implausible problems but don't fix them: states the code can't reach,
  timing nobody can reproduce, a second failure during recovery from the first.
  List each with "not fixed: no realistic way for a user to hit this" and one
  line on why.
- Test what would break the app if it stopped working: stored data, the
  invariants above, API contracts and the features users rely on. Don't write
  tests for behavior nothing depends on or for defects that can't be triggered.

## Build and test

```sh
npm --prefix web ci && npm --prefix web run build   # rebuild embedded web assets
cargo build -p collector-server
python3 scripts/check_architecture.py               # layering + doc links
python3 scripts/api_contract.py                     # OpenAPI + web types drift
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                              # needs flac and ffmpeg; see testing
python3 -m unittest discover -s scripts -p 'test_*.py'
npm --prefix web run format:check
npm --prefix web run lint
npm --prefix web run check
npm --prefix web run test:models
cargo build -p collector-server -p collector-media && npm --prefix web test -- smoke <affected-journeys>
```

`web/dist/` is generated (not committed); run `npm --prefix web run build` before
building `collector-server` on a fresh checkout or after changing web assets.
Before pushing any UI, label, or route change, rebuild `web/dist` and the server and run the affected Playwright browser journeys locally (`npm --prefix web test -- <journey...>`; list names with `-- --list`) so DOM/ARIA/focus regressions are caught before CI.
After changing an API route or DTO run `python3 scripts/api_contract.py --write`.
For UI changes, check the real screen, not only text assertions. Test behavior,
not incidental wording or layout. See [testing](docs/testing.md).

## Docs

Use generic host names, placeholder paths and example domains. Don't write dates,
ticket codes or delivery logs into docs; Git keeps history.
