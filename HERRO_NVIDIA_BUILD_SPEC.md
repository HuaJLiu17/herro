# Herro Windows NVIDIA Build Specification

Revision date: October 28, 2026. This revision removes the Qwen writing models and their runtime.

Architecture update, November 2, 2026: the [Rust architecture](HERRO_RUST_ARCHITECTURE.md)
and [migration plan](HERRO_RUST_MIGRATION_PLAN.md) map the implemented Rust core,
Windows adapters, native hook, Qt view adapter and Python inference worker.
The final startup-fixed release passed qualification, activation and actual
production readback, preserving all 2,565 history rows, 14 dictionary rows,
six tables and settings bytes. This specification preserves the existing
speech-runtime/model pins and NVIDIA procedure. No NVIDIA performance result is
inferred from a Rust build or CPU/sample test.

Herro is a local Windows dictation app. Hold a shortcut, speak and release it to insert the recognized text. Bark Pro recognizes speech. Ordinary local rules handle cleanup, dictionary aliases, snippets and explicit formatting cues. No separate writing model, model server, AI rewriting or model preload is used.

Obtain the current `crates/`, `herro/`, `tools/`, `tests/`, Cargo manifests/lockfile,
toolchain pin and top-level source files to reproduce the app. The native build
produces `herro.exe` and `herro-hook.exe`; Qt and recognition still need the local
Python environment and explicitly installed models. It is not a standalone
single-file bundle or an MSI distribution. Retained Python source supports
explicit legacy/rollback operation.

## Platform and components

| Component | Specification |
|---|---|
| Target | Native Windows desktop, x64; qualify on Windows 11 |
| Display coordinates | Embedded PerMonitorV2 manifest and physical pointer coordinates for native field/monitor routing |
| Application core | Rust 1.99.1, edition 2024, native MSVC; exact pin in `rust-toolchain.toml` |
| Python | 3.12 x64; current installation uses 3.12.10 |
| UI | Existing PySide6 Qt widgets in a view child; tray, waveform and correction panel |
| English speech | Conway Research Underdog Bark 3.0 Pro |
| NVIDIA runtime | PyTorch 2.8.0 with CUDA 12.8, BF16 when supported, otherwise FP32 |
| CPU runtime | PyTorch 2.8.0 CPU FP32 |
| Optional multilingual recognition | Whisper large-v3-turbo ONNX int8 on CPU |
| Cleanup | Rust local rules and dictionaries in native mode; retained Python reference/legacy rules; no language model |
| Persistence | SQLite and JSON under the current user's APPDATA folder |
| Inference network access | None; downloads occur only during explicit installation |
| Source checks | Final: 176 Rust, 1,557 parity, 22 native; 157 Python checks include five release Qt checks; seven routine Rust tests ignored; actual production startup/readback passed |

Bark means Conway Research's speech recognition model, not the unrelated Bark text-to-speech project. Standalone Parakeet and Qwen are not supported speech/writing selections in this version.

## Product behavior

Hold the configurable shortcut to record; release to finish. Double-tap for hands-free recording, tap again to finish, and use Esc to cancel. Preserve ordinary keyboard chords. Support keyboard combinations and mouse Back/Forward buttons, suppressing their normal action only while configured as Herro shortcuts.

Use the chosen microphone or Windows default. Prefer mono float32 at 16 kHz; retry native sample rate/default input as necessary. Optionally keep the microphone ready for 60 seconds after a dictation and retain a rolling 0.6-second pre-roll buffer. Normal dictation audio stays in memory. The recorder retains up to approximately 600 seconds of audio.

Show a nonactivating waveform and processing indicator, with 120-millisecond delayed feedback for modifier taps. Optionally mute other playing audio sessions and restore only those Herro muted. Supply tray open/pause/quit and optional launch at sign-in. Closing the window hides it to the tray.

Reject very short or silent clips: current controller thresholds are 0.3 seconds held, 0.25 seconds detected speech and RMS silence threshold 0.004. Ignore recordings queued more than 30 seconds. Estimate speech duration separately from held duration for statistics.

Resample audio to 16 kHz. Split audio longer than 24 seconds at a quiet 200-millisecond region between 10 seconds and the chunk limit, then join transcripts while fitting punctuation/capitalization at boundaries. Bark receives 0.25 seconds of leading silence per recognition input. Load and warm the recognizer once; serialize recognition and model changes with locks.

If CUDA is requested but unavailable, Bark may use CPU and clearly reports that backend. If the selected model cannot load/warm, show its error. Do not download or switch to the retired standalone Parakeet model.

## Cleanup and local tools

Standard cleanup removes optional fillers and repetitions, applies dictionary aliases, resolves narrow explicit numeric/day corrections and recognizes clear spoken lists, new-line and new-paragraph cues. Protect URLs and email addresses while cleaning text. Verbatim mode preserves recognized wording and bypasses cleanup/snippets.

Dictionary entries contain a preferred spelling and misheard aliases. Snippets contain a distinctive spoken trigger and exact multiline plain text. Keep snippet contents exact. Rich-text snippets are not implemented.

Writing settings offer Standard or Verbatim cleanup, app/site cleanup rules, nearby-field reading, automatic pasting, richer labels, correction learning and its countdown. Automatic pasting can be disabled to route results to Scratchpad.

Scratchpad preserves original and result for manual editing, copy, undo, diff and explicit dictionary corrections. History Review opens those versions again. There are no AI style transforms, translation, reply drafting, prompt rewriting or selected-text voice edits. Those controls and their hotkeys were removed with Qwen.

The default Restore Original shortcut is Ctrl+Alt+Backspace. Replace the last inserted span only if field, caret and surrounding text still match; otherwise open the original for review.

## Context and targeting

Use Windows UI Automation on its dedicated worker thread. Read bounded snapshots from the active editable field, excluding password/protected fields. Context supplies surrounding text for fitting, field identity for safe restore, and app/site scope for vocabulary and correction learning. It is not sent to a model.

A richer pass can read exposed address/recipient/conversation labels from the active window. Bound this pass to about 0.2 seconds, 70 elements and 1,800 characters. Recognize cues such as Gmail, Outlook, Slack, Teams, WhatsApp, Discord, Google Docs, Notion, ChatGPT and GitHub. Availability depends on each application's accessibility information. No screenshots or browser-history access are used.

Prefer a focused text field on the pointer's screen. Otherwise choose a suitable field nearest the pointer. A field the user selects during dictation takes precedence. Confirm focus before insertion. When Herro focuses a new field, collapse a possible full-field selection and move to its end before pasting. Fall back to the foreground app if usable field information is unavailable.

Fit capitalization, punctuation and spacing to surrounding text; preserve names, dictionary terms, acronyms and I. Windows elevation boundaries can prevent accessibility or simulated input into administrator apps.

Paste via clipboard and Ctrl+V. Mark dictated content to exclude it from Windows clipboard history/cloud clipboard processing. Restore previous clipboard formats only if the clipboard still contains Herro's inserted content; preserve a subsequent user copy.

## Correction countdown

After a confirmed paste of at most 1,000 characters, watch that same field for up to 45 seconds. Stop when field identity, surrounding text, focus or the current dictation changes. Do not log arbitrary keystrokes or scan unrelated apps.

Detect one settled replacement involving one to three words per side, with length and spelling-similarity checks. Exclude broad rewrites, numeric-only changes and many grammatical, calendar, polarity and intent changes. Require approximately 1.2 seconds of stable edited text. Apply corresponding detection in Scratchpad.

Display the misheard phrase, corrected phrase and app/site scope without stealing focus. Default countdown: 10 seconds, configurable from 5 to 60. Show the countdown, a progress bar, Remember Now and Deny.

| Action | Result |
|---|---|
| Timer expires | Save locally for the stated scope |
| Remember Now | Save immediately |
| Deny or user closes panel | Suppress the same pair in that scope |
| Pause, disable learning or quit | Cancel without learning or recording a denial |
| Hidden panel or long suspension/stall | Do not consume that interval |

Learned aliases are separate from global dictionary entries. App/site corrections apply in scope; a Scratchpad correction without app context can be global. Allow learned terms to be forgotten. This updates vocabulary rules, not neural weights.

## History and accuracy

Home shows searchable heard/final text, corrected indicators, sessions, word totals, speaking speed and estimated minutes saved. Speaking speed excludes measured pauses; legacy records use held duration. Minutes saved compares with 80 words per minute typing.

Accuracy records/imports PCM 16-bit WAV audio only on explicit action. Saved UI samples must be 0.3 to 120 seconds and have intended final text; optionally include the exact spoken reference and context. Test Bark by default, with optional installed Whisper comparison. Report raw and rule-cleaned word error rates and latency. Never automatically change the active recognizer.

Use 20 to 30 varied samples from the recipient's real voice and microphone for personal qualification. Case and punctuation are normalized in error scoring; number representation can still affect scores. Synthetic tests are software checks rather than evidence of personal accuracy.

## Interface and shortcuts

Main window: initial 980 by 700 pixels, minimum 840 by 520, sidebar pages Home, Dictionary, Settings, Writing, Snippets, Scratchpad and Accuracy. Preserve the Herro wordmark, existing theme/icon, light/dark behavior and amber accent.

| Action | Fresh-profile default |
|---|---|
| Dictation | Right Ctrl |
| Hands-free | Double-tap Right Ctrl |
| Cancel | Esc |
| Restore Original | Ctrl+Alt+Backspace |

Mouse Forward/Back are optional custom choices. Do not copy another user's profile. A new profile has AI editing and rewrite preload disabled, no voice-edit shortcut, and only the Restore quick action. Old saved AI flags and rewrite shortcuts are forcibly disabled on load. Legacy unused writing preferences can remain in the profile for compatibility; they have no runtime effect.

## Module responsibilities

The following Python-module table describes retained reference/legacy and view
code. In native mode the Rust implementation map in
[HERRO_RUST_ARCHITECTURE.md](HERRO_RUST_ARCHITECTURE.md#implementation-map) owns
controller, capture, text rules, storage, Windows and process responsibilities;
`ui_client.py`/`rust_bridge.py` adapt the retained pages and `asr_worker.py` wraps
the unchanged model integrations.

| Modules | Purpose |
|---|---|
| `Herro.pyw`, `herro/__main__.py` | Windowless/console launch |
| `app.py` | Qt controller, worker queue, tray, routing, learning and restore |
| `engine.py`, `bark.py`, `whisper.py` | Recognizers, chunking and explicit local model loading |
| `audio.py` | Capture, pre-roll, speech duration and cues |
| `hotkey.py`, `hotkey_host.py` | Shortcut state and isolated low-level hooks |
| `target.py`, `context.py`, `spell.py` | Accessibility snapshots, field checks and text fitting |
| `app_context.py` | Website/app classification and vocabulary scope |
| `writing.py`, `cleanup.py`, `fidelity.py` | Ordinary cleanup, formatting, literals, snippets and text helpers |
| `learning.py`, `learning_ui.py` | Small correction detection and countdown |
| `inject.py`, `mute.py` | Paste/clipboard and Windows audio sessions |
| `config.py`, `store.py` | Profile migration, SQLite, statistics and diagnostics |
| `ui.py`, `writing_ui.py`, `accuracy_ui.py`, `hud.py`, `theme.py` | Pages, review, recording feedback and appearance |
| `accuracy.py`, `tools/`, `tests/` | Corpus scoring, explicit installation and validation |

Keep COM accessibility/audio objects on their creating threads. Pass plain snapshots across threads. Keep model work off the Qt thread and keyboard-hook callbacks. Hook helpers run separately, monitor parent lifetime and repair stuck modifiers. Native and legacy entry points now share a named profile mutex/show event; the retained Qt local server is an additional legacy mechanism.

## Model pins

Bark repository: `ConwayResearch/Underdog-Bark-3.0-Pro`.

Revision: `4b5c51e04aa8d16dda9ecdff71bc29f7360149e4`.

Directory: `models/bark-pro/`. Weight: `model.safetensors`, 1,254,196,636 bytes in the current download.

Load with the checkpoint's `ParakeetProcessor` and `ParakeetForTDT`, local files only and remote code disabled. The architecture class and Bark's base-model attribution must remain; they do not restore standalone Parakeet weights.

Optional Whisper repository: `onnx-community/whisper-large-v3-turbo`.

Revision: `360ebcde2559d60bb474678be3c1de9ef347d01a`.

Directory: `models/whisper-turbo/`. Use ONNX CPU int8, automatic language detection or a supported language code.

| Weight | SHA-256 |
|---|---|
| `onnx/encoder_model_int8.onnx` | `e44c0d5cfcc6ad283011602a738fa28dfa1ad7f7540c9503205479072a9cc1ef` |
| `onnx/decoder_model_merged_int8.onnx` | `61481bd3be3a445d5a4b9070e8f8b2c6cc4fbbbbdc9f0e7ed048a132b8b84e0d` |

Bark occupies about 1.25 GB on disk. Optional Whisper adds about 1.09 GB. Account separately for Python, PyTorch CUDA packages, temporary downloads, system RAM, GPU workspace and other applications. Verify actual peak memory and the longest intended recordings on the recipient's card.

## Python and NVIDIA setup

Base requirements: `onnx-asr[hub]>=0.12`, `onnxruntime-directml>=1.24`, `numpy>=2.0`, `sounddevice>=0.5`, `pynput>=1.8`, `PySide6>=6.8`, `comtypes>=1.4`, `pycaw>=20240316`.

Pinned publisher runtime: `transformers==5.19.0`, `numpy==2.4.6`, `librosa==0.11.0`, `soundfile==0.14.0`, `soxr==1.1.0`. Install PyTorch separately.

Use an NVIDIA GPU supported by the chosen wheel and a compatible current driver. CUDA 12.8 GA lists Windows toolkit driver version 570.65 or later; newer cards can require newer drivers. [NVIDIA release notes](https://docs.nvidia.com/cuda/archive/12.8.0/cuda-toolkit-release-notes/).

The official index provides `torch-2.8.0+cu128` for Python 3.12 Windows x64. [PyTorch CUDA wheel index](https://download.pytorch.org/whl/cu128/torch/).

Run these commands in PowerShell from a fresh current-source checkout. Stop after any failure.

```powershell
Set-Location 'C:\Projects\Herro'
py -3.12 -m venv .venv
if ($LASTEXITCODE -ne 0) { throw 'Environment creation failed' }
& .\.venv\Scripts\python.exe -m pip install --upgrade pip
if ($LASTEXITCODE -ne 0) { throw 'pip setup failed' }
& .\.venv\Scripts\python.exe -m pip install -r requirements.txt
if ($LASTEXITCODE -ne 0) { throw 'Dependencies failed' }
& .\.venv\Scripts\python.exe -m pip install 'torch==2.8.0+cu128' --index-url https://download.pytorch.org/whl/cu128
if ($LASTEXITCODE -ne 0) { throw 'CUDA PyTorch failed' }
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\install_bark.ps1 -Backend cuda
if ($LASTEXITCODE -ne 0) { throw 'Bark install or CUDA inference failed' }
& .\.venv\Scripts\python.exe -m pip check
if ($LASTEXITCODE -ne 0) { throw 'Dependency validation failed' }
& .\.venv\Scripts\python.exe -m pip install 'pytest==9.1.1'
if ($LASTEXITCODE -ne 0) { throw 'Test dependency failed' }
& .\.venv\Scripts\python.exe -B -m pytest -q
if ($LASTEXITCODE -ne 0) { throw 'Source tests failed' }
& .\.venv\Scripts\python.exe -m herro
```

The top-level `install.ps1` requests Bark CPU. To reuse its icon/Start Menu setup on NVIDIA, adapt that Bark call to `-Backend cuda` in the recipient's copy and install the explicit CUDA wheel first. If CPU PyTorch is already installed, use `--force-reinstall 'torch==2.8.0+cu128'` with the CUDA index: an existing CPU 2.8 package can otherwise satisfy the Bark installer's general version request.

Optional Whisper installation: `powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\install_whisper.ps1`. It remains CPU int8 on NVIDIA.

Console launch: `.venv\Scripts\python.exe -m herro`. Tray launch: `.venv\Scripts\pythonw.exe Herro.pyw --background`. Select Bark and GPU in Settings. Use the actual microphone.

## Verification

Build/qualify the Rust application separately from the following NVIDIA runtime
checks. `tools/build_rust.ps1` uses locked Cargo dependencies and runs native
format/check/Clippy/test/build steps. The [migration plan](HERRO_RUST_MIGRATION_PLAN.md)
defines controlled Windows tests, data comparisons, code/time accounting and
qualified launcher activation. `tools/install_rust.ps1` is a preflight unless
explicitly passed `-Activate` and a matching passed release receipt. The existing
`install.ps1` still creates a Python shortcut; its bootstrap delegates to a
present release Rust binary. This routing must be included in adoption checks.

```powershell
nvidia-smi
& .\.venv\Scripts\python.exe -c "import torch; print(torch.__version__,torch.version.cuda); assert torch.cuda.is_available(); print(torch.cuda.get_device_name(0)); x=torch.randn(512,512,device='cuda'); print((x@x).mean().item())"
& .\.venv\Scripts\python.exe -B tools\compare_asr.py --device cuda --models bark_pro --runs 5 --receipt bark-nvidia-benchmark.json
```

Require a successful CUDA operation, nonempty transcript, actual model `bark_pro` and CUDA backend. The benchmark fails when CUDA was requested but Bark loaded CPU. Run a real local test after disabling internet, once dependencies/weights are installed. No writing runtime or localhost inference service should start.

Test hold/hands-free/cancel, normal shortcut chords, mouse side buttons, first-word capture, clipboard restoration, focused/nearest field targeting, multiple monitors, text fitting, dictionary/snippets, Standard/Verbatim, manual review/undo/diff, learning accept/deny/scope, timer suspension, Restore guards, history and explicit Accuracy saves.

Use `tools/hook_check.py`, `host_check.py`, `stall_check.py`, `mute_check.py`, `uia_probe.py` and `accuracy.py` as applicable. Tools that send real keys require a free PC and `--unattended`, including `e2e.py`, `target_check.py` and `context_check.py`. The e2e script expects a Right Ctrl profile. Use a separate test profile and sample WAV via `HERRO_FAKE_AUDIO`; never target an active message editor. `HERRO_DEBUG=1` enables extra logs.

The pre-rewrite AMD/CPU baseline on the 11.585-second sample had a warm median
around 0.62 seconds in its three-run check. This remains a historical latency
smoke, not a personal accuracy result, native-path speed claim or NVIDIA
performance guarantee. Measure the qualified Rust/worker path separately.

## Data and distribution

Store settings, `herro.db`, logs and explicitly saved `accuracy/` samples under `%APPDATA%/Herro`. SQLite uses WAL and synchronous NORMAL. Tables are history, dictionary, meta, snippets, learned_terms and denied_terms. Preserve all existing rows and migrate the optional speech-timing column. History stores raw/final text, created time, held duration, latency, app and measured speech duration.

The app does not encrypt the database/settings. History, writing samples retained from legacy settings and logs can contain private text. Normal audio/pre-roll is transient memory; saved Accuracy recordings are persistent by explicit choice. Launch from a normal terminal/Start Menu because packaged host apps may redirect APPDATA.

Share the current `crates/`, Cargo manifests/lockfile/toolchain pin, `herro/`,
`tools/`, `tests/`, `Herro.pyw`, `requirements.txt`, `install.ps1`, README,
architecture/migration documents, notices and this spec, including all
new/uncommitted source files and `tools/sample.wav`. Exclude personal APPDATA,
recordings, logs, backups, build caches and `.venv`. Download weights explicitly
or distribute with their licenses/notices and verified provenance.

The checkout has no app-wide LICENSE. Define source distribution terms before public redistribution. Preserve Bark's CC BY 4.0 attribution/notices and optional Whisper notices from `THIRD_PARTY_NOTICES.txt`. The deleted Qwen installer/runtime and the retired standalone Parakeet download path must not be reintroduced.

Accessibility varies by app, Bark is English-only, Whisper is optional CPU multilingual recognition, and a source-based build is the current distribution form. Mobile clients, cloud/team sync, meeting workflows, web answers and neural text rewriting are outside this version.
