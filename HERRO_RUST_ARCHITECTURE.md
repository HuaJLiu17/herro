# Herro Rust architecture

Decision date: November 2, 2026.

Status: implemented, qualified and adopted on November 2, 2026. The final
startup-fixed release was activated at 21:52:42 UTC and its production window,
process/launcher ownership and exact profile preservation were read back at
21:54:02 UTC. The
[migration plan](HERRO_RUST_MIGRATION_PLAN.md) records the acceptance work,
commands, evidence and accounting definitions. `release-qualification.json`,
`activation-startup-fixed/activation.json` and `production-final-readback.json`
identify the final candidate and successful adoption; earlier candidates remain
historical evidence.

## Decision

Rust is the application core and owner of the native dictation workflow. It owns
session state, microphone capture, text processing, Windows integration,
persistence, process supervision and delivery decisions. The existing Qt widgets
are a presentation adapter; the working Python speech runtimes are in a
separate local child process. The retained Python controller is an explicit
legacy/rollback path, not instantiated inside the Rust view adapter.

The Python exceptions have concrete compatibility reasons. Bark currently uses
PyTorch and Transformers' `ParakeetForTDT`; the installed optional Whisper uses
`onnx-asr`. Replacing those runtimes would require a separate model-porting and
accuracy project. Reusing the existing Qt pages preserves their editing, review
and accessibility behavior while the core moves. These exceptions do not put
new application rules in Python. A future Rust interface can replace the Qt
adapter through the same commands without changing the core.

Preserve local inference, Bark as the default, optional installed Whisper,
Standard/Verbatim cleanup, dictionary aliases, exact snippet expansions,
Scratchpad, history, correction learning, guarded Restore Original, custom
shortcuts and explicit Accuracy recordings. Writing models and retired speech
selections remain disabled. Model files and user data stay in their current
locations.

## Implementation map

The checkout now contains a two-crate Cargo workspace, application lockfile and
exact stable toolchain pin. The pre-rewrite Python baseline passed 141 tests on
Python 3.12.10. The final release passed 176 Rust tests (seven routine ignored),
1,557 release oracle checks, 22 controlled native checks and 157 Python checks,
including five Qt checks against the release executable. Final adoption/readback
preserved 2,565 history rows, 14 dictionary rows, all six tables and settings bytes.
Those receipts retain their measured scope and limitations.

| Retained Python reference | Rust implementation | Responsibility |
|---|---|---|
| `herro/app.py` | `herro-desktop/src/coordinator.rs`, `herro-core/src/session.rs` | Capture, recognition, delivery, cancellation and queued work |
| Delivery/restore portions of `herro/app.py` | `herro-desktop/src/delivery.rs` with asynchronous coordinator events | Destination preparation, fitting and live permission checks before guarded input |
| `herro/audio.py` | `herro-desktop/src/audio.rs`, `herro-core/src/speech.rs` | CPAL capture, pre-roll, warm microphone, cues, duration and limits |
| `herro/hotkey.py`, `herro/hotkey_host.py` | `herro-core/src/hotkey.rs`, `herro-desktop/src/bin/herro-hook.rs` | Chords, releases, suppression, capture and parent lifetime |
| `herro/engine.py` | `herro-core/src/speech.rs`, `herro-desktop/src/asr.rs` | Resampling, quiet-pause splitting, joining and model serialization |
| `herro/bark.py`, `herro/whisper.py` | Retained Python recognizers behind `herro/asr_worker.py` | Pinned model loading and inference; no Rust model conversion claimed |
| `herro/cleanup.py`, `herro/writing.py`, `herro/fidelity.py`, `herro/learning.py` | Corresponding modules in `herro-core/src/` | Rule ordering, scoped aliases, literals, snippets and corrections |
| `herro/context.py`, `herro/app_context.py`, `herro/spell.py` | Core context/scope modules and `herro-desktop/src/windows/spell.rs` | Context fitting and Windows spelling information |
| `herro/target.py`, `herro/inject.py`, `herro/mute.py` | `herro-desktop/src/windows/{target,clipboard,mute}.rs` | MTA/STA ownership, focus checks, clipboard/input and mute recovery |
| `herro/store.py`, active settings in `herro/config.py` | `herro-desktop/src/{store,settings,supervisor}.rs` | Existing SQLite/JSON compatibility, shared profile gate and startup |
| Existing UI/HUD/theme files | `herro/ui_client.py`, `herro/rust_bridge.py` plus retained Qt widgets | View state, asynchronous commands, manual review and overlays |
| `herro/accuracy.py` and Accuracy UI actions | `herro-core/src/accuracy.rs`, `herro-desktop/src/accuracy.rs` | Explicit WAV saves/imports, scoring and comparison orchestration |
| New native support | `herro-desktop/src/diagnostics.rs`, `build.rs`, `herro.manifest` | Bounded metadata/panic diagnostics and embedded DPI-awareness setup; not claimed as an original Python port |

All Rust paths above are under `crates/`. The map records implemented ownership,
not a claim that every source line was translated or every platform behavior
qualified. Python UI/model adapters, oracle sources and unused legacy data are
accounted separately. No baseline Python source files have been deleted.

## Process boundaries

```mermaid
flowchart TB
    UI["Qt view process: pages, tray, waveform, correction panel"]
    CORE["Rust herro.exe: application coordinator"]
    HOOK["Rust herro-hook.exe: isolated input hooks"]
    ASR["Python inference worker: Bark / optional Whisper"]
    WIN["Rust Windows adapter: UI Automation, clipboard, input, mute"]
    AUDIO["Rust audio capture and text rules"]
    DATA[("Existing settings.json and herro.db")]
    UI <-->|"Commands and view state"| CORE
    HOOK <-->|"Shortcut events and configuration"| CORE
    CORE <-->|"Audio chunks and transcripts"| ASR
    CORE --> WIN
    CORE --> AUDIO
    CORE --> DATA
```

`herro.exe` is the entry point and supervisor. The Qt adapter, hook helper and
inference worker are children with inherited anonymous pipes. There is no HTTP
server, listening TCP port, browser runtime or embedded Python interpreter in
the Rust process. Start children with explicit executable paths and argument
arrays, hidden on Windows, without shell evaluation. Restrict inherited handles
to those required by each child.

The qualification target is native Windows 11 x64 with the MSVC toolchain. The
application manifest declares PerMonitorV2 DPI awareness before native threads
or windows start, and targeting uses `GetPhysicalCursorPos`. UI Automation uses
physical coordinates, so pointer positions, monitor routing and target rectangles
must stay in the same coordinate space. See Microsoft's
[screen-scaling guidance for UI Automation clients](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-screenscaling).

UI and hook channels use bounded JSON-line messages. `ipc.rs` limits a message
to 8 MiB and the output queue to 64 messages, and reports a failed connection
instead of blocking the coordinator on a pipe write. History queries retain
their bounded result limits. The audio framing below is specific to inference.

The four processes have specific isolation purposes: presentation, application
ownership, keyboard responsiveness and heavy inference. Windows adapters are
modules/owner threads in the Rust process, not additional default services.
Keep UI Automation queues bounded; a stalled provider disables that facility
and routes results to review rather than spawning replacement threads without
limit. Consider a separate accessibility broker only if qualification shows
that process isolation is required.

Use a Windows Job Object to contain children, with kill-on-close configured and
the controlling handle owned only by the core. Check assignment errors before
enabling hooks. The helper also observes parent/pipe closure. Windows supplies
[Job Objects for managing process groups](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects).
This process containment does not restore audio or clipboard state by itself.

## Rust workspace and dependencies

The implemented workspace keeps related code as modules:

```text
Cargo.toml
Cargo.lock
rust-toolchain.toml
crates/
  herro-core/src/
    lib.rs                 # platform-independent application types
    session.rs             # capture, recognition and delivery decisions
    cleanup.rs             # deterministic cleanup and dictionary rules
    writing.rs             # snippets, literals and Standard/Verbatim
    fidelity.rs            # conservative meaning/correction helpers
    context.rs             # text fitting and common-word vocabulary
    app_context.rs         # app/site classification and scope
    accuracy.rs            # word error scoring
    speech.rs              # resampling, splitting, joining, speech duration
    hotkey.rs              # pure chord/capture state
    learning.rs            # offers, denial and countdown state
    protocol.rs            # bounded process messages
  herro-desktop/build.rs    # support: embed Windows manifest during MSVC linking
  herro-desktop/herro.manifest # XML configuration, not Rust code lines
  herro-desktop/src/
    main.rs                # supervisor and production entry point
    bin/herro-hook.rs       # isolated hook process
    bin/herro-migration.rs  # snapshots, row verification, measured reports
    bin/herro-qualification.rs # controlled Windows qualification tool
    bin/herro-mute-qualification.rs # owned-session audio qualification tool
    coordinator.rs         # production workflow and delivery decisions
    delivery.rs            # cancellable asynchronous destination preparation
    diagnostics.rs         # bounded lifecycle metadata and Rust panic traces
    supervisor.rs          # shared instance gate, Job and startup
    ipc.rs                 # bounded UI/hook output
    audio.rs               # capture and resampling adapter
    asr.rs                 # worker lifecycle and recognition requests
    store.rs               # SQLite owner thread
    settings.rs            # JSON compatibility and atomic writes
    accuracy.rs            # explicit corpus actions and comparisons
    windows/               # UIA, clipboard, input, mute and spelling
herro/
  ui_client.py             # Qt presentation entry point
  rust_bridge.py           # asynchronous view RPC/cache adapter
  asr_worker.py            # local inference entry point
  bark.py
  whisper.py
```

The legacy controller remains for rollback and synthetic reference tests.
The normal Python source launchers delegate to the release Rust binary when
present; `--legacy` or `HERRO_LEGACY=1` selects the retained controller. Both
routes acquire the same profile gate before owning production capabilities.

Use standard threads, bounded channels and blocking pipe readers initially.
This workload has a small number of local actors; it does not require an async
runtime or a general plugin framework. The pure core receives events and
returns actions; it performs no direct filesystem, microphone or Windows calls.
Keep Win32/COM types out of its public interfaces.

| Dependency | Concrete purpose |
|---|---|
| [`serde` / `serde_json`](https://serde.rs/) | Typed process messages and settings compatibility |
| [`windows`](https://github.com/microsoft/windows-rs) in the desktop binary package | Feature-limited Win32/COM integration, including hooks, UIA, OLE clipboard, audio sessions, Job Objects and startup |
| [`cpal`](https://github.com/RustAudio/cpal) | Device enumeration and audio capture; qualify Windows device and format behavior |
| [`rusqlite`](https://github.com/rusqlite/rusqlite) | Existing SQLite storage and backup; commit the application lockfile |

`Cargo.lock` records the resolved crate versions and enabled manifest features.
The native APIs use CPAL 0.16.0, rusqlite 0.37.0 and windows 0.61.3 in the checked
lockfile. Keep unsafe operations in
small Windows wrappers with documented handle ownership, callback lifetime and
thread requirements. Forbid unsafe code in `herro-core`.

On November 2, 2026, the [official stable channel manifest](https://static.rust-lang.org/dist/channel-rust-stable.toml)
reported Rust **1.99.1**, manifest date October 15, 2026. The installed compiler
also reported 1.99.1 for `x86_64-pc-windows-msvc`. The workspace uses edition
**2024** and the root toolchain pin is:

```toml
[toolchain]
channel = "1.99.1"
profile = "minimal"
components = ["rustfmt", "clippy"]
targets = ["x86_64-pc-windows-msvc"]
```

`package.rust-version` expresses the minimum supported compiler, independently
of the development pin. Do not claim an older compiler is supported without
testing it. Follow [rustup's toolchain selection rules](https://rust-lang.github.io/rustup/overrides.html)
and the [edition guide](https://doc.rust-lang.org/edition-guide/rust-2024/index.html).
Rust is installed under the user's Cargo bin directory but was absent from the
initial shell PATH. Native compile/link/run and SQLite/CPAL/Windows dependency
smokes passed in the integration evidence. Those smokes establish the toolchain,
not full microphone, model, interface or delivery qualification.

## State, concurrency and delivery

Use independent state machines so recording another clip does not conflate
capture with recognition:

- Capture: `Idle -> Held/HandsFree -> Stopped` or `Cancelled`.
- Recognizer: `Loading -> Ready -> Busy -> Ready`, with explicit `Failed` and
  `Recovering` states.
- Delivery per session: `Pending -> ReviewReady`, `InputSent`, `Unconfirmed`,
  `Cancelled` or `Expired`. A verified post-paste span is a separate receipt.

Every session has an immutable settings snapshot, session ID and target epoch.
Every model selection has a generation; every worker start has an epoch.
Responses must match all relevant identifiers. Starting a new recording,
cancelling, pausing, quitting or changing models invalidates old insertion
permission. An older completed transcript may remain available for review,
but cannot insert into a newer recording's field.

`delivery.rs` prepares the destination and fitted text off the coordinator. The
prepared result cannot insert text or consume delivery permission itself. The
coordinator checks the live session/settings again, consumes permission once,
then dispatches a guarded clipboard/input commit. Shared cancellation tokens
cover queued target operations, caret movement and input, not merely the result
returned to the caller. Correction-watch and post-paste snapshot requests are
asynchronous and use epochs to reject stale callbacks. Start-of-recording pointer
coordinates are captured for that session; the 120-millisecond feedback timer
does not wait for the UI Automation search.

Keep one recognition job in flight and at most one stopped clip waiting.
Reject a new recording visibly while that waiting slot is occupied; never
silently replace a clip. Retain the 600-second capture cap. At 16 kHz mono f32,
each normalized clip is bounded to 38,400,000 bytes; account separately for
device-format buffers, resampling, IPC copies and model memory. Capture callbacks
copy into preallocated bounded buffers and never wait on storage, the UI or
inference. Overflow stops capture with an error instead of producing incomplete
audio silently.

Retain these source behavior baselines:

| Behavior | Baseline to carry forward |
|---|---|
| First-word protection | 0.6-second memory-only pre-roll; optional 60-second warm microphone |
| Accidental/silent input | 0.3-second clip minimum, RMS 0.004 and 0.25-second detected-speech minimum |
| Delayed work | Skip work waiting over 30 seconds before recognition; work finishing after that window goes to review |
| Feedback | 120-millisecond delay to avoid flashes on modifier taps |
| Model input | Normalize to 16 kHz; split above 24 seconds at the quiet 200-millisecond region searched from 10 seconds |
| Bark frontend | Worker adds exactly 0.25 seconds of leading silence to each chunk |
| Model availability | Explicit error for missing/load-failed model; selected Bark GPU may report CPU when CUDA is unavailable |

Cancellation invalidates delivery immediately; it need not interrupt a PyTorch
kernel. Discard responses for cancelled sessions or obsolete worker/model
generations. Otherwise-valid delayed transcripts follow the 30-second review
rule. Model load/inference operations are serialized. A model switch waits for
or deliberately terminates the old worker, then uses a new generation. It never
switches the recognizer silently.

Storage writes occur on one owner thread. UI commands, recognition results and
Windows snapshots enter the coordinator as owned data. Never hold a storage
lock while calling Windows, rendering a view or waiting for model work.

## Inference contract

Rust owns resampling, splitting and joining in the implemented native path. Python
owns model loading, the publisher's Bark padding, tensor preparation and model
execution. `asr_worker.py` negotiates `rust_chunking`; it imports the selected
recognizer rather than the retained `Engine`, Qt controller, store or text rules.

Use a versioned binary frame over child stdin/stdout:

```text
u32 little-endian JSON-header byte length
UTF-8 JSON header (maximum 65,536 bytes)
u32 little-endian payload byte length
payload (zero bytes for control messages; mono f32 little-endian for audio)
```

The header identifies protocol version, message kind, request ID, session ID,
worker epoch and model generation. Recognition headers also state model key,
sample rate, channel count, sample count and format. One 24-second chunk is at
most 384,000 samples / 1,536,000 payload bytes. Validate lengths and checked
multiplication before allocation, reject nonfinite samples and unexpected
payloads, and require the complete frame. Bad frames or EOF invalidate the
worker connection. Use one serialized writer per direction. Explicit byte order
avoids native layout assumptions; Python supports this through
[`struct`](https://docs.python.org/3.12/library/struct.html).

Message kinds are `Hello`, `LoadModel`, `ModelReady`, `Recognize`, `Transcript`,
`Error` and `Shutdown`. Complete the protocol/capability handshake before loading
models. Responses echo identifiers and report the actual model/backend, including
CPU fallback, with stable error codes such as `ModelMissing`, `LoadFailed` and
`InferenceFailed`. Reject version mismatches. Keep stdout exclusively for frames;
redirect library output to bounded stderr diagnostics. Inference has one request
in flight. Enforce separate configured startup and chunk-response deadlines;
initial load ceiling is 600 seconds, initial per-chunk ceiling 60 seconds, both
qualification policies rather than performance promises. The core's 30-second
delivery rule still applies while a worker is within its own deadline.

Only audio and explicit model/language/device choices reach the inference
worker. It receives no field text, app labels, dictionary, snippets or clipboard.
Weights load from the existing pinned directories with local-only access and
remote code disabled. Keep `bark.py`'s current model ID/revision and optional
`whisper.py` runtime behavior. Downloads remain explicit installer actions.
On worker failure, preserve an already received transcript for review, release
audio when no longer needed, surface the error, and recover readiness with
bounded backoff. Do not automatically replay audio or a paste. The process
boundary separates failures; it is not a security sandbox or a claim that the
Python libraries cannot open network connections.

## Windows ownership and insertion

Keep hooks in their own executable and message-loop thread. Callbacks make a
small shortcut decision and enqueue a bounded event; they do not perform pipe
writes, COM calls, logging, model work or waits. Preserve ordinary chord behavior,
side-specific single modifiers, injected-event handling and stuck-key recovery.
If event delivery fails, disable suppression and reset the shortcut state.
Microsoft documents both the hook's
[message-loop requirement and timeout behavior](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc).

Use an explicit MTA owner thread for UI Automation, with no windows on that
thread. Create, use and release its COM objects there; cross-thread messages
contain plain field identities, text and rectangles. Apply the same ownership
discipline to the separate audio-session owner thread. Use a separate STA thread
with a message loop for OLE clipboard transactions. Microsoft recommends
[a separate MTA thread for desktop UI Automation](https://learn.microsoft.com/en-us/windows/win32/winauto/uiauto-threading).
Rust ownership does not remove COM's threading rules.

Target snapshots include foreground window/process identity, UIA runtime ID
where available, protection status, bounded surrounding text and target epoch.
Retain active-field/pointer-screen selection and the rule that an intentional
field change during recording wins. Read active-window labels only within the
current bounds, approximately 0.2 seconds, 70 elements and 1,800 characters.
Exclude protected fields and unrelated windows.

Before insertion, check the live session, pause state, current auto-paste setting,
modifier release, foreground target and expected field. Revalidate immediately
before `SendInput`, including after clipboard staging. A release timeout,
changed/unverifiable field or expired snapshot sends text to Scratchpad. For
apps without usable UIA, retain foreground-window fallback only when that window
still matches the session and no conflicting focus change is observed; do not
infer a verified text span from that fallback. When Herro focuses a new field,
collapse selection and append only after confirming that field.

Clipboard insertion is a transaction owned by the Windows adapter. When the
existing `restore_clipboard` setting is enabled, preserve supported prior formats
and their lifetimes. Mark dictated content to exclude clipboard history/cloud
processing, and tag the transaction with an owner token and clipboard sequence.
Restore only if the current clipboard still belongs to that transaction. A
subsequent copy, including identical text, wins. When restoration is disabled,
leave the dictated text on the clipboard as requested. Validate format
preservation against the Qt baseline before removing its implementation. If
restoration is requested but a safe snapshot cannot be obtained, keep the result
for review rather than destroying the user's clipboard contents.

Consume insertion permission before sending input. Check the returned input
count, then verify the inserted span where the app exposes it. Partial input,
lost acknowledgement or a crash leaves delivery uncertain and prevents automatic
retry. No API makes focus checking and insertion atomic with another app;
remaining focus races must be documented and exercised. Restore Original always
requires the exact recent span, field, caret and surrounding text; otherwise
open the original for review. Mute recovery tracks only sessions Herro changed
and retains a startup recovery journal.

These cancellation, clipboard-ownership and release-timeout rules strengthen
some legacy paths. Their implementations require fault/race and live Windows
qualification; passing the pure text oracle does not establish these behaviors.

## Settings, storage and learning

Resolve one profile root at the entry point and pass it explicitly to every
component that needs it. Preserve the existing `%APPDATA%\Herro` profile and
detect redirected/ambiguous launch contexts; do not silently start a fresh
profile. Provide an explicit isolated profile for tests. The inference worker
does not open the user's database or settings.

Rust becomes the sole owner of production database/settings writes. Preserve
`history`, `dictionary`, `meta`, `snippets`, `learned_terms` and `denied_terms`,
their IDs, timestamps, nullable speech durations, seed marker, alias encoding,
scope values, search/statistics semantics and SQLite `NOCASE` behavior. Keep WAL
and synchronous NORMAL. Test Python casefold/regex behavior separately from
SQLite collation; Rust string matching is not automatically equivalent.

Use SQLite's [backup API](https://www.sqlite.org/backup.html) for consistent
migration snapshots. A live database's committed data can also be in its
[WAL file](https://www.sqlite.org/wal.html), so copying only `herro.db` is not a
safe generic backup procedure. Perform schema changes transactionally on a
validated copy first. Keep the initial schema compatible with the legacy app.
Check integrity and compare every preserved table's logical contents, including
Unicode and NULL values, before cutover. Preserve post-cutover history on
rollback by retaining the compatible current database; never overwrite newer
rows with a pre-cutover snapshot.

Settings retain existing shortcut strings and user selections. Preserve opaque
legacy/unknown JSON fields while validating active settings. Continue forcing
retired AI flags and shortcuts off. Write through a flushed temporary file and
Windows-safe replacement, retaining a recoverable last valid copy. Invalid data
must produce a useful error and recovery choice, not reset the user's profile.

Rust owns each correction offer and its one terminal transition: accept, deny
or cancel. The Qt panel reports visibility/liveness and user actions, and renders
Rust's remaining time. Count down only on fresh visible heartbeats; hidden
intervals, UI stalls, sleep and gaps of 1.5 seconds or more consume no time.
Expiry saves locally; Remember Now saves immediately; Deny/closing suppresses
that scoped pair; pause, disable, quit or UI disconnect cancels without denial.
Preserve the 10-second default and 5-60-second range, 45-second field watch,
1,000-character insertion limit and 1.2-second settling period.

Normal audio stays in bounded memory; only explicit Accuracy saves write audio.
`diagnostics.rs` records bounded lifecycle metadata in rotated `herro-rust.log`
without transcripts, nearby text, clipboard contents or arbitrary keystrokes.
Its Rust panic hook writes the panicking thread, source location and a bounded
backtrace to `crash.log` while omitting the panic payload. This does not capture
all threads for arbitrary operating-system exceptions; native crashes still
require Event Viewer evidence. GUI and speech-worker stderr diagnostics are
separate retained streams, not a claim that all third-party output is redacted.
Legacy Python `faulthandler`/controller logs remain scoped to legacy mode.
History and explicitly saved samples retain their intended
contents and existing access model.

## Interface and rollout boundary

Qt sends requests `{id, op, args}` with operations such as `dictation.start`,
`dictation.cancel`, `settings.update`, `store.history`, `store.upsert_word`,
`store.save_snippet`, `learning.accept` and `dictation.restore`. Rust replies
with `{id, ok, result}` or `{id, ok:false, error}` and publishes `{event, data}`
view updates. The view bridge uses asynchronous responses and local caches;
never block the Qt thread on Rust or expose arbitrary SQL/process execution.
Review/copy/undo stay presentation operations; learning or persistence uses
explicit core commands. Rust owns countdown and automatic actions.

A stalled/disconnected UI revokes automatic insertion and pending learning,
stops capture, restores muted audio and makes shortcut interception pass through.
Recovery can restore presentation but cannot replay input. Preserve the existing
pages, theme, tray behavior and nonactivating overlays before considering a
separate Rust UI replacement.

The core, native adapters and view/worker boundaries are implemented and adopted.
The final release passed qualification, clean startup and production preservation
readback. The [rewrite report](HERRO_RUST_REWRITE_REPORT.md) records evidence and
the [migration plan](HERRO_RUST_MIGRATION_PLAN.md) retains rollback procedures.
No speed or memory
improvement is inferred from the language change:
measure cold/warm latency, hook responsiveness, capture behavior and total memory
on the same device, model and recordings.
