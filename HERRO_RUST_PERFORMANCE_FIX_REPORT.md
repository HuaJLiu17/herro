# Herro performance fixes: comparison and evidence

**The performance fixes are complete, measured and deployed on this PC.** This separate pass began at **2026-11-03 00:08:39 UTC** and reached final engineering/data/source acceptance at **00:58:01.2988824 UTC: 49 minutes 22.299 seconds**. The balanced comparison completed **six fresh sessions and 30 dictations per version, 18 sessions and 90 matching observed pastes total**. The independently audited release was restarted at **00:43:19.8845775 UTC**, then visually verified Ready at **00:44:53.6457177 UTC**, with the original profile intact. Later investigation explained the large first-paint outliers at the launch-wrapper boundary and justified no further app changes. The measured candidate and deployed release therefore remain the same binaries and unchanged 90-clip cohort.

Against the frozen Rust version, median complete warm-dictation CPU fell **6.9%**, and private memory commitment after dictation fell **481 MiB (7.7%)**. Those measures are now close to or below the preserved Python application. Warm paste latency changed little, and measured idle CPU did not improve. Median startup improved substantially, but two slow candidate sessions prevent a universal startup-speed claim.

The earlier [Rust rewrite report](HERRO_RUST_REWRITE_REPORT.md) and [Rust versus Python benchmark](HERRO_RUST_BENCHMARK_REPORT.md) remain historical records. Their source counts, timings, failed attempts, and measured regressions have not been replaced by this pass. An improvement to an isolated component will not be presented as a measured improvement to the complete application.

## Versions and preserved data

Evidence directory: `C:\Users\Hua\Documents\Codex\2026-11-02\herro-rust-performance`.

| Version | Source and executable identity |
|---|---|
| Previous Python (`python`, A) | Preserved pre-rewrite application at `..\herro-benchmark\legacy`; collection verifies its source identity. Controller SHA-256 `4B2BC8C365D966D5A22E266A5DABFBAD82C9FBE7B05149346C31D5E436D44FC4`. |
| Rust before fixes (`rust_before`, B) | Frozen `rust-before` source and release executables. Core SHA-256 `C49AA2F59E8031D4F3178488F6280CCAC0D64C59AA6E6D3EB1A0837897700773`; hook SHA-256 `895257E951365375231D7FA4658EE388E65E947791E7E031898205FE527C8A33`. |
| Rust candidate one (`rust`, C) | Core SHA-256 `75602C95061869FEEA54D57B488A0357A5CF6F48B28FF308EE404F232C40217C`; hook SHA-256 `85AB662F97720FF08588DC5758D695CAF87EBF05E9780D127527EEBD137B2534`. First-cohort collection and the current production restart use these identities. |

`baseline-manifest.json`, `before-source-hashes.json`, and `before-binary-hashes.json` establish the performance-pass starting point. The snapshot contains **2,565 history entries and 14 dictionary entries**. Every session used its own copied profile and the same existing model/virtual-environment installation. Each session retained every original row and added exactly its five test dictations. The production profile was outside that workload: `production-profile-final.json` verifies all six tables and settings bytes exactly against the performance snapshot, with **2,565 original history entries and 14 dictionary entries intact**.

## Measurement protocol

The extended driver supports `--rust-before-root` while retaining its existing two-version mode. The full comparison used **six fresh sessions per version, five dictations per session: 18 application launches and 90 observed pastes**. Each session included 15 seconds of measured idle time after readiness and settling. These are fresh processes; Windows file caches were not flushed.

The six blocks balance each version's first, second and third positions, and balance the ordered version pairs within blocks:

| Block | First | Second | Third |
|---|---|---|---|
| 1 | Python | Rust before | Rust with fixes |
| 2 | Rust before | Rust with fixes | Python |
| 3 | Rust with fixes | Python | Rust before |
| 4 | Rust with fixes | Rust before | Python |
| 5 | Python | Rust with fixes | Rust before |
| 6 | Rust before | Python | Rust with fixes |

The unchanged observation probes and audio workload use the same 11.585-second mono PCM16 sample, synthetic capture timing, complete recognition/cleanup/history/paste route, and separate external editor as the earlier benchmark. The Home window is visible at startup, must populate 300 history cards, and is hidden for the normal tray-use dictation/idle measurements. The actual loaded UI module path and hash must match the selected version. A real Qt window and model worker run for each application session.

The shared temporary settings enable automatic paste and clipboard restoration, and disable smart targeting, text fitting, context, sounds, muting and learning for this controlled workload. Login startup is disabled and F24 is used in the test profile. This measures the common dictation path; preservation of the other features needs separate functional qualification. Physical shortcut use, microphone input, speaking time and cold boot are outside this timing comparison.

The original probe hashes are `4FBC43745C6C2ECA06AD3BEF08C0FD8C0620598238BEEA50BF30DCD5DC41006B` (`sitecustomize.py`) and `E95EB72B168D60388FD450F6E9697693766CC68D14B8920EDA3EAEB048783CE8` (`editor.py`). Source, executable, probe and audio hashes remained unchanged across collection. All 90 pastes had complete-text SHA-256 `3E88B54F2AF45C11710AFD3D372AFF5BFC43266A6212E2C97E39243FC0A09033`. `pilot-three-variant.json` is calibration evidence excluded from the main statistics; `three-variant-full.json` records the successful full run, lasting **818.319 seconds**. Earlier benchmark failures remain in their original evidence directory.

## What each number means

- **Startup:** process creation to the observed first paint, complete displayed history, and full dictation readiness, reported separately. Setup of the external editor is outside application startup time.
- **Paste latency:** the controller's stop/queue timestamp to the external editor's complete-text change timestamp. The editor runs outside the application's measured process group.
- **Complete clip CPU:** all application-process CPU from the clip command through completion, including work after the paste. A narrower stop-to-paste CPU value, if shown, is labelled separately.
- **Idle CPU:** whole-application process CPU during the fixed idle window, with its conversion to a share of the machine's logical processors stated.
- **Private committed memory:** the sum of each application process's private commitment. This is a memory commitment measure, distinct from currently resident physical pages. **Resident working-set sums** are secondary and can count shared pages more than once. [Microsoft's process memory definitions](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex)

The Windows Job's cumulative user-plus-kernel CPU includes associated processes that have already exited, avoiding a total based only on whichever children remain at the end. Process-handle counters and membership samples supply supporting detail. Sampling is approximately 25 ms, process metadata refreshes approximately 100 ms, and CPU boundary values are interpolated from retained samples. [Microsoft's Job accounting definitions](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information)

The first clip in each session is reported separately. For warm clips, first take the median of the four later clips **within each session**, then the median of the six independent session values. Pooled warm-clip summaries are descriptive only. With this small sample on a normally running PC, percentage differences alone do not establish statistical significance or a universal speed gain. The final report must retain block-level variation and any background-load limitations.

## Candidate-one results

Values are medians of six session values; warm metrics first take the median of four warm clips within each session. Each memory session value is the mean over its measured idle or one-second post-dictation window. **CPU-seconds measure computation across all application processes, not elapsed waiting time.** Lower is better for the values shown.

| Metric | Previous Python | Rust before fixes | Rust with fixes |
|---|---|---|---|
| First observed paint | 2.442 s | 14.696 s | 1.881 s |
| All 300 history cards populated | 2.444 s | 17.044 s | 4.227 s |
| Fully ready, model and displayed history | 8.678 s | 17.044 s | 8.043 s |
| Startup CPU through Ready | 24.047 CPU-s | 29.246 CPU-s | 23.195 CPU-s |
| Startup CPU through common two-second settle | 24.898 CPU-s | 29.445 CPU-s | 24.492 CPU-s |
| First dictation stop to paste | 0.735 s | 0.780 s | 0.742 s |
| Warm dictation stop to paste | 0.710 s | 0.700 s | 0.688 s |
| Complete warm-clip CPU | 6.531 CPU-s | 6.984 CPU-s | 6.504 CPU-s |
| Idle CPU, percent of 16 logical processors | 0.00651% | 0.01953% | 0.01953% |
| Private committed memory after dictation | 5.785 GiB | 6.118 GiB | 5.648 GiB |
| Aggregate resident working set after dictation | 3.232 GiB | 3.118 GiB | 3.106 GiB |
| Idle private committed memory | 5.634 GiB | 5.978 GiB | 5.520 GiB |
| Idle aggregate resident working set | 3.107 GiB | 3.005 GiB | 2.986 GiB |

Compared with frozen Rust, the new version uses **0.480 CPU-s less per complete warm clip (6.9%)**, commits **481 MiB less private memory after dictation (7.7%)**, and pastes a warm clip about **12 ms earlier (1.7%)**. Compared with Python, its corresponding differences are **0.027 CPU-s less (0.4%)**, **140 MiB less private commitment (2.4%)**, and **22 ms earlier (3.1%)**. Idle private commitment also fell by **469 MiB** against frozen Rust. The post-dictation resident working-set sum fell only **12.7 MiB (0.4%)** against frozen Rust, and this sum is not a measure of unique physical RAM saved. The small latency and Python CPU differences do not establish a robust general speed advantage. The main measured gain is removal of the extra Rust application's UI work and memory commitment.

| Session-level range, minimum to maximum | Previous Python | Rust before fixes | Rust with fixes |
|---|---|---|---|
| First paint | 2.393–3.331 s | 12.419–20.831 s | 0.707–19.495 s |
| All displayed history | 2.394–3.333 s | 14.720–23.589 s | 2.972–21.850 s |
| Fully ready | 7.743–33.960 s | 14.720–23.590 s | 6.768–36.622 s |
| Warm session-median paste latency | 0.683–0.931 s | 0.696–0.720 s | 0.673–0.712 s |
| Warm session-median complete CPU | 6.422–7.008 CPU-s | 6.930–7.250 CPU-s | 6.411–6.623 CPU-s |
| Idle private commitment | 5.546–5.673 GiB | 5.950–6.012 GiB | 5.492–5.531 GiB |
| Private commitment after dictation | 5.691–5.812 GiB | 6.092–6.137 GiB | 5.613–5.680 GiB |

The candidate's six ready times were **6.921, 36.622, 25.644, 6.768, 7.017 and 9.070 seconds**. Its mean was **15.340 seconds**, versus **12.663** for Python and **17.575** for frozen Rust. Thus the candidate's better startup median does not imply every launch is faster; its mean was worse than Python here. The launch and model-readiness tails are explained separately below, with the unknown historical launch substage left explicit. Background applications remained running. Idle CPU is tiny, noisy and effectively unchanged from frozen Rust; the isolated capture-loop improvement is not evidence of a whole-application idle win.

Startup CPU is sensitive to where readiness is measured. Including the common approximately two-second settling window retains post-warmup work: the candidate's reduction against frozen Rust is **16.8%**, versus 20.7% when stopping at Ready. Through-settle session ranges were Python **23.781–41.500 CPU-s**, frozen Rust **27.781–32.219 CPU-s**, and candidate **23.266–35.203 CPU-s**. This wider boundary avoids treating post-Ready work as free.

### Secondary startup decomposition

`startup-spawn-review.json` and `startup-spawn-decomposition.json` inspect the same 18 launches; they do not replace or censor the primary launch-inclusive table. In candidate sessions 5 and 7, **18.652 and 18.858 seconds elapsed inside the benchmark's `Job.spawn` wrapper before its return**. Application Job CPU was zero at the first sample after return, and the UI child was not created during the long earlier portion. First paint after wrapper return took only **0.813 and 0.637 seconds**. The wrapper includes suspended process creation, Job assignment, thread enumeration and thread resumption. The historical logs do not identify which Win32 substage caused the intermittent delay.

Across all six candidate sessions, first paint after wrapper return took **0.646, 0.813, 0.637, 0.682, 0.671 and 0.643 seconds**, median **0.658 seconds**. The corresponding median was **2.397 seconds** for Python and **13.474 seconds** for frozen Rust. These are diagnostic post-wrapper values, not exact post-`ResumeThread` measurements. The frozen Rust application's UI stall is resolved in this cohort; the actual launch-inclusive tails remain part of the reported user-facing startup cost.

Twenty safe standalone `--version` launches with a copied, instrumented supervisor did not reproduce the long wrapper delay. They establish no exact attribution to OS process creation, antivirus, ToolHelp or scheduling. Independent SQLite, current UI-import and hidden Qt-window probes did not reproduce a blocked-stdin delay, so no speculative UI reader patch was applied. **One candidate session still required 17.970 seconds from wrapper return to model readiness**; explaining its first-paint delay does not explain that separate model-ready tail. The recognizer is unchanged, and this remains a limitation rather than a guarantee that all startup delays are eliminated.

Raw evidence: `three-variant-full.json` and its per-session artifact paths. Parent calculations: `root-session-metrics.csv` and `root-computed-summary.json`. Independent audit: `performance-audit.json` with session/metric summaries. Documentation crosscheck: `documentation-derived-session-stats.json`. The independent audit validated 90/90 external endpoints and all measured clip/idle memory samples. Of 27,095 total samples, 15 incomplete samples were confined to shutdown/exited processes; all 27,080 remaining samples were complete.

## Fixes and qualification

The UI imports audio/numerical and keyboard-hook libraries only when its retained legacy operations need them. The Rust-backed Qt view no longer loads a second numerical/audio stack simply to display controls. Hidden history and statistics stay current in their data caches without rebuilding 300 off-screen cards after each dictation; reopening the window reconciles the view. Learned Writing terms refresh without overwriting unsaved preferences. These remain thin Python changes because Qt and the existing model runtimes already require those host-language adapters.

Independent process attribution found typical Qt private commitment fall from approximately **610 to 121 MiB**, whole-clip Qt CPU from **0.545 to 0.046 CPU-s**, and post-paste Qt CPU from **0.456 to 0.004 CPU-s**. The speech worker still consumes about **6.45 CPU-s per warm clip**. This locates the improvement in UI overhead rather than a faster recognizer. The component import probes and `profiling-review.json` support diagnosis; the complete-application table above supplies the performance result.

ASR finite-value validation now uses the worker's already loaded numerical array library, preserving the invalid-sample checks. Its isolated cost fell from about 10.9 ms to 0.016 ms, a small part of the full workload. A stale local reference that retained the previous model after switching was also removed; before/after weak-reference tests cover successful switches and failed warmup. That model-switch bug did not cause the default-Bark benchmark's memory regression. Both Bark and Whisper runtime smokes passed.

The native recorder blocks on commands while its device is closed instead of polling. The active/warm stream retains its existing drain cadence, and the small pre-roll allocation is deferred to first device open. Device enumeration, ring capacity and feature routing remain unchanged. Isolated closed-owner loops fell from 130 iterations per two seconds to zero, but the full application's measured idle CPU did not improve. Cleanup was measured and left unchanged because its cost was too small to explain the regression.

Qualification passed **185 Rust tests in both debug and release**, **165 Python checks**, **seven live Qt checks using the final release executable**, **1,557 parity checks**, and **22 native desktop checks**, including microphone and hands-free behavior. The independent feature-preservation review found and resolved a hidden Writing-view refresh issue before source freeze. The benchmark's temporarily disabled features were not treated as validated by its 90 successful pastes alone.

`production-restart.json` records the matched release restart and visual Ready check at **00:44:53.6457177 UTC**, Bark 3.0 Pro / CPU FP32 with CUDA unavailable, an unpaused interface, and unchanged login launch entry. `production-profile-final.json` verifies exact original rows/settings after restart. Final acceptance at **00:58:01.2988824 UTC**, recorded in `agents/root_performance.json`, reverified source/binary identity and original data; production core PID **35204** and its Qt, hook and ASR children remained normal and Ready. No source changes or second benchmark cohort were needed after the launch investigation. GPU behavior, different hardware, personal voice accuracy, and universal latency improvements have not been established.

## Incremental code and time accounting

This pass is measured against the new `rust-before` snapshot, independently of the historical rewrite totals. `performance-source-change-metrics.json` records exact file hashes, line totals and `git diff --no-index --numstat` results for the snapshotted sources. Counts below are **physical added/deleted lines**, including comments and blanks. Edited versions of one file count once; a follow-up edit is not another original source port. **Zero additional original modules or lines were ported to Rust in this performance pass.**

| Category | Unique changed files | Lines added | Lines deleted |
|---|---:|---:|---:|
| Production Rust (`audio.rs`) | 1 | 15 | 2 |
| Retained Python production adapters | 6 | 43 | 14 |
| Rust validation/support (`herro-benchmark.rs`) | 1 | 308 | 27 |
| Exact snapshotted source total | **8** | **366** | **43** |

The six adapter files are `herro/asr_worker.py` (+9/−7), `herro/ui.py` (+6/−3), `herro/ui_client.py` (+19/−1), `herro/hotkey.py` (+4/−2), `herro/accuracy_ui.py` (+1/−1), and `herro/writing_ui.py` (+4/−0). The production Rust file is `crates/herro-desktop/src/audio.rs`; the support driver is `crates/herro-desktop/src/bin/herro-benchmark.rs`. Production changes total **seven files, +58/−16**; support is kept separate.

Two Python test files are additional validation work. The new `tests/test_asr_performance_regressions.py` has **84 physical lines / 70 nonblank lines**, confirmed new by its terminal receipt. `tests/test_rust_ui_live.py` grew from the prior receipt's **258 to 301 physical lines** (43 net added; final 271 nonblank). The performance snapshot did not include tests, so an exact added/deleted diff for the existing Qt test is unavailable and is not invented. These tests are excluded from the exact source-diff total above. Documentation is this new report plus a short README link; evidence JSON/CSV, diagnostic harnesses and logs are support artifacts, not application ports. No historical rewrite metrics were modified.

`performance-diagnostic-artifact-inventory.json` separately inventories **five Python diagnostic scripts, 546 physical lines**, and **eight Rust diagnostic fixture files, 2,866 physical lines**. The native fixtures contain copied/instrumented before-and-after production source plus include wrappers. Those 2,866 artifact lines are not claimed as newly authored Rust or added to the production diff. The late standalone launch diagnostic adds a 17-line `main.rs` and instruments a copied 652-line supervisor with **22 lines added / five deleted**, yielding a 669-line fixture. The saved 1,504-line old benchmark driver is a baseline copy and is excluded from new-code totals.

Agent receipts belong under this evidence directory's `agents`. Only records with a canonical agent identity and valid timed assignment intervals count as agent work; probe outputs and lists of test executions are not agent receipts. Multiple phases for one agent share one canonical identity. Overlapping assignment intervals are united, and gaps between phases are excluded. A phase's elapsed time may include integration waits; it is not measured CPU time. Where task-only intervals or waits are explicitly recorded, report them separately without estimating missing values.

The per-agent table uses canonical identities for the **eight participating subagents plus the coordinator**. It combines phases for reused agents; these were follow-up tasks rather than new agent spawns. Elapsed assignment time includes integration waits where present. The documentation draft receipt explicitly identifies one 60-second coordination wait. Other active/idle splits are not reconstructed from guesses. Final documentation after engineering acceptance is administrative work, separately timed below and excluded from the **49m 22.299s** engineering wall clock. The actual deployed Ready checkpoint was **36m 14.646s** after the first tracked observation.

| Agent and role | UTC work intervals on November 3, 2026 | Interval-union elapsed |
|---|---|---:|
| `/root/asr`: model boundary, retention and late import probes | 00:09:30–00:21:53; 00:49:53–00:54:47 | 17m 17s |
| `/root/capture`: native capture owner | 00:09:35–00:16:23.6184991 | 6m 48.618s |
| `/root/cleanup`: profile and leave cleanup unchanged | 00:11:04–00:13:35 | 2m 31s |
| `/root/qt_adapter`: UI changes, tests and late startup audit | 00:09:20–00:24:55.093873; 00:50:04–00:54:51.554653 | 20m 22.649s |
| `/root/toolchain_build`: benchmark support and isolated launch diagnostic | 00:10:03–00:20:00.821719; 00:53:18–00:55:46.598666 | 12m 26.420s |
| `/root/targeting`: independent feature review | 00:13:52–00:25:24.5280075 | 11m 32.528s |
| `/root/native_qualification`: attribution and first-cohort raw-result audit | 00:10:12–00:18:42; 00:43:23–00:49:58 | 15m 05s |
| `/root/migration_tools`: methodology, results, accounting and final administrative publication | 00:15:01–00:23:18.4148817; 00:43:59–00:51:05.354092; 00:58:28–01:00:44.170134 | 17m 39.939s |
| `/root`: coordination, validation, collection, restoration and engineering acceptance | 00:08:39–00:58:01.2988824 | 49m 22.299s |

Receipt names are `asr_performance.json`, `asr_remaining_startup.json`, `capture_performance.json`, `cleanup_performance.json`, `qt_performance.json`, `qt_startup_outliers.json`, `benchmark_performance.json`, `startup_spawn_diagnostic.json`, `feature_preservation_review.json`, `native_performance_review.json`, `native_performance_audit.json`, `documentation_performance.json`, `documentation_results.json`, `documentation_final.json`, and `root_performance.json`. `performance-agent-intervals.json` records the canonical grouping and interval unions. Times above are computed from timestamp intervals; a few original receipts round their reported seconds. Gaps between phases are excluded. Agent work overlaps and must not be summed into the performance pass's wall duration. The historical rewrite's time, file and line accounting remains untouched.

## Later startup-attribution correction

The subsequent [startup/history investigation](HERRO_STARTUP_HISTORY_REPORT.md) found that frozen mirrors could import the same virtual-environment libraries through an aliased path, adding about five seconds to model startup. Controlled runs of identical candidate code and weights were Ready in approximately 6.2–6.6 seconds at the canonical path versus 11.4–11.7 seconds through the mirror. Consequently, this report's startup percentages include runtime import-path cost and must not be interpreted as pure application-code gains. Its original measurements remain preserved. The new report uses a fresh comparison with the same canonical library path for all three versions. This correction does not blanket-invalidate the separate CPU/memory/UI evidence or the initial Python-versus-Rust benchmark, whose launch paths were not affected in the same asymmetric way.
