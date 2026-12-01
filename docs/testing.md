# Testing and releases

## Checks

CI (`.github/workflows/check.yml`) runs these on every push to `main` and every pull
request. Run the relevant ones locally before pushing:

```sh
python3 scripts/check_architecture.py                       # crate layering, doc links, fixture digests
python3 -B -m unittest discover -s scripts -p 'test_*.py'   # helper script tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
npm --prefix web ci
npm --prefix web run check                                  # TypeScript
npm --prefix web run test:models                            # screen rules in plain Node, no browser
npm --prefix web run build && git diff --exit-code -- web/dist
```

The server embeds `web/dist`, so commit the rebuilt assets with any web change.
`web/build.mjs` records a fingerprint of `web/src` (and the build scripts) in
`web/dist/source-digest`. Building `collector-server` recomputes it: if `web/src`
changed and `web/node_modules` is installed, the build rebuilds `web/dist` itself
(well under a second); otherwise it stops with the command to run. So a server
built from a checkout always serves the screens in that checkout. Set
`COLLECTOR_SKIP_WEB_BUILD=1` to get the refusal instead of the automatic rebuild.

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

The music preparation tests call real command-line encoders: `opusenc` (from the
`opus-tools` package), `flac` and `ffmpeg`. Install them once:

```sh
brew install opus-tools flac ffmpeg                  # macOS
sudo apt-get install -y opus-tools flac ffmpeg       # Debian or Ubuntu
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
(`opus-preparation`, `local-playback`, `fx04`, `remote-media`, `scale`) run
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
| `COLLECTOR_OPUS`, `COLLECTOR_FLAC` | Encoders for the preparation journeys. |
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

On macOS each durable write the store makes is a full flush to the physical disk,
and most of the store and browser tests' time goes to waiting on those flushes.
Point their scratch folders at memory instead:

```sh
TMPDIR="$(scripts/test-tmpdir.sh)" cargo test --workspace
TMPDIR="$(scripts/test-tmpdir.sh)" npm --prefix web test
```

The script creates a RAM disk once on macOS (it lasts until a restart, or
`diskutil eject JunkCollectorTests`) and uses `/dev/shm` on Linux. It changes where
test data is written, not what the code does. `collector-store`'s `archive.rs`
tests took about 290 s on an SSD and about 70 s this way. Crash-recovery tests
stop the process; they don't simulate power loss, so they don't depend on the
flushes reaching the disk.

Debug builds also optimize third-party crates (`[profile.dev.package."*"]` in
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

Publishing a GitHub release runs `.github/workflows/container-release.yml`:

1. The full check workflow above runs first.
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

To release: bump the workspace version, make sure `main` passes CI, tag `vVERSION`,
and publish the GitHub release (mark it as a prerelease for preview builds).

### Rust toolchain

`rust-toolchain.toml` pins the toolchain used for development and releases; the
Dockerfile's `rust:` builder image must use the same version. To move to a newer
stable Rust, update both together and fix any new Clippy lints rather than silencing
them. The pin is the tested version, not a promised minimum.
