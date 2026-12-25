# Herro Rust migration plan

Revision date: November 2, 2026.

The [Rust architecture](HERRO_RUST_ARCHITECTURE.md) owns the destination design.
This plan owns implementation order, acceptance evidence, preservation and
rewrite accounting. The Rust core, native desktop components, Qt adapter and
Python inference worker are implemented and adopted. The startup-fixed final
release passed qualification, was activated at 21:52:42 UTC, and passed actual
production-window/process/launcher/profile readback at 21:54:02 UTC. All 2,565
history rows, 14 dictionary rows, six tables and settings bytes were preserved.
The startup-heartbeat/history-render issue and earlier failed candidates remain
in the evidence. The requirements below retain the completed release checklist
and future rollback procedure.

## Implementation and acceptance status

| Stage | Implemented source | Final acceptance |
|---|---|---|
| Pure core | `crates/herro-core/src/`, synthetic Rust/oracle tests | Passed locked release tests and release oracle checks |
| Inference worker | `herro/asr_worker.py`, native `asr.rs`, core protocol/speech modules | Passed recorded protocol, local-model, containment and controlled native checks |
| Persistence and view | Native store/settings/accuracy modules, `ui_client.py`, `rust_bridge.py`, retained Qt pages | Passed parity/Qt/full-history startup checks and exact post-activation latest-profile readback |
| Capture and Windows | CPAL audio, isolated native hook, target/spelling/clipboard/mute adapters | Passed 22 controlled release checks; retain the recorded hardware/UIPI/accuracy limits |
| Launcher adoption | Native supervisor/profile gate, compatible Python bootstrap, build/install/rollback tools | Final release activated; actual window, direct Rust Start Menu/sign-in ownership and exact latest-profile readback passed |

## Baseline and scope

Use the current working tree, including existing uncommitted additions and
modifications. The last Git commit alone omits the working Bark/learning/review
features and is not a valid restoration source for this migration.

Baseline and implementation evidence:

- Python 3.12.10; 141 existing tests passed using a temporary profile and
  offscreen Qt, without the live model, microphone or real key injection.
- `Cargo.toml`, `Cargo.lock` and `rust-toolchain.toml` now exist. The two workspace
  crates use edition 2024 and pin Rust 1.99.1 for Windows MSVC.
- Installed Rust is 1.99.1 on `x86_64-pc-windows-msvc`, also reported by the
  official stable manifest. Cargo bin was absent from this shell's PATH.
- Rust owns the native controller, hooks, text rules, storage and Windows
  adapters. Qt remains the interface; Bark retains local PyTorch/Transformers
  and optional Whisper retains local ONNX in the isolated inference worker.
- The pre-rewrite profile snapshot contained 2,564 history rows and 14 dictionary
  rows. The snapshot/verification tool's copied-profile smoke compared all six
  tables exactly and retained settings bytes. The owner continued using the
  legacy app during the rewrite: the live check at 21:37:10 UTC now has 2,565
  history rows, with every original row unchanged and 14 dictionary rows retained.
  Settings bytes are identical. Cutover must back up and preserve the latest
  profile, including this addition, then compare it after activation; it must not
  restore the initial 2,564-row snapshot.

The evidence directory for this run is
`C:\Users\Hua\Documents\Codex\2026-11-02\herro-rust-rewrite`.
It contains `before/`, `profile/`, `source-baseline.json`, `started.json`,
`agents/`, synthetic/native check receipts and `rewrite-metrics-progress.json`.
`release-qualification.json` records 22 passing native checks, 176 passing Rust
release tests (seven routine ignored) and 1,557 release parity checks. All 157
Python compatibility tests passed, including five Qt checks using the final
release executable. It matches the current frozen core/hook hashes. The nearest-field stall was caused by the test
editor's blocking message pump; correcting the fixture retained production
deadlines and focus guards. Earlier failed receipts are retained. Do not treat
an earlier receipt as qualification of a subsequently changed binary.

The migration must retain the current profile, configured dictation shortcut,
all database rows, model pins and notices. It must not reintroduce writing
models, retired standalone speech selections or automatic cloud inference.
Changing the model runtime, redesigning the UI and migrating operating systems
are separate projects, not prerequisites for moving ownership to Rust.

## 1. Establish the Rust core and parity fixtures

Create the two-crate workspace from the architecture, exact toolchain pin and
committed application lockfile. Verify MSVC linker/SDK availability with a native
build and executable, not version output alone. Use Rust 2024; record the actual
dependency versions/features and justified minimum compiler version.

Implement pure settings validation, cleanup, dictionary/snippet handling, text
fitting, scope rules, chunk joining, correction detection and state transitions
in `herro-core`. Preserve the existing Python implementations as reference
oracles during this stage. Generate synthetic fixtures from their public
functions without opening the user's profile. Do not copy private history into
fixtures or source control.

Acceptance evidence:

- Compare exact outputs and warnings for Standard/Verbatim, literals, multiline
  snippets, numeric corrections, names, contractions, negation and Unicode.
- Characterize Python regex/casefold, ordering, whitespace and SQLite collation
  differences explicitly; do not replace patterns mechanically. Windows spelling
  is supplied through a testable port rather than faked as a dictionary of names.
- Fake clocks/events prove cancellation, stale work, generations, queued limits,
  countdown pause/expiry, denial and single terminal actions.
- Boundary tests reject malformed, oversized, truncated and nonfinite audio
  frames. No desktop hooks or user-profile writes are enabled by core tests.

The library and synthetic diagnostic harness are implemented. Source launchers
now delegate to a release Rust binary when present; explicit legacy selection
remains available. Final release checks must use the actual candidate binary.

## 2. Extract and qualify the inference worker

Create a thin Python entry point around the current local recognizers. Start with
existing `Engine` semantics when useful, then move resampling/splitting/joining
to Rust under an explicit capability switch. Remove `Engine`'s dependency on
context vocabulary from the final worker. Do not run chunking in both processes
or add Bark padding twice.

Implement the framed protocol, version/capability handshake, backend reporting,
deadlines, bounded stderr and parent-lifetime cleanup. Missing weights remain an
explicit installation error. An unavailable GPU may use Bark CPU only with the
actual backend reported, as today. Never select another recognizer automatically.

Acceptance evidence:

- Rust and Python round-trip shared frames over real Windows pipes, including
  partial reads/writes, spaces and Unicode in runtime paths, EOF and version
  mismatch. Library prints cannot corrupt protocol stdout.
- On the same installed model, fixed audio and device, compare direct Python
  results with Rust-to-worker results, including quiet boundaries and long clips.
  Test padding and 16 kHz normalization separately from recognition variation.
- Inject crashes, hangs and late/duplicate responses. Old epochs/generations can
  never cause insertion; restart does not replay requests. Observe worker exit
  when its parent exits and when pipe handles close.
- Record CPU timings independently from any future NVIDIA qualification. A
  synthetic/sample transcript is not a claim about the owner's microphone accuracy.

The worker's isolated recognition boundary is implemented. The worker itself
cannot paste or open the profile database; desktop delivery belongs to the Rust
coordinator after its separate session and Windows checks.

## 3. Move persistence and interface ownership

Port `store.py` and active settings behavior behind a Rust owner thread. Build
fixtures for each current/legacy schema and settings shape. Keep the initial
SQLite schema readable and writable by the existing Python app.

Add the Qt view adapter and asynchronous typed commands. Adapt the existing
pages incrementally through a proxy/cache; do not launch the legacy `HerroApp`
inside the view process. Run each complete mode with one controller, one storage
owner and one countdown owner. Isolated stage harnesses may use fake ports;
they must not combine live Python and Rust owners for the same capability.

Acceptance evidence:

- On database copies, compare all six tables row for row, IDs, seeds, NULL speech
  values, statistics, searches, snippets, learned terms and denials. Verify
  integrity, rollback after failed migration, locked database and disk-full errors.
- Round-trip settings without changing the configured shortcut, active model,
  disabled AI flags or opaque legacy fields. Verify interrupted-write recovery
  and rejected invalid settings without creating a fresh profile silently.
- All seven pages, review/diff/undo/copy, tray and overlays work through the new
  boundary without UI-thread blocking or direct SQLite access.
- With a fake monotonic clock, UI hiding, stalls, suspend/resume, disconnect,
  pause and quit cannot consume the correction-denial interval accidentally.

The Rust coordinator and Qt view bridge are implemented. Isolated profiles,
headless RPC, fake recognition and controlled qualification mode provide separate
test routes; ordinary source launchers route to Rust when its release binary is
present. Installing a release binary therefore changes that route even before
the Start Menu target is updated. Adoption must be coordinated with qualification.

## 4. Move capture, hooks and Windows transactions

Implement Rust capture/pre-roll first, then the hook executable, UI Automation,
clipboard/input transaction, audio-session muting and startup recovery. Keep
native objects on their designated owner threads and unsafe code inside their
Windows wrappers. Retire the corresponding Python capability only when its
replacement is selected for the complete test mode.

Acceptance evidence:

- Microphone cold/warm capture, default/device fallback, first-word retention,
  silence/short clips, maximum length, queue saturation and callback overflow.
- Hold, hands-free, cancel, normal chords, custom mouse buttons, modifier release,
  hook-helper death and parent crash under model/UI load. A pipe stall cannot
  block a hook callback. Suppression fails open when ownership is lost.
- Native/editor/browser fields, two candidate fields, multiple monitors,
  protected fields, elevated apps and absent UIA. An intentional field change
  during capture remains supported; a stale/unverifiable destination goes to review.
- Back-to-back dictation, non-text clipboard formats, identical subsequent user
  copies, delayed restore timers, partial input and crash after input. Uncertain
  delivery never triggers an automatic duplicate paste.
- Guarded Restore Original after changed text/caret/focus, learning watch bounds,
  mute restoration after cancel/crash, pre-muted sessions and UIA provider stalls.

Begin with fixtures and test windows. Existing `e2e.py`, `target_check.py` and
`context_check.py` require a free PC and their `--unattended` guard because they
send real input. Use a dedicated test profile and windows. Qualification must
target owned test windows, not active user editors.

## 5. Qualify and switch the launcher

Before the first real-profile run, implement a shared single-instance gate for
both entry points. The current Python app uses a Qt local server; a new Rust
mutex alone will not exclude it. Update/check both launch paths so exactly one
mode owns capture, hooks and the profile per user/session. Test old-starts-first,
new-starts-first and helper-startup failure. Block unsupported simultaneous
versions before enabling any hooks or production writes.

Stop the old owner cleanly, take a consistent SQLite backup and settings backup,
validate the destination profile, then select the qualified Rust entry point.
Keep a compatible legacy launch mode for rollback. Change shortcuts and sign-in
only as part of this stage, preserving arguments, icon, background behavior and
the user's actual configured dictation binding.

Release acceptance requires:

- A feature-by-feature pass over the current README and Windows build spec,
  including Accuracy's explicit save/import behavior and offline operation with
  already installed models. Observe runtime network behavior; a local pipe
  design alone does not prove that dependencies stay offline.
- The existing regression checks and new Rust checks, plus live Windows tests
  for the replaced adapters. Treat fixture and live outcomes as separate evidence.
- Repeatable comparisons on the same hardware/model/input for startup, model
  warm-up, stop-to-text, text-to-input, keyboard latency, total process memory and
  longest intended clip. Record sample count, cold/warm state and failures.
  Decide acceptable regression limits from that baseline before cutover; this
  architecture supplies no fabricated speed target.
- Force worker/helper/UI failures and restart. Verify one input attempt per
  delivery permit, no orphan helper, no overwritten subsequent copy, no wrong-field
  replacement, and retained transcript/review on storage or insertion failure.
- Exercise rollback after adding new history and vocabulary. Preserve the
  compatible current database; do not restore an older backup over newer rows.
  If future schemas become incompatible, define a lossless rollback path before
  adopting them.

Record build/toolchain, dependency/model revisions, commands, test outcomes,
machine/backend, data comparisons, limitations and launcher mode in the release
receipt. A complete build passes formatting, checks, Clippy, tests and a release
smoke test. Use locked dependencies, for example:

```text
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

Do not run arbitrary feature combinations or treat a cross-compile as Windows
execution. Run the release executable on representative isolated inputs. Remove
replaced source/dependencies only after adoption and rollback qualification;
preserve attribution, model files and user data.

## Completion definition

The migration is complete when the Rust entry point owns the workflow and
profile, its Windows adapters pass live qualification, Qt is a view adapter,
Python is confined to qualified inference, and rollback preserves newer data.
Until then, report the implemented components, remaining qualification work and
actual active launcher separately. This update records implementation and
the adopted architecture and retained acceptance evidence. Final adoption is
proved by `activation-startup-fixed/activation.json` and
`production-final-readback.json`: the actual window was Ready on Bark CPU FP32,
all seven pages and Mouse Forward instructions were present, startup stayed
unpaused with no operation failures over 77 seconds, and both launch entries
target Rust. `profile-final-after-activation-exact.json` proves every latest
table value and settings byte matches the fresh activation backup;
`profile-final-original-retained.json` proves all original rows plus the owner's
new history row remain. Earlier failed candidates are retained as history.

## Build, verification and launch commands

Run from the project root. `build_rust.ps1` finds Cargo through PATH or the user's
Cargo bin directory, checks formatting/build/Clippy/tests and builds native
release executables. `install.ps1` still prepares Python, dependencies, explicit
models and a Python source shortcut; that source shortcut delegates to the release
Rust binary when present. It is not a substitute for release qualification.

```powershell
powershell -ExecutionPolicy Bypass -File tools/build_rust.ps1
powershell -ExecutionPolicy Bypass -File tools/install_rust.ps1
```

The install command above is a read-only preflight. Explicit qualified activation
uses a receipt containing `ok=true`, `release_qualified=true`, this exact
`project_root`, and SHA-256 values `rust_executable_sha256` and
`hook_executable_sha256` matching the current release binaries:

```powershell
powershell -ExecutionPolicy Bypass -File tools/install_rust.ps1 -Activate -QualificationReceipt 'C:\Herro-Evidence\release-qualification.json'
```

The installer requires Herro to be stopped, creates a consistent profile
snapshot, verifies all six tables/settings, then changes the Start Menu and
sign-in entries. It leaves the settings file and current database intact. It
restores prior launch entries if that change fails. `-Launch` is a separate
optional switch. The [Rust architecture](HERRO_RUST_ARCHITECTURE.md) documents
child containment and shared profile ownership.

Rollback selects the compatible legacy controller and retains the current
database, including any history created after adoption:

```powershell
powershell -ExecutionPolicy Bypass -File tools/rollback_rust.ps1
powershell -ExecutionPolicy Bypass -File tools/rollback_rust.ps1 -Activate
```

The first command is a preflight; the second changes launch entries after
snapshotting the current profile. Neither restores an older database. Direct
legacy selection is `.venv\Scripts\python.exe -m herro --legacy`; an explicit
`--profile` works with both launch routes. Use isolated profiles for tests:

```powershell
.\target\debug\herro.exe --rpc --project-root . --profile 'C:\Herro-Test'
.\.venv\Scripts\python.exe -B tools\rust_parity.py --help
```

Ordinary `--rpc` mode disables desktop capture/hooks/model startup. Controlled
`--rpc --qualification` mode enables native test capabilities and requires an
explicit non-production profile. Use the owned-window qualification tool and
inspect its receipt; `ok=false` is incomplete acceptance, not a pass to waive.

## Rewrite accounting

The [rewrite report](HERRO_RUST_REWRITE_REPORT.md) presents a generated snapshot
of the exact aggregate counts, per-agent roles/intervals and pending final fields.

Recompute the report from the actual final worktree; progress totals change
while integration continues:

```powershell
.\target\release\herro-migration.exe report --project-root . --evidence 'C:\Users\Hua\Documents\Codex\2026-11-02\herro-rust-rewrite' --output 'C:\Users\Hua\Documents\Codex\2026-11-02\herro-rust-rewrite\rewrite-metrics-progress.json'
```

`source-baseline.json` and `before/` define the original files/line numbers.
`agents/*.json` records observed start/finish times, implementation mappings and
checks. `metrics-config.json` reconciles follow-up phase names with the actual
agent identities without modifying those original receipts. Final root work
and late fixes must have their own timed receipt before final totals are used.

- **Original files and lines:** count unique baseline source paths and the union
  of their explicitly ported physical line spans. Report full-file coverage and
  partial coverage separately. Shared parent/subagent spans count once. These
  spans describe functional source coverage, not a one-to-one line translation
  or an independent proof of live behavior. Excluded unused legacy prompts and
  retained Python presentation adapters are not whole-file Rust rewrites.
- **Rust application code:** count current `.rs` source files and distinguish
  application production, tests and support tooling. Code-line counts exclude
  blanks and comment-only lines. Physical/nonblank totals are retained alongside
  that count. Inline trailing `#[cfg(test)]` modules and dedicated test files are
  test code. Migration/qualification executables and the manifest-embedding
  `build.rs` are support code, not application rewrite lines. The XML
  `herro.manifest`, mapping tables and JSON fixtures are non-Rust data, counted
  separately.
- **Retained Python:** the legacy controller, recognizers, Qt widgets, bootstrap
  adapters and reference code remain. Baseline Python file deletions are tracked
  separately and are currently zero. New Python UI/inference bridges are not Rust
  code and must not inflate the rewritten-file count.
- **Time per agent:** use observed UTC intervals, including waits within an
  assignment. Where an agent supplies `runs`/`task_intervals` with their own valid
  start/finish timestamps, use those instead of an aggregate span containing time
  between assignments. Test-run receipts without assignment timestamps do not
  replace the outer agent interval. Union overlapping
  progress/final intervals for the same actual agent; preserve raw receipts and
  fractional elapsed values. Different agents work concurrently, so adding their
  durations does not give total rewrite wall time. Overall wall time runs from
  `started.json` to the final verified completion timestamp. Unstarted attempted
  tasks have no measured duration and do not add participating agents or rewrites.
- **Evidence filtering:** JSON containing parity/check results but no agent and
  timed assignment interval is not an agent receipt. Missing or unfinished
  metrics are not estimated. The code/time report does not establish qualification
  or activation; those need the separate release and adoption receipts.
