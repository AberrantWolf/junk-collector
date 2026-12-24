# Testing and releases

## Checks

CI (`.github/workflows/check.yml`) runs these on every push to `main` and every pull
request. Run the relevant ones locally before pushing:

```sh
python3 scripts/check_architecture.py                       # crate layering, doc links, shell type-ids
python3 -B -m unittest discover -s scripts -p 'test_*.py'   # helper script tests
npm --prefix web ci
npm --prefix web run format:check                           # Biome formatting
npm --prefix web run lint                                   # Biome lint
npm --prefix web run check                                  # TypeScript
npm --prefix web run test:models                            # screen rules in plain Node, no browser
npm --prefix web run build                                  # build embedded web assets (generated, not committed)
python3 scripts/api_contract.py                             # OpenAPI + generated TypeScript contract
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`web/dist/` is generated and not tracked in Git. Always run `npm --prefix web run build`
before `cargo build -p collector-server` (and after any web source change).

## Model tests

Rules a screen uses to decide what to show or send live in plain `web/src/*.ts`
modules and are tested in Node, with no browser and no server:

```sh
npm --prefix web run test:models                  # all of them
npm --prefix web run test:models -- queue         # only those whose file name contains "queue"
npm --prefix web run test:models:watch            # rerun on save
```

`test:models` finds them by file name: every file directly in `web/tests/` whose
name ends in `-model.mjs` (the rule lives in `web/tests/support/model-tests.mjs`).
To add one, create a file with that ending; no list needs editing. Each runs in
its own process, and the run fails if any test fails or none are found. Don't use
that ending for anything else in `web/tests/`, and don't list model tests in
`journeys.json` (the journey runner refuses them).

A test can load its module through `web/tests/support/load-source.mjs`, which
refuses a module that pulls in React, a `.tsx` component or `src/runtime.ts`. When a
rule lives inside a component, move it into a `.ts` module and test it there. A
browser journey then needs only one case showing the screen uses the rule.

Some Rust and browser tests call real command-line tools: `ffmpeg` (for on-demand
audio conversion) and `flac` / `metaflac` (for test fixtures and tag checks).
Install them once:

```sh
brew install flac ffmpeg                  # macOS
sudo apt-get install -y flac ffmpeg       # Debian or Ubuntu
```

Some Rust tests run real `flac` and `ffmpeg`. They find them on `PATH`, so a plain
`cargo test --workspace` runs them wherever the tools are installed. To use a
particular copy, set `COLLECTOR_TEST_FLAC` or `COLLECTOR_TEST_FFMPEG` to its path.

When a tool is missing, what happens depends on `CI`:

- With `CI` set (CI sets it), the test fails, so CI can't pass without the tools.
- Without it, the test skips the part that needs the tool and prints
  `SKIPPED: <test> needs flac, ...` in the `cargo test` output. The test still
  reports `ok`, so look for those lines; a run that prints none ran everything.

Every Rust test that runs a real encoder finds it through one shared file,
[`test-support/encoders.rs`](../test-support/encoders.rs). Each crate's tests
include it with `#[path]`. A new test that needs a real tool should use it too,
and must not return early on its own when the tool is missing.

Documentation-only changes need only the architecture check (it validates relative
links in `README.md`, `AGENTS.md` and `docs/`).

## Browser tests

Install the Playwright browser once per dependency update (add `--with-deps` on Linux
CI). PDF, media and the broad integration journey use real Google Chrome, so install it
too where you run those.

```sh
npm --prefix web exec -- playwright install chromium chrome
npm --prefix web run build
cargo build --locked -p collector-server -p collector-media

npm --prefix web run test:smoke          # short end-to-end check against a real server
npm --prefix web test -- browse          # one or more named journeys
npm --prefix web test                    # every journey, several at a time (what CI runs)
npm --prefix web run test:scale          # optional 3,000-entry workload
node web/tests/harness-check.mjs         # harness process/teardown checks, no browser
```

Journey names are listed in `web/tests/journeys.json`; `node web/tests/run-suite.mjs
--list` prints the ones `npm test` would run. An entry is either a script name
or `{"script", "env", "timeout", "suite"}`: `env` picks one scenario inside a longer
script (for example `auto-grouping` runs only the automatic album grouping part of
`intake-review.mjs`), and `"suite": false` leaves it out of a plain `npm test`.

Journeys run side by side, half as many at once as the machine has cores; set
`COLLECTOR_TEST_JOBS=1` to run them one after another. Each journey has its own
server, ports, data directory and browser. Output from each journey is printed
in one piece when it ends. The journeys that measure timing or play real audio
(`cd-library`, `local-playback`, `library-paging`, `remote-media`, `scale`) run
afterwards, one at a time.

When you change a screen, run its
journey and look at the result on desktop and mobile widths; set
`COLLECTOR_SCREENSHOTS=/absolute/dir` to save smoke-test screenshots. Do not add tests
that only assert copy text.

Useful environment variables:

| Variable | Effect |
|---|---|
| `COLLECTOR_SERVER_BINARY`, `COLLECTOR_MEDIA_BINARY` | Executables under test (default `target/debug/…`). |
| `COLLECTOR_TEST_BROWSER=chrome` | Use real Chrome for every journey. |
| `CHROME_PATH` | Chrome executable location. |
| `COLLECTOR_TEST_FFMPEG`, `COLLECTOR_METAFLAC` | FFmpeg and `metaflac` executables for audio journeys. |
| `COLLECTOR_TEST_JOBS` | How many journeys run at once (default: half the CPU cores). |
| `JUNK_COLLECTOR_TEST_RECOVERY_INTERVAL_MS` | Debug builds only: how often the server's recovery, automatic grouping and metadata upkeep pass runs (50–5000, default 5000). `intake-review.mjs` sets 500; other journeys keep the real interval. |
| `COLLECTOR_TEST_ORIGIN`, `COLLECTOR_TEST_PASSWORD` | Run the smoke test against an existing disposable server. Never point it at a real installation; it modifies data. |

Each journey starts its own temporary server and data directory. The runner continues
after a failure and exits non-zero if any journey failed. Some offline provider
fixtures rely on debug-only hooks that release builds never enable.

When a journey reads server data directly, use `readCatalog(url)` or `readEntry(id)`
from `web/tests/support/catalog-reads.mjs` (every test page has them), not a bare
`fetch(...).json()`. While all of the server's read connections are in use, it
answers a read with `503 catalog_busy`, and the app tries again. The helpers do the
same, and stop with the server's answer on any other error. Inside `expect.poll`,
pass `{busyAsNull:true}` so a busy answer keeps the poll waiting, and read the result
with `?.`.

[Faster testing](plans/faster-testing.md) plans moving screen decision rules into
plain Node tests and letting one journey scenario run alone.

On macOS, browser tests refuse to start inside the Codex `seatbelt` sandbox (Chrome
aborts there); run them from a normal terminal.

## CD capture helper

```sh
cargo test --locked -p collector-cd-identity
cargo build --release --locked -p collector-cd-identity
python3 -B scripts/test_rip_cd.py
COLLECTOR_CD_IDENTITY="$PWD/target/release/collector-cd-identity" python3 -B scripts/test_cd_naming.py
```

These use fake redumper and HTTP inputs; they never open a drive or contact MusicBrainz.

## Faster local runs

Debug builds optimize third-party crates (`[profile.dev.package."*"]` in
`Cargo.toml`), including the bundled SQLite. Workspace crates stay unoptimized.
The first build after cleaning `target/` takes longer; later builds don't.

## Disk usage

Debug and test builds use line-table debug info and no incremental compilation to keep
`target/` small. Set `CARGO_PROFILE_DEV_DEBUG=2` (or `CARGO_PROFILE_TEST_DEBUG=2`) when
you need full debugger symbols. To reclaim space:

```sh
cargo clean --profile dev
```

This clears `target/debug` and keeps `target/release`.

## Releases

Every push to `main` that passes the Checks workflow becomes the next beta
automatically (`.github/workflows/beta-release.yml`). Each run looks at the current
tip of `main`, whichever Checks run started it, and releases it only if Checks
passed on that commit; otherwise that commit's own Checks run releases it later.

1. `scripts/beta_release.py plan` picks the version: one past the newest
   `vX.Y.Z-beta.N` tag for the workspace's `X.Y.Z`, or the workspace version itself
   when it was raised by hand and isn't tagged yet. It never reuses a tag.
2. It releases nothing, and says why in the log, when Checks haven't passed on the
   tip yet, when the tip is a `Prepare v…` version commit or already tagged, when
   its message contains `[skip release]`, or when only files that don't ship
   changed since the previous beta (`docs/`, top-level `*.md`, `.github/` apart
   from the release workflows, `scripts/test_*.py`, `crates/*/tests/`,
   `web/tests/`, `test-support/` and `.claude/`).
3. Otherwise it commits `Prepare vVERSION` to `main` (only the version lines of
   `Cargo.toml` and `Cargo.lock` change; GitHub signs the commit), tags it, and
   publishes a prerelease with generated notes.
4. It then runs `.github/workflows/container-images.yml` for the new tag. The full
   checks are not repeated, since they just passed on the same code; the tag must
   still match the workspace version. Image builds for consecutive betas may
   overlap; only the newest prerelease moves `preview`.

Each beta adds a commit to `main` on GitHub, so pull before pushing again.

Publishing a GitHub release by hand runs `.github/workflows/container-release.yml`,
which runs the full checks and then the same `container-images.yml`:

1. The tag must match the workspace version.
2. Images are built natively on amd64 and arm64 runners and each is checked with
   `scripts/check_container.py IMAGE --smoke` (Compose setup, health, sign-in, mounts,
   shutdown) and `scripts/check_media_container.py`.
3. Those per-architecture images are pushed by digest and combined into
   `ghcr.io/aberrantwolf/junk-collector:<version>`, also tagged `preview` for a
   prerelease or `latest` for a stable release. The pushed images are the ones that
   passed the smoke checks; nothing is rebuilt after testing.
4. `junk-collector-container.tar.gz` (deploy/container, deploy/proton-bridge and the
   Proton/update helper scripts) is attached to the release, with `.env.example`
   pinning `COLLECTOR_IMAGE` to the version tag.

Stable releases stay manual. To release by hand (stable, or a beta you want to
control): push a commit titled `Prepare vVERSION` that sets the workspace version
(the automatic workflow skips such commits), make sure `main` passes CI, then
publish the GitHub release for tag `vVERSION`, marked as a prerelease for preview
builds. After a stable `X.Y.Z` release, automatic betas pause until the workspace
version is set to the next `-beta.N` by hand.

To keep one push from being released, put `[skip release]` in its commit message;
the next released beta still includes it. To pause automatic betas, disable the
Beta release workflow in the Actions tab. To run one by hand, start it from the
Actions tab; like every run, it releases the tip of `main` only if Checks passed
on it.

### Rust toolchain

`rust-toolchain.toml` pins the toolchain used for development and releases; the
Dockerfile's `rust:` builder image must use the same version. To move to a newer
stable Rust, update both together and fix any new Clippy lints rather than silencing
them. The pin is the tested version, not a promised minimum.
