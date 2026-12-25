# Herro correction detection and lower RAM

Completed November 3, 2026. The installed release is `788e18442bcf0a75ee9737a0c1bd08af4ed68f9a888e97a048810bd731f6e907`.
The production view reports `Ready · Bark 3.0 Pro / CPU INT8 (lower RAM)` and Rust diagnostics confirm ready, unpaused, idle input helpers.

## Correction detection

A controlled Chrome contenteditable field reproduced two issues: Windows exposed a trailing non-breaking space where Herro expected an ordinary space, and its caret-based TextPattern range included surrounding page content. The exact post-paste match silently prevented the correction watch from arming.

The Rust detector now reads the focused editable field through ValuePattern, with a bounded, field-owned TextPattern fallback for native text controls. It can resolve an editable ancestor of a focused child. Learning normalizes whitespace, tracks the unique recently pasted span independently of caret movement, and retries temporary provider failures. Window and field identity checks, protected-field exclusions, surrounding-text guards, and conservative vocabulary rules remain. The existing exact Restore Original guard is retained separately.

The 10-second countdown, Remember now and Deny remain. The popup uses the screen under the pointer instead of always using the primary screen. The observation window remains 45 seconds, with up to 1,000 pasted characters and a 12,000-character field bound.

The native Chrome test modified only its named, owned local fixture field and used isolated persistence. A real field edit reached the coordinator's countdown offer. Automated coordinator fixtures cover ChatGPT/Codex, Claude, Antigravity and Chrome scopes. Their individual live chat interfaces were not driven, so this is evidence of the common adapter repair rather than four separate app acceptance runs. The actual Qt/Rust integration also verified visible countdown expiry saves the alias, and Deny prevents saving.

An edit-tool fault produced zero-filled working source/test files during implementation. They were recovered from retained source snapshots, checked for remaining null bytes, and the final full suites ran against the recovered source. Production data was unaffected. Subsequent changes used atomic file replacement.

## Lower RAM model

The selected model is now `bark_pro_int8`, displayed as **Bark 3.0 Pro INT8 (CPU, lower RAM)**. It uses the existing pinned Pro checkpoint and local PyTorch 2.8.0 CPU runtime. Linear and LSTM weights are quantized to INT8; other operations retain floating point. The saved local cache is 872,055,107 bytes. Its manifest pins the source revision, runtime versions, configuration digests and weight digest.

Startup creates the architecture on the meta device and loads the saved quantized weights directly. It does not load full FP32 weights and then quantize them in the running app. Hash-verified local packed LSTM objects are loaded with weights_only enabled and a scoped PyTorch ScriptObject allowance. Unsupported or stale caches fail explicitly. No model weights were downloaded and no inference service was added.

The smaller published Bark download was not adopted because the publisher's Windows loader expands it to FP32 in memory: https://huggingface.co/ConwayResearch/Underdog-Bark-3.0#additional-platform-runtimes

The complete live production process tree was sampled once at ready idle before and after switching:

| Measurement | FP32 Pro | INT8 Pro | Reduction |
|---|---:|---:|---:|
| Resident physical RAM | 2.88 GiB | 1.88 GiB | 34.9% |
| Private committed memory | 5.46 GiB | 2.71 GiB | 50.3% |

These snapshots include Rust, Qt, inference, wrappers and owned helpers. Working-set sums can count shared resident pages more than once. Private commitment is the separate Windows allocation measure. They are ready-state observations, not sustained workload or peak guarantees.

Separate fresh-process five-transcription tests on the same bundled 11.6-second sample measured 2.85 to 1.82 GiB resident memory and 5.54 to 2.80 GiB private memory after inference. Median warm sample recognition was approximately 0.63 to 0.29 seconds. These are bounded sample measurements. Both variants misrecognized the app name, FP32 as “Harrow” and INT8 as “Haro”; the remainder matched. No personal-voice accuracy equivalence is claimed.

The initial convert-after-load experiment is retained as a rejected route because it increased the loading peak and barely reduced steady memory. Direct loading is the installed route. Original Pro weights and its Settings option remain available. Rebuilding the derived cache uses `.venv/Scripts/python.exe tools/prepare_bark_int8.py`; it temporarily needs the full source model's RAM. PyTorch is pinned to 2.8.0, whose quantization API is used; newer runtimes need requalification and a rebuilt cache.

## Validation and preservation

- 191 top-level routine Rust release tests passed; 12 opt-in tests remained excluded from that routine run. Nested subprocess test output is counted separately, not added again.
- The native Chrome field-to-countdown test passed explicitly.
- The real Rust INT8 speech-worker round trip passed explicitly and reported CPU INT8.
- All 171 Python tests passed, including real executable/Qt countdown expiry and denial checks.
- Rust formatting, Clippy with warnings denied, and pip check passed.
- All six SQLite tables were compared row-for-row after activation and preserved: 2,585 history entries, 15 dictionary entries, one meta row, zero snippets, learned terms or denied terms.
- All prior settings values except speech_model were preserved. The existing Mouse Forward shortcut and 10-second correction countdown remain.

Evidence: `C:\Users\Hua\Documents\Codex\2026-11-03\herro-bark-low-ram` and sibling `herro-correction-countdown`, including before/after profile backups, native snapshots, benchmark JSON, test logs, binary hashes and production-ready diagnostics. One observation-only activation probe had a Qt static-method call error on the first attempt; it was corrected, and the successful production-ready receipt identifies the active final run.
