# Herro startup and history: corrected comparison

The new release improves startup and history rendering on the measured PC while preserving the current application and profile. In the **corrected comparison using one canonical library path for all versions**, median full readiness fell from **7.744 to 6.814 seconds**, and all 300 displayed history cards loaded in **1.195 rather than 3.033 seconds**. Warm dictation latency, complete dictation CPU and memory remain broadly unchanged from the previously optimized release. These are observed local results, not a promise that every launch or transcription is faster.

The corrected main run completed **six fresh sessions and 30 dictations per version: 18 sessions and 90 identical observed pastes**. The normal production window was visually verified Ready at **2026-11-03 02:24:39 UTC**; all six original database tables and settings bytes were verified unchanged at **02:25:01 UTC**, retaining **2,565 history entries and 14 dictionary entries**. The final independent audit passed at **02:26:59 UTC**. Engineering acceptance was recorded at **02:29:20.3396787 UTC**, after **1 hour 16 minutes 19.340 seconds** from the first tracked observation.

Evidence directory: `C:\Users\Hua\Documents\Codex\2026-11-02\herro-startup-history`. This task's first tracked observation was **2026-11-03 01:13:01 UTC**. The [previous performance report](HERRO_RUST_PERFORMANCE_FIX_REPORT.md), [initial Rust/Python benchmark](HERRO_RUST_BENCHMARK_REPORT.md) and [original rewrite report](HERRO_RUST_REWRITE_REPORT.md) remain historical records. Only a labelled startup-attribution correction was appended to the previous performance report; its original numbers and raw evidence were retained.

## Versions, cohorts and the measurement correction

| Version in this comparison | Identity |
|---|---|
| Previous Python (`python`, A) | Preserved pre-rewrite application at `..\herro-benchmark\legacy`. |
| Rust before this pass (`rust_before`, B) | **Previously optimized Rust**, frozen under this task's `rust-before`, including source and tests. Core SHA-256 `75602C95061869FEEA54D57B488A0357A5CF6F48B28FF308EE404F232C40217C`; hook `85AB662F97720FF08588DC5758D695CAF87EBF05E9780D127527EEBD137B2534`. This is not the original C49 Rust baseline. |
| New startup/history release (`rust`, C) | Core SHA-256 `5D20E48B928B236E67573E1F2236CA690C5845AA3DEF20804D1829AC2CF3FA0F`; hook `E24FFC0B3312E4D9D42AA0347686CC016AF157AB41A423A2715449CA1CD995BC`. Same qualified app binaries used for the corrected cohort and normal production restart. |

The initial `three-variant-full.json` cohort completed 18 sessions/90 dictations with valid text/profile/resource integrity. Its startup comparison was nevertheless **confounded by the preserved virtual-environment path**. Identical candidate code, model weights, settings and threads became Ready in approximately **6.2–6.6 seconds** through the canonical project path and **11.4–11.7 seconds** through a Documents mirror. Tracing on/off did not remove the difference. Import-stage measurements located extra time in Torch/Transformers imports, rather than weight loading or inference. These controls establish a path effect; they do not identify an antivirus or internal import mechanism.

The common benchmark driver was corrected for **all three versions**, using the same library lookup order: unchanged observation probe, selected historical/current application source, the canonical current `.venv/Lib/site-packages`, then interpreter defaults. Historical application source still takes precedence, and its loaded UI path/hash is attested. The seventh same-mirror control with canonical site-packages prepended became Ready in **6.911 seconds** with the same transcript digest. Its live exit metadata was absent; the separate resolution proof and parent command are recorded without inventing a missing audit.

| Artifact | Disposition |
|---|---|
| `pilot-three-variant.json` | Initial calibration; excluded from primary statistics. |
| `three-variant-full.json`, `confounded-main-audit.json` | Initial 18/90 preserved; startup/startup-CPU version attribution confounded. No approximately 47% code-only readiness claim. |
| `asr-path-control-final.json`, `measurement-correction.json`, `canonical-runtime-review.json` | Path control, correction and independent common-driver review. |
| `canonical-runtime-pilot.json` | Corrected six-clip calibration; excluded from primary statistics. |
| **`canonical-runtime-full.json`** | **Primary corrected 18-session/90-clip comparison.** |

The earlier performance pass's startup percentages also included frozen-mirror import-path cost, so its apparent readiness gain cannot all be credited to application code. Its CPU/memory/UI evidence is retained. The first original Python-versus-Rust benchmark used canonical runtime launch paths and was not affected in the same asymmetric way; this is not a blanket invalidation of all earlier measurements.

## Corrected whole-application results

Values are medians of six independent session values. The first clip is separate; warm metrics first take the median of four later clips in each session, then the median of those six session medians. Memory values use each session's mean over its fixed idle or one-second post-dictation window. CPU-seconds measure computation across the entire application process group, including exited children; they are not elapsed waiting seconds.

| Metric | Previous Python | Prior optimized Rust | New startup/history Rust |
|---|---:|---:|---:|
| First observed window paint | 2.437 s | 0.739 s | 0.656 s |
| All 300 history cards populated | 2.439 s | 3.033 s | 1.195 s |
| Fully ready, including model and history | 8.586 s | 7.744 s | 6.814 s |
| Startup CPU through Ready | 24.793 CPU-s | 26.053 CPU-s | 22.401 CPU-s |
| Startup CPU through the common two-second settling boundary | 26.211 CPU-s | 27.531 CPU-s | 23.781 CPU-s |
| First dictation, stop to observed paste | 0.733 s | 0.748 s | 0.757 s |
| Warm dictation, stop to observed paste | 0.692 s | 0.689 s | 0.695 s |
| Complete warm dictation CPU | 6.587 CPU-s | 6.488 CPU-s | 6.523 CPU-s |
| Private committed memory after dictation | 5.786 GiB | 5.645 GiB | 5.642 GiB |
| Aggregate resident working set after dictation | 3.236 GiB | 3.109 GiB | 3.104 GiB |
| Idle private committed memory | 5.640 GiB | 5.499 GiB | 5.510 GiB |
| Idle aggregate resident working set | 3.108 GiB | 2.988 GiB | 2.987 GiB |
| Idle CPU, percent of 16 logical processors | 0.00976% | 0.02604% | 0.01627% |

Against the prior optimized Rust release, full readiness improved by **0.930 seconds (12.0%)** and displaying the complete history improved by **1.838 seconds (60.6%)**. Against previous Python, the corresponding differences were **1.772 seconds (20.6%)** and **1.244 seconds (51.0%)**. The new version's warm paste median was approximately **6 ms slower** than prior optimized Rust, and complete warm CPU approximately **0.035 CPU-s higher**. Its post-dictation private commitment was only about **3 MiB lower**. These small differences do not support an additional transcription-speed, dictation-CPU or memory improvement claim for this pass. Idle CPU is tiny and noisy; the lower observed median is not a practical idle-efficiency guarantee.

| Session-level minimum–maximum | Previous Python | Prior optimized Rust | New startup/history Rust |
|---|---|---|---|
| Fully ready | 7.746–10.475 s | 7.458–9.183 s | 6.576–7.464 s |
| Complete displayed history | 2.317–2.947 s | 3.014–3.619 s | 1.170–1.434 s |
| Warm session-median paste | 0.687–2.040 s | 0.682–2.282 s | 0.690–0.976 s |
| Complete warm session-median CPU | 6.422–8.328 CPU-s | 6.422–6.693 CPU-s | 6.500–7.000 CPU-s |

Mean readiness was **8.669 / 8.095 / 6.945 seconds**, respectively. All six values, ranges and outliers remain in the raw/summary artifacts. With six sessions per version, a normally running PC and warm OS file caches, this is not statistical proof of a universal improvement across machines, cold boots or different speech. Private commitment is not physical RAM saved, and summed working sets can count shared pages more than once.

## What changed and what the measurements establish

**History rendering:** all 300 real history cards remain present, with selectable text, day grouping, search, scroll behavior and Copy/Review/Delete actions. The Qt adapter prepares replacement cards in a hidden staging container, performs bounded native layout work in yielding batches, and caches native text-height measurements with width, logical DPI, device-pixel ratio and layout direction in the key. Font/style changes invalidate the bounded cache. An old published view stays visible until its replacement is complete, and epoch checks cancel superseded searches/builds.

The matched component comparison found complete history rendering fall from **2.522 to 0.675 seconds (73.2%)**, CPU including settling from **2.641 to 0.703 CPU-s**, and the largest 20-ms timer gap from **107 to 77 ms**. These are component diagnostics; the primary real-app history improvement is the separate **3.033 to 1.195 seconds** above. Native database/RPC work was already small: 300-row history RPC median **1.149 ms**, followed by **0.405 ms** Python JSON decode. Storage/schema code was left unchanged. All 300 and all 2,565 returned rows matched the SQLite oracle in values and order.

**Child startup:** the native supervisor replaces computer-wide thread enumeration with a snapshot of the newly created child's threads. It still creates the child suspended, assigns it to the exact Windows Job before work, validates the held thread's owning process, and resumes it once. Failure paths reap the suspended child. Regression checks cover descendants, nested Jobs, quoted arguments/environment/working directory/pipes, and the virtual-environment launcher plus its base interpreter. The pinned stable Rust toolchain is retained; no nightly-only atomic Job-list API was introduced.

A same-binary, interleaved 20-launch `--version` probe measured thread discovery at **43.150 ms before / 0.077 ms after**, with total wrapper medians **67.507 / 24.447 ms**. This does **not** prove the historical 18-second stalls came from that routine. The rebuilt common benchmark host uses the new helper for **every version**, so common host speedup is not credited to the new app. The corrected main cohort's wrappers are approximately 30 ms for both Rust versions; application-owned child startup is a separate change. Primary startup remains launch-inclusive, with wrapper/child-stage decompositions retained as secondary evidence.

**Model startup:** the existing Python model adapter now instantiates the exact `ParakeetProcessor` declared by the pinned Bark model rather than generic processor discovery. A small controlled ABBA component comparison observed approximately **0.312 seconds** lower median readiness, with overlapping timings and only two observations per variant. Processor/extractor configuration, tokenizer/vocabulary, input tensor bytes/shapes/dtypes and transcript digest matched exactly. Model revision, CPU FP32 precision, eight/eight thread settings, warmup and weights remain unchanged. This component result is not a substitute for the corrected full-app comparison.

Opt-in startup metadata records native worker spawn/handshake/ready and model import/load/warmup stages without transcripts, audio or history. It defaults off in normal production, and invalid diagnostic destinations do not disable inference. Candidate benchmark tracing overhead is included where enabled. Several seconds of actual library/model initialization remain; the change is not instant startup. Existing Qt presentation and model integration remain thin Python adapters because those integrations require their current host runtimes.

## Protocol, qualification and preservation

The six balanced blocks are **ABC, BCA, CAB, CBA, ACB, BAC**. Each version appears in each block position twice. Fresh app processes use isolated full copies of the profile, the same fixed 11.585-second PCM sample and existing fake-audio capture route, and a separate external editor. Initial Home is visible and must populate all 300 cards before readiness; it is hidden for tray-use dictation/idle measurements. Fifteen seconds of idle follows readiness and settling. Physical microphone/speaking/shortcut latency and cold-boot storage are outside the recorded workload.

The unchanged probes observe stop-to-external-complete-text paste through the real recognizer, cleanup, history and guarded paste. Complete CPU extends command-to-done, including post-paste work. The Windows Job includes application UI, model and helper processes, including exited children; the editor/driver remain outside that measured Job. Resource sampling is approximately 25 ms. Final source, executable, canonical runtime, probe and audio identities are checked before/after collection; loaded UI source path/hash must match the selected version. All 90 complete pastes share SHA-256 `3E88B54F2AF45C11710AFD3D372AFF5BFC43266A6212E2C97E39243FC0A09033`.

Qualification passed **191 Rust release tests**, **168 Python checks**, **1,557 parity checks**, **22 native desktop checks**, and explicit Whisper English/automatic-language runtime checks. Nine benchmark-driver tests and strict Clippy passed after the common canonical-runtime correction. Native microphone/hands-free and full UI checks are separate from the fixed-audio benchmark; temporary controlled settings are not treated as proof for disabled features. The independent feature review resolved a DPI/device-pixel-ratio/layout-direction cache-key issue before freeze; no blocking findings remained. Physical movement between monitors with different scaling was not directly exercised by that reviewer.

Every main session retained original profile rows and added only its five test dictations to its isolated copy. Root restored the final release normally at **02:21:05.2970286 UTC**, core PID **40516**, without benchmark `PYTHONPATH` or startup-trace environment. Normal production showed **Ready · Bark 3.0 Pro / CPU FP32 (CUDA unavailable)**, all seven navigation pages and loaded history. Live readback retained **2,565 history rows, 14 dictionary rows, all six tables and settings bytes**. The autostart entry and Start Menu shortcut still target this qualified release.

The independent audit checked **178 frozen file identities**, all **90 external paste endpoints**, every original copied row/settings digest and graceful shutdown of all benchmark process groups. Of **24,245 resource samples**, **24,226** had complete memory readings; the 19 incomplete samples occurred only during shutdown/exit. Every idle and dictation memory sample was complete. Startup CPU was **14.0% lower through Ready** and **13.6% lower through the shared settling boundary**, corroborating the improvement beyond an earlier Ready cutoff. The raw slow samples in block four and candidate session 14 remain included.

Terminal evidence: `canonical-performance-audit.json`, `canonical-performance-summary.json`, `canonical-session_metrics.csv`, `release-qualification.json`, `profile-after-restart.json`, `production-restart.json`, and `agents/root_startup_history.json` in the evidence directory.

## Exact source and time accounting

This pass uses its complete `rust-before` source/**tests** snapshot, rather than borrowing the previous pass's incomplete test baseline. `startup-history-source-metrics.json` records exact file hashes and physical added/deleted lines. Blank/comment lines are included. **Zero additional original modules or lines were ported to Rust.**

| File category | Distinct changed files | Added lines | Deleted lines |
|---|---:|---:|---:|
| Rust application source, including embedded tests | 2 | 373 | 49 |
| Retained Python model/UI adapters | 3 | 148 | 21 |
| Common Rust benchmark support, including embedded tests | 1 | 91 | 3 |
| Standalone Python tests | 3 | 139 | 5 |
| Cargo manifest feature metadata | 1 | 1 | 1 |
| **Exact source/test/manifest total** | **10** | **752** | **79** |

Within the Rust application files, operational/instrumentation sections account for **+144/−48**, and the embedded supervisor tests **+229/−1**. The benchmark file separates **+39/−3 support operation** from **52 added test lines**. These sections share files and are not extra unique-file counts. Of operational Rust additions, 32 lines provide optional ASR timing metadata; source volume is not a performance measure. The Python test diffs are exact in this pass: Qt live tests **+103/−3**, Bark tests **+5/−2**, and new startup-profile tests **31 lines**. Root owns the common canonical-library driver correction; it is support work and no new application port.

Documentation consists of this new report, its README link, a labelled append-only correction to the prior performance report, and root's one-line NVIDIA build-spec processor-name correction. Evidence-only scripts, copied source fixtures and diagnostic harnesses are separate support artifacts; original source copies are not newly authored or ported Rust.

Seven subagents and the coordinator participated in this pass. Times are recorded intervals, with known between-phase waits excluded. Capacity interruptions with unknown boundaries remain included in the stated wall intervals; these are not measured CPU effort. The review agent explicitly recorded its active intervals instead. Agent times overlap and must not be summed into overall task duration.

| Agent | Work and Rust attribution for this pass | Recorded time |
|---|---|---:|
| `/root/toolchain_build` | Native child startup; operational Rust +112/-48, embedded tests +229/-1; manifest feature line separate | 10m 30.518s |
| `/root/asr` | Model startup and path controls; optional Rust diagnostics +32/-0; retained Python adapters/tests separate; evidence-only Rust harness 46 lines | 32m 11s across two phases |
| `/root/qt_adapter` | History adapter and tests; 0 Rust lines | 16m 39.886s |
| `/root/storage` | Database/transport profiling and order parity; 0 application edits | 2m 11s |
| `/root/targeting` | Independent feature-preservation review; 0 source edits | 7m 03s active; 7m 43s waiting excluded |
| `/root/native_qualification` | Four independent review/audit phases; 0 source edits | 30m 19s |
| `/root/migration_tools` | Protocol and partial final report; 0 Rust lines; exact capacity-failure transition unavailable | 9m 31.841s across protocol and observed final-phase bounds |
| `/root` | Integration, benchmark correction/collection, qualification and restoration; Rust support +39/-3 and 52 added embedded test lines; 0 new ports | 1h 16m 19.340s engineering wall time |

`startup-history-agent-intervals.json` contains the canonical receipts and grouping. The ASR path-control phase and native audit phases explicitly retain unknown capacity-interruption boundaries. The final documentation agent phase began at its observed **02:22:09 UTC** clock and was observed failed by **02:29:36 UTC**; its exact internal failure time is unknown. That 447-second observed wall interval is recorded separately from its 124.841-second protocol phase, excluding the intervening gap. Root completed final report, README and ledger publication after engineering acceptance; that administrative phase is recorded in `agents/root_startup_history_publication.json` and is separate from the 1h 16m engineering interval. No application source or measured binaries changed during publication.
