# Real application benchmark probe

This is a thin PySide6 observer, injected using `PYTHONPATH`. It does not edit
application source or replace either application controller or recorder. Both
versions use their existing `HERRO_FAKE_AUDIO` file-capture path to recognize the
same explicitly provided PCM16 mono WAV. Capture-buffer allocation and stop
behavior therefore remain part of each original application implementation.

The Rust `herro-benchmark` driver can compare two Rust releases with
`--rust-only --rust-before-root PATH`; its existing `--legacy-root` input is
still required for identity metadata, but that mode does not launch Python's
old application controller. The filtered balanced order keeps six sessions
per Rust variant and equal ordering positions. Use `--speech-model
bark_pro_int8` for the current lower-memory CPU model; the default remains
`bark_pro` for historical FP32 comparisons. Readiness must attest the selected
CPU precision. These options do not change the observation, sampling, CPU,
memory, paste or copied-profile preservation methods below.

Add `--rust-reference-root PATH` with `--rust-only` for a third frozen Rust
control in the same six-block balanced schedule. `--start-session N` collects
the remaining scheduled positions into a **new** receipt. Retain the original
attempts, verify identical frozen inputs, and validate the complete balanced
schedule explicitly before combining such collection phases.

The probe loads Qt only for `Herro.pyw` or `python -m herro.ui_client`, identified
from `sys.orig_argv`. Hook and inference workers inherit the environment but do
not import Qt or install the observer. `QApplication.exec` is patched before the
application imports it; at execution it installs an application event filter and
connects signals without changing constructors, model loads or startup code.

Required environment:

- `PYTHONPATH`: include this directory and the selected application's source root.
- `HERRO_BENCH_EVENTS`: append-only UTF-8 JSONL output file.
- `HERRO_BENCH_COMMANDS`: driver-owned atomic JSON command file.
- `HERRO_BENCH_SAMPLE`: absolute PCM16 mono WAV path.
- `HERRO_FAKE_AUDIO`: the same WAV, for both original recorders.
- `HERRO_BENCH_HISTORY_ROWS`: expected populated history cards; default `300`.
- `HERRO_BENCH_HIDE_HOME=1`: after startup readiness is measured, hide Home to
  model normal tray dictation. Default `0` retains visible Home for comparison.
- `HERRO_BENCH_EDITOR_STATE`, `HERRO_BENCH_EDITOR_EVENTS`,
  `HERRO_BENCH_EDITOR_COMMANDS`, `HERRO_BENCH_EDITOR_NONCE`: independent editor
  fixture's state, event and command files, plus a driver-created run nonce.

The isolated profile must set `auto_paste=true`, `smart_target=false`,
`match_context=false`, `ai_context=false`, `sounds=false`, `mute_audio=false`,
`restore_clipboard=true`. Launch the actual application with its main Home
window visible, not with `--background`. After all startup milestones, the
optional hidden cohort hides only Home while leaving the application alive.
The dedicated external-process input window appears only when a dictation
command arrives. The driver starts `python -B editor.py` in its own separate,
unmeasured Windows Job before launching either real application. This prevents
Herro's UI work from blocking the target editor's Qt event loop and avoids
counting the target application's resources as Herro's resources.
Configured `home_mode` and verified `main_home_visible` are recorded at ready,
after the visibility transition, before capture, at paste and at clip completion.
Keep the visible and tray-hidden dictation cohorts separate in reports.

Each output row includes `event`, `qpc_ns`, `pid` and `mode` (`legacy` or `rust`).
`qpc_ns` uses Python's `time.perf_counter_ns`, which shares the Windows performance
counter with the Rust driver's QPC/frequency conversion. No profile or transcript
text is written to probe events.

Startup events:

- `first_paint`: the application event filter observed the main window's Qt
  Paint event. This is a Qt paint boundary, not a display-compositor measurement.
- `ui_ready`: the real controller/view and MainWindow exist. Includes controller
  source path and SHA-256, plus launcher path.
- `history_ready`: at least the expected number of Home `Body` labels exist and
  a main-window paint has occurred. This means populated cards, not that all
  offscreen history cards were simultaneously visible.
- `model_ready`: the real application reports `Ready`; includes actual backend.
- `ready`: all four milestones above were observed; includes backend/history rows.
- `home_hidden` / `home_visibility_changed`: verify the post-startup cohort.

Write one command at a time, replacing the command file atomically:

```json
{"id":1,"op":"dictate","clip_id":"sample-01"}
```

The probe polls at 100 ms for both applications, asks the external fixture to
prepare its owned `QPlainTextEdit`, checks foreground identity, starts capture
through the actual frontend API, then
stops it after 400 ms. The input file is not shortened to that synthetic interval.
`capture_stop` records `stop_ns` immediately before the actual stop call/queue.

`pasted` contains `clip_id`, `command_id`, `stop_ns`, `latency_ms`,
`text_sha256`, and `characters`. Its `qpc_ns` is the first textChanged event whose
complete snapshot matches the actual final value. A 100 ms stability check
confirms that snapshot; it is not added to the latency endpoint. Legacy validates
the external fixture's full hash against the real fitted paste text. Rust
validates its stripped hash against actual newly saved history plus the
input-sent event; both full and stripped observed hashes are recorded. No
transcript string is emitted. The original textChanged QPC timestamp comes from
the separate target process, not the potentially busy Herro UI process.

External state is atomically replaced and contains `protocol:1`, `pid`, `hwnd`,
`nonce`, `prepared_token`, `visible`, `main_thread`, `qtplatform` and `focus_ready`.
The probe verifies nonce, real HWND owner PID and GUI thread before accepting it.
Prepare commands contain `id`, `op:"prepare"`, `token` and `nonce`; tokens include
the app PID, command ID and clip ID. The fixture clears before assigning the new
token and publishes preparation only after owned foreground/focus readback.
Fixture text events contain only QPC time, PID, nonce, token, character count,
full hash and stripped hash. The probe rejects other nonces/tokens/PIDs and
snapshots preceding stop. The driver quits the fixture with `op:"quit"` and its
nonce or its own Job cleanup.

`clip_done` follows confirmation by 1,000 ms so clipboard restoration can settle
before the next command. Driver must wait for `clip_done` and require `ok=true`.
The latency excludes physical shortcut/hook delivery and microphone acquisition;
the native helpers, model, real UI work, processing, history and paste remain in
the measured process tree. Resource reports must label these boundaries.

External-owned-editor activation occurs before capture. The fixture verifies
its own HWND/PID/current GUI thread, raises only that editor, and if necessary
uses one real click inside its own viewport. Immediately before clicking it
checks `WindowFromPhysicalPoint`, the root HWND and owner PID. It restores the
physical cursor afterward and records success. No foreign input threads are
attached and no focus keystrokes are synthesized. Readback still must confirm
the attested external editor as foreground. This setup does not change the
measured stop-to-paste interval. Failures record only safe
HWND/PID/Qt-focus metadata for diagnosis, with no other application's text/title.
Focus is checked before start, stop and legacy paste, including the delayed
Ctrl+V boundary. Changed focus produces an `error` and cancels that clip instead
of pasting into another application. The Rust path retains its own native input
guards. A command with `op:"quit"` invokes the real application's quit method.
