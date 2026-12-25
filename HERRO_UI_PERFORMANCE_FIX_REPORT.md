# Herro UI performance fixes and matched verification

Measured November 3, 2026, America/New_York. The deployed fixes recover the measured median startup and history regressions while retaining the new design. In the final fresh comparison, full readiness improved from **12.814 to 11.279 seconds (12.0%)**, and all 300 history cards populated in **1.310 rather than 1.528 seconds (14.3% faster)**. Both medians are also faster than the original pre-redesign UI control in this cohort.

This is a median-performance recovery, not elimination of every slow launch. The fixed version retained a **21.220-second readiness outlier**. All outliers and interrupted attempts are preserved. Six sessions per version on a normally operating PC cannot establish universal or cold-boot performance.

Normal production was restarted at **23:42:58 ET** and observed **Ready · Bark 3.0 Pro / CPU INT8 (lower RAM)**. Exact verification retained **2,615 history rows, 16 dictionary entries, all six database tables and byte-identical settings**. The live source matches the measured final candidate.

## Changes and preservation

- **Construct inactive pages when first opened.** Home and all seven navigation routes are available immediately. Dictionary, Settings, Writing, Snippets, Scratchpad and Accuracy construct their existing controls once on first use, then retain their instances and edits. Core settings, dictionary, snippets, history and speech processing remain active independently of those views. The first opening of an inactive page incurs its construction work; this tradeoff is explicit.
- **Reuse native history measurements.** Wrapped history and metadata labels retain bounded height and size-hint caches, keyed by display metrics and invalidated by text, font, style, contents or relevant screen changes. Rows still use native Qt layout and selectable text. The same 8 ms batch time budget remains; fast rows may share a batch up to a 24-row cap, and a redundant row size-hint request was removed. All 300 rows, ordering, day groups, search, cancellation, existing-view retention, Copy/Review/Delete and heartbeat behavior remain covered.
- **Inherit the already configured application font.** Figtree, its OpenType feature, and the default 15 px/400 font are configured once as before. Removing their redundant assignment on every QWidget avoids repeated font-style work. The palette, font assets, sizes, weights, spacing, geometry and control styling remain unchanged.
- **Avoid packing discarded speech-model weights.** The INT8 loader previously allocated and packed full-size placeholder matrices for 220 linear layers, then replaced them with the verified saved state. Constant-size public quantized Linear placeholders now retain the original dimensions as metadata, followed by the existing strict state restoration. Model/hash/version validation, weights-only loading, x86 quantization backend, warmup and inference are retained. FP32 and Whisper loading paths are unchanged.

The production changes are confined to four existing host adapters: `herro/ui.py`, `herro/ui_client.py`, `herro/theme.py` and `herro/bark.py`, with **89 physical lines added and 29 removed** against this task's saved copies. These Qt and PyTorch integrations remain in their required Python hosts. **No application Rust source or additional original files/lines were ported to Rust.** The Rust core and hook executables are unchanged. Benchmark-support Rust changes are accounted separately.

Preservation proof:

- **179 Python regression checks passed**, including real release RPC integration, all seven lazy routes, retained Scratchpad edits, history batching/search/actions and native font/width/DPI behavior. New CPU quantized-layer tests verify exact saved-state restoration and output with and without bias.
- **53 of 53 images are pixel-identical** to the deployed redesign before the fix: 48 page/scroll previews plus five recording/processing/message/correction pop-ups. The page matrix covers both themes, all seven pages, 980×700 and the actual 840×520 minimum, plus wide Home at 1120×780.
- A real full-model check produced the same digest for **all 1,373 restored state entries**, including packed recurrent state, and the same module metadata. All **220 quantized Linear shapes** matched their declared dimensions. Full-state digest: `6ccd69237459e8af8afd5858d2fd17eb269f595b719613cda93fa5ead05389a8`; module-metadata digest: `335856a23f82f73744027c14b1b1d1fdff5ce622c4784e4543449b113bf323bd`. Repeated fixed-audio transcription matched exactly, with unchanged 8/8 thread settings. An interleaved inference check resolved a noisy separate-process timing and showed similar warm performance.
- HUD, correction UI, Writing/Snippets/Scratchpad and Accuracy source files are byte-identical to their pre-fix copies. Complete Dictionary, Settings, shortcut-recorder and wrapping-checkbox definitions are AST-identical. Core binary identity preserves the existing Rust formatting, delivery, storage and learning implementations.

## Final benchmark protocol

The primary cohort is under:

`C:\Users\Hua\Documents\Codex\2026-11-03\herro-ui-performance-fix\final`

| Label | Version |
|---|---|
| `rust_reference` | Original pre-redesign UI, with the same current Rust core and INT8 model |
| `rust_before` | Unfixed redesigned UI |
| `rust` | Final fixed redesigned UI |

Each has **six fresh sessions and five fixed-audio dictations per session**, giving **18 complete sessions and 90 identical external pastes**. The six rotated/reversed blocks balance launch position. A separate three-session calibration is excluded. An earlier candidate's complete cohort remains in the parent evidence directory and is excluded from these final figures because it had not fully recovered history performance.

All versions use the same core/helper, canonical `.venv/Lib/site-packages`, exact INT8 weights, 11.585-second PCM sample and full 2,615-row profile snapshot. Copied profiles use the same controlled settings. Normal Home appears and must populate 300 cards before full readiness; Home is then hidden, matching the previous tray-use protocol. A common two-second settling interval precedes 15 seconds of idle. Default window dimensions and each version's design are retained. No OS file-cache flush is performed.

The unchanged observer measures first Qt paint, populated cards, actual model readiness and stop-to-complete-paste in a separately owned editor. Native Job CPU includes Herro's UI, model, hook and exited children. The editor and driver are excluded. Memory sampling is approximately 25 ms. Private committed bytes are distinct from physical resident working set; summed working sets can count shared pages twice. Idle CPU is Herro's share of all 16 logical processors, not total usage by every app. Physical microphone and shortcut latency are outside this fixed-audio workload.

The final cohort was interrupted once at scheduled position 7 when ChatGPT became foreground before capture stop. The guard sent no paste to ChatGPT, and the attempt shut down cleanly. Its complete raw record remains in `main.json`. After the owner reconfirmed an idle desktop, positions 7–18 were collected afresh with the same frozen inputs, driver, observer and safeguards. Positions 1–6 were retained; each version still has six complete sessions in the original balanced schedule. `combined.json` validates these joins without overwriting either source receipt. The earlier candidate also retains a separate baseline attempt diverted to review with an undetermined cause; it is outside this final cohort.

## Final results

Values are medians of six session values. Warm CPU and paste metrics first take the median of four later clips within each session, then the median of the six session medians.

| Metric | Original UI control | Unfixed redesign | Fixed redesign | Fixed vs unfixed |
|---|---:|---:|---:|---:|
| First observed window paint | 0.776 s | 0.778 s | 0.606 s | −22.1% |
| All 300 history cards, from launch | 1.446 s | 1.528 s | 1.310 s | **−14.3%** |
| History milestone after first paint | 0.632 s | 0.729 s | 0.643 s | −11.8% |
| Fully Ready, including model/history | 13.585 s | 12.814 s | 11.279 s | **−12.0%** |
| Startup CPU through Ready | 25.29 CPU-s | 24.65 CPU-s | 23.33 CPU-s | −5.3% |
| Startup CPU through common settling boundary | 26.66 CPU-s | 26.07 CPU-s | 24.73 CPU-s | −5.2% |
| Complete warm dictation CPU | 3.797 CPU-s | 3.809 CPU-s | 3.738 CPU-s | −1.8%; small overlapping difference |
| Warm observed paste latency | 417.0 ms | 407.9 ms | 406.4 ms | −0.4%; effectively unchanged |
| Idle CPU, whole-machine capacity | 0.0228% | 0.0228% | 0.0098% | Tiny and noisy; no practical idle-efficiency claim |
| Idle private committed memory | 2,844.4 MiB | 2,868.1 MiB | 2,882.0 MiB | **+13.9 MiB / +0.49%** |
| Idle summed resident working set | 1,999.7 MiB | 2,021.9 MiB | 2,022.6 MiB | +0.7 MiB / +0.03% |
| Private commitment after dictation | 3,012.2 MiB | 3,033.4 MiB | 3,029.3 MiB | −4.1 MiB / −0.14% |
| Summed resident set after dictation | 2,117.2 MiB | 2,138.0 MiB | 2,132.4 MiB | −5.6 MiB / −0.26% |

Against the original UI control, the fixed version's median full readiness is **17.0% faster** and its complete-history milestone **9.4% faster**. Post-paint history completion is essentially back to the original range: 643 vs 632 ms. The history-from-launch gain includes earlier window construction, so it must not all be attributed to text-layout work. The common settling-boundary CPU also improves, rather than relying solely on an earlier Ready cutoff.

Memory is not an across-the-board improvement: idle private commitment is about 14 MiB higher than the unfixed redesign, while idle resident memory and post-dictation memory are effectively unchanged. Warm dictation timing/CPU differences are small and do not establish a recognizer speedup.

### Retained ranges and limitations

| Session minimum–maximum | Original UI control | Unfixed redesign | Fixed redesign |
|---|---:|---:|---:|
| First paint | 0.667–20.178 s | 0.714–1.202 s | 0.548–4.716 s |
| Complete history from launch | 1.225–20.805 s | 1.381–2.045 s | 1.181–5.370 s |
| Fully Ready | 12.316–50.198 s | 11.608–16.887 s | 10.187–21.220 s |
| Startup CPU through Ready | 17.149–35.255 CPU-s | 21.066–27.609 CPU-s | 15.721–32.922 CPU-s |
| Warm session-median paste | 403.8–432.1 ms | 402.3–799.2 ms | 397.9–447.5 ms |

The slow launches are not discarded. The original UI control also shows a large stall, so these observations do not support attributing all tail variability to the redesign. This pass demonstrates median recovery while retaining that uncertainty; it does not diagnose every operating-system/library stall, prove lower worst-case launch time than the unfixed redesign, or constitute a long-term memory-leak test.

## Audit and artifacts

All 90 accepted complete pastes share SHA-256 `e858df40fea98db684caa0a5ee0e19b4f7de7a62b7028bfa8fc8eab2a7a38823`. Each accepted copied profile retains its original rows and settings and adds exactly five history rows. Every accepted app Job exits gracefully with zero owned processes remaining.

The selected application sources, core/helper, probe and sample are identical across the two collection phases and at completion. Both controls and the final candidate use core SHA-256 `6a792ab977e55fede2a0a57b8c149e9077a5db368f06e276e55b01896f629dc9`. INT8 weights remain `4a30dccae0b53eb2c11f7f39883b67ea90367d71a2ab3836a07c4f491e1c8b12`. The deployed source equals the frozen final candidate. Benchmark-support release tests (10), strict release Clippy and formatting checks pass on the pinned stable Rust 1.99.1/MSVC toolchain.

Of **25,821 accepted-session resource samples**, 30 have incomplete memory readings: 2 during startup, 10 during shutdown and 18 after exit. **Every idle, clip and post-dictation memory window is complete.** Incomplete samples are not treated as zero memory.

Primary artifacts in `final/`:

- `experiment-plan.json`, `main.json`, `continuation.json`, `combined.json`: frozen protocol, raw attempts and validated balanced cohort.
- `summary.json`, `session-metrics.csv`, `summarize.ps1`, `combine.ps1`: calculations and joining checks.
- `production-before-runs.json`, `production-after-runs.json`, `production-restart.json`: live preservation and normal restart.

Parent-directory qualification:

- `pytest-final2.txt`, `visual-equivalence-final.json`, `overlay-equivalence-final.json`: 179 checks and 53 identical images.
- `diagnostics/int8-before-qualified.json`, `diagnostics/int8-after-qualified.json`, `diagnostics/int8-interleaved.json`: full restored-state/metadata and inference checks.
- `source-preservation.json`: exact source hashes/counts, unchanged control definitions and unchanged popup/page source.
- `completion.json`: final adoption, timing/accounting, limitations and artifact references. Only the coordinator worked on this pass; overlapping old-agent tasks were not counted as current work.
