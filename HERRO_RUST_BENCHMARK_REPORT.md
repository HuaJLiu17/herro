# Herro Rust versus previous Python: measured performance

Measured November 2, 2026, on Hua's Windows PC. The deployed Rust application was restored after the measurements and visually verified Ready with the original profile.

## Result

This benchmark does **not** support describing the Rust architecture as an overall performance upgrade on this machine. Warm dictation latency is effectively unchanged. Typical startup and the first observed window paint are slower, and complete dictation CPU work is higher. Memory results are mixed: aggregate resident working set is slightly lower, while private committed memory is higher.

The comparison uses the actual deployed Rust executable and the exact preserved source from before the rewrite. It compares the complete applications, including their Python model/UI processes and shortcut helpers. It is not a Rust-language microbenchmark.

## Main results: normal tray use

Six fresh application sessions per version, five dictations per session: **30 dictations per version, 60 successful observed pastes total**. Every paste had the same complete 166-character text digest. The main Home window was visible during normal startup and hidden during the dictation/idle measurements. The target editor ran in a separate process.

Values below are medians of six session values. Warm latency and CPU first take the median of the four warm clips within each session; the first clip is reported separately. Lower is better for these metrics. Percentage changes are descriptive observations, not claims of statistical significance.

| Metric | Previous Python | Rust architecture | Observed Rust change |
|---|---:|---:|---|
| First observed window paint | 3.081 s | 9.617 s | 6.536 s later; 212% longer |
| Fully ready for dictation, including model and history | 11.662 s | 13.166 s | 1.504 s later; 12.9% longer |
| All 300 displayed history cards populated | 3.084 s | 13.165 s | 10.081 s later |
| First dictation, stop to observed paste | 1.257 s | 1.461 s | 204 ms longer; 16.3% |
| Warm dictation, stop to observed paste | 1.261 s | 1.284 s | 23 ms longer; no consistent speed win |
| Complete warm-dictation CPU work | 6.684 CPU-seconds | 7.199 CPU-seconds | 7.7% more CPU work |
| Idle CPU, fraction of the whole 16-logical-processor machine | 0.0130% | 0.0065% | Lower combined median, but tiny and inconsistent between batches |
| Private committed memory after dictation | 5.779 GiB | 6.089 GiB | 0.309 GiB more; 5.4% higher |
| Aggregate resident working set after dictation | 3.220 GiB | 3.095 GiB | 0.124 GiB lower; 3.9% lower |

CPU-seconds sum CPU execution across all cores and measured child processes; they are an amount of processing, not elapsed time. The complete-clip CPU window runs from the dictation command through observed delivery and the clipboard/UI settling period, rather than ending before post-paste work.

Private committed memory is memory Windows has committed privately for the processes; it need not all be resident in physical RAM. Working set measures resident pages, but summing processes can count shared pages more than once. Therefore the lower working-set sum is **not proof of an equivalent amount of unique physical RAM saved**. Definitions follow [Microsoft's process memory counters](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex).

The idle difference is only about **0.0065 percentage points** of total machine CPU. Its direction reversed between the two collection batches. It is not evidence of a meaningful practical idle-CPU improvement.

## Variation and why averages alone would mislead

Fully ready startup ranged from **9.619 to 27.959 seconds for Python**, and **10.982 to 13.611 seconds for Rust**. One unusually slow Python launch would make a mean-only comparison look favorable to Rust. The median shows that the typical Python launch in this test was faster. Rust's observed range was narrower, but six launches do not establish a general tail-latency guarantee.

Both applications became substantially faster in the confirmation batch, with no application, model, source, or measurement-protocol change:

| Collection block | Python warm latency | Rust warm latency |
|---|---:|---:|
| Initial ABBA block 1 | 1.307 s | 1.381 s |
| Initial ABBA block 2 | 1.391 s | 1.326 s |
| Confirmation ABBA block | 0.716 s | 0.727 s |

Each row summarizes the two session medians per version within that four-launch block. Rust-minus-Python differences were **+73.9 ms, -65.8 ms and +11.3 ms**. There is no consistent warm-latency winner. The shared batch shift is larger than the version difference; its cause was not established and must not be attributed to Rust. Background Windows and other desktop activity were not eliminated, and no unrelated applications were stopped.

Complete warm-clip CPU work was higher for Rust in all three blocks. Exploratory bootstrap calculations are retained in the audit, but the shared time/batch shift violates the simple stationary-sample assumption; the report does not use those intervals to make a precise general speed claim.

## Test conditions and boundaries

- AMD Ryzen 7 7800X3D, eight physical cores / 16 logical processors; 32 GB installed RAM; Windows 11 Pro, build 26300.
- Same installed virtual environment, byte-identical Bark recognizer source, model files, **Bark 3.0 Pro / CPU FP32**, language setting and one-second silent model warm-up. The requested GPU setting fell back to CPU on this machine in both versions.
- Exact pre-rewrite Python source mirror, verified by hashes; the current compatibility launcher was not substituted for the old app. Model and virtual-environment junctions point to the same installed files.
- Same copied profile for every session: 2,565 original history entries and 14 dictionary entries. Each successful session appended exactly five synthetic test entries to its own copy.
- Same **11.585-second mono PCM16 WAV** through each version's original `HERRO_FAKE_AUDIO` recording path. No replacement recognizer or recorder implementation was introduced.
- Actual normal application entry points and Windows Qt UI, with 300 populated history cards. No offscreen or RPC-only surrogate was used for these measurements.
- Startup clock starts at process creation, after the common external editor has been initialized. First paint is an observed Qt paint event, not a display-compositor measurement. Combined Ready requires the populated history and the actual warmed speech model's Ready status.
- Dictation latency starts immediately before the frontend recording-stop call/queue and ends at the external editor's original complete-text `textChanged` timestamp. Later hash/history validation does not move that endpoint.
- A synthetic 400 ms capture hold supplies the complete prerecorded clip. **Physical shortcut delivery, live microphone opening and the actual speaking interval are excluded.** Recognition, cleanup, history persistence, clipboard/input delivery and real UI work remain active.
- Identical temporary overrides: automatic pasting and clipboard restoration enabled; smart target selection, nearby-text fitting, AI context, sounds, audio muting and correction learning disabled; F24 test shortcut; sign-in startup disabled. Actual preferences were never changed. Restore Original's configured helper was retained in the process layout.
- Fresh processes with the existing Windows file cache retained. This is **not a cold-boot or cold-storage benchmark**.
- Balanced order: Python, Rust, Rust, Python, repeated three times. The last block was added after the optional Home-open trial failed, preserving the original total of six main sessions / 30 clips per version. All successful main sessions and the failed optional attempt remain in the evidence.

## Resource accounting and integrity

The Rust driver contains each measured application in its own Windows Job. CPU uses the Job's cumulative user plus kernel execution time, including children that exit between samples. RAM samples query the Job's exact current process membership. The external editor and driver are excluded from application resource totals. Counting only `herro.exe` would omit the model and Qt workers and would be misleading. The accounting definition follows [Microsoft's Job counters](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_accounting_information).

An independent review verified all **60 external endpoint timestamps and complete-text hashes**, plus nonce, token and process identity. Of **18,403 samples**, **18,392 had complete RAM readings**; all 11 incomplete samples occurred during Rust shutdown/exited phases. Every idle and dictation memory sample was complete. There were no CPU, memory-read, discovery, timestamp-order or measured-Job editor-membership errors. A small 31.25–93.75 ms Rust exit-accounting residual is retained in the audit rather than hidden.

All measured app and external-editor Jobs ended gracefully with zero remaining processes. The deployed executable remained unchanged:

```text
c49aa2f59e8031d4f3178488f6280ccac0d64c59aa6e6d3eb1a0837897700773
```

The benchmark added support tooling and Job measurement/cleanup helpers. It did not optimize the application between measurements or rebuild/replace the deployed executable to improve its results.

## Failed optional Home-open trial

The first Python trial with Home left visible recognized the sample in **1.190 seconds** and saved the expected history entry, but the separate editor recorded **no text change before the approximately 60-second timeout**. No successful paste latency exists for this attempt. The planned matched Home-open comparison was stopped and remains **failed/incomplete**.

The preserved code schedules Ctrl+V after 40 ms and clipboard restoration after 600 ms, then synchronously redraws visible history. Delayed callbacks and clipboard restoration are consistent with the observation, but their exact execution order was not measured. **The root cause is unproven.** The old app was not repaired or tuned to make the benchmark pass. See the [read-only failure diagnosis](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/visible-failure-diagnosis.json).

Two earlier calibration pilots safely refused capture when Windows did not grant the editor foreground focus. A third calibration pilot passed with the separate editor. All three are retained and excluded from the main timing comparison.

## Restoration and evidence

The unchanged Rust app was restarted with the real profile after collection. Its window was visually verified **Ready · Bark 3.0 Pro / CPU FP32 (CUDA unavailable)**, with Mouse Forward and 2,565 history entries. Read-only comparisons before restart and an independent SQLite/settings comparison confirmed all six actual-profile tables and settings bytes match the pre-benchmark snapshot.

- [Combined metric summary](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/combined-summary.json)
- [Metric CSV, including ranges](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/metrics.csv)
- [All session values](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/sessions.csv)
- [Independent raw-data audit](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/combined-audit.json)
- [Initial eight main sessions](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/tray-full.json)
- [Four confirmation sessions](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/tray-confirmation.json)
- [Uncensored Home-open failure](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/home-visible-full.json)
- [Actual-profile preservation](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/production-profile-after-benchmark.json)
- [Normal app restart and Ready verification](C:/Users/Hua/Documents/Codex/2026-11-02/herro-benchmark/production-restart.json)

The per-session artifact directories contain raw 25 ms resource samples, probe events, external-editor events, source identities, copied-profile checks and cleanup receipts. No private history text is emitted into the benchmark summaries.

## Reproducing the main workload

Quit Herro first and reserve the desktop: the owned editor takes focus and the application sends its normal paste keys. The profile template and exact old-source mirror from this run are already retained under the evidence directory. Use a new output filename for each invocation.

```powershell
$env:HERRO_BENCH_HIDE_HOME = '1'
& 'C:\Users\Hua\Projects\Herro\target\release\herro-benchmark.exe' `
  --project-root 'C:\Users\Hua\Projects\Herro' `
  --legacy-root 'C:\Users\Hua\Documents\Codex\2026-11-02\herro-benchmark\legacy' `
  --profile-template 'C:\Users\Hua\Documents\Codex\2026-11-02\herro-benchmark\profile-template' `
  --probe-dir 'C:\Users\Hua\Projects\Herro\tools\benchmark_probe' `
  --sample 'C:\Users\Hua\Projects\Herro\tools\sample.wav' `
  --output 'C:\Users\Hua\Documents\Codex\2026-11-02\herro-benchmark\rerun-tray.json' `
  --runs 6 --clips 5 --idle-seconds 15
```

This reproduces the workload and measurement boundaries, not the exact Windows background state. The deployed production app must be restarted after a manual rerun. Build only the benchmark binary with `cargo build -p herro-desktop --bin herro-benchmark --release --locked` when changing measurement support; the production executable has its own qualification identity.
