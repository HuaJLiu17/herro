# Herro UI redesign: matched regression benchmark

Measured November 3, 2026, completed November 4 at 03:19:53 UTC. The redesigned UI **does not pass a no-regressions assessment** in this local comparison. Median full readiness rose by 1.777 seconds, complete displayed-history readiness by 0.746 seconds, and startup computation by 5.3%. The memory increase is small, about 15 MiB while idle. Complete warm dictation CPU is effectively unchanged.

The redesigned production application has been restarted normally and verified Ready with Bark Pro CPU INT8. All 2,614 history records, 16 dictionary entries, six database tables and settings bytes match the pre-run production backup exactly. This benchmark did not change the product UI or roll it back.

## Comparison and method

This is a fresh comparison of the immediately pre-redesign UI with the deployed redesign, using the same current Rust executable and helper, ASR code, cleanup rules, canonical third-party Python library directory, model weights and copied profile. Only six Python presentation files differ. The old files come from the redesign's saved pre-edit snapshots, rather than Git HEAD or an earlier Rust architecture release.

Both variants use Bark Pro INT8 on CPU, matching the current user selection. The previous published startup/history report used FP32, so its absolute numbers are not a directly comparable baseline. The observation and resource-measurement methods are retained from that benchmark. The Rust driver gained explicit selection of the two Rust variants and INT8 backend validation; its sampling, observer, timing and preservation logic remain unchanged.

Six fresh sessions per UI and five fixed-audio dictations per session produced **12 sessions and 60 dictations**. The order is old/new, old/new, new/old, new/old, new/old, old/new. Each variant occupies each position equally. A separate two-session calibration is excluded. The main collection took 505.445 seconds (8 minutes 25.445 seconds).

Each session starts a normal visible Home and populates 300 real cards from an isolated copy of the full 2,614-row profile. Default layouts are retained: old 980×700 and new 1120×780, including their respective fonts and geometry. After readiness and a common two-second settling interval, Home is hidden for the existing tray-use workload, with 15 seconds of idle and five replays of the same 11.585-second sample. Real recognition, cleanup, history writes and guarded paste into a separate owned editor remain enabled. Physical microphone and shortcut latency are not measured. OS file caches are not flushed.

CPU accounting covers Herro's complete Windows Job, including UI, recognizer, hook and exited children. The editor and driver are outside that Job. CPU-seconds measure computation summed across cores, not elapsed waiting. Memory sampling is approximately 25 ms; private commitment is separate from resident working set. Summed working sets may count shared pages more than once. Idle CPU is Herro's CPU as a percentage of all 16 logical processors, not the total CPU usage of every app on the PC.

## Results

Values are medians across six sessions per UI. Warm CPU and paste latency first use the median of the four later clips in each session, then the median of those six values. All slow observations remain included.

| Metric | Previous UI | Redesigned UI | Change |
|---|---:|---:|---:|
| First observed window paint | 0.635 s | 1.026 s | +0.392 s / +61.7% |
| All 300 history cards populated, from launch | 1.209 s | 1.955 s | +0.746 s / +61.7% |
| History milestone after first paint | 0.580 s | 0.728 s | +0.148 s / +25.5% |
| Fully Ready, model and history included | 11.822 s | 13.599 s | +1.777 s / +15.0% |
| Startup CPU through Ready | 16.133 CPU-s | 16.991 CPU-s | +0.858 CPU-s / +5.3% |
| Startup CPU through common settling boundary | 17.477 CPU-s | 18.344 CPU-s | +0.867 CPU-s / +5.0% |
| Complete warm dictation CPU | 3.805 CPU-s | 3.798 CPU-s | −0.006 CPU-s / −0.2%, effectively unchanged |
| Idle CPU, percent of whole CPU capacity | 0.0130% | 0.0163% | +0.0033 percentage points; tiny and noisy |
| Idle private committed memory | 2,827.7 MiB | 2,842.6 MiB | +14.9 MiB / +0.53% |
| Idle summed resident working set | 1,980.1 MiB | 1,996.4 MiB | +16.3 MiB / +0.82% |
| Private committed memory after dictation | 2,994.7 MiB | 3,008.3 MiB | +13.6 MiB / +0.45% |
| Summed resident working set after dictation | 2,097.0 MiB | 2,113.5 MiB | +16.5 MiB / +0.79% |
| Warm stop-to-observed-paste latency | 402.8 ms | 410.9 ms | +8.1 ms / +2.0%; broad overlapping ranges |

The history-from-launch metric includes the time before first paint. The additional post-paint metric shows that the entire 0.746-second increase should not be described as history layout work alone. It is still a milestone difference, rather than an instrumented measurement of one rendering function.

| Session minimum–maximum | Previous UI | Redesigned UI |
|---|---:|---:|
| First paint | 0.607–0.665 s | 0.671–5.111 s |
| Complete history from launch | 1.175–1.345 s | 1.308–5.853 s |
| Fully Ready | 11.088–13.015 s | 11.335–16.276 s |
| Startup CPU through Ready | 15.225–17.399 CPU-s | 15.945–22.406 CPU-s |
| Complete warm session-median CPU | 3.711–4.680 CPU-s | 3.773–3.859 CPU-s |
| Warm session-median paste | 399.3–884.7 ms | 404.4–526.8 ms |

The matched cohort supports a startup/history regression finding on this PC, including worse launch tails. It does not identify a particular font, widget or operating-system mechanism as the cause. The approximately 15 MiB memory increase is consistent across sessions. Warm CPU and idle CPU do not show a practically significant change here. Six sessions per UI and normally operating Windows do not establish universal or cold-boot performance, and this is not a stress test for a long-term memory leak.

## Integrity and evidence

All 60 external complete pastes have SHA-256 `e858df40fea98db684caa0a5ee0e19b4f7de7a62b7028bfa8fc8eab2a7a38823`. Every copied session preserved its original profile rows and settings and added exactly five dictations. All app Jobs exited gracefully with zero remaining owned processes. Of 16,913 resource samples, 17 had incomplete memory reads, all during shutdown/exit. Every idle, clip and post-dictation memory window was complete.

The selected source, executable, probe and sample identities match before and after collection. Both variants use core SHA-256 `6a792ab977e55fede2a0a57b8c149e9077a5db368f06e276e55b01896f629dc9`. INT8 weights match `4a30dccae0b53eb2c11f7f39883b67ea90367d71a2ab3836a07c4f491e1c8b12` before and after. The normal production executable retains that same core hash. The benchmark driver passed ten release tests, strict release Clippy, and formatting checks.

Evidence directory: `C:\Users\Hua\Documents\Codex\2026-11-03\herro-ui-regression`.

- `experiment-plan.json`: source-only comparison, shared runtime/model and workload.
- `main.json`, `main-runs/`: primary cohort and all raw session/resource/event records.
- `summary.json`, `session-metrics.csv`, `summarize.ps1`: aggregation and reproducible calculations.
- `pilot.json`: excluded calibration.
- `production-before-runs.json`, `production-after-runs.json`, `production-restart.json`: backup, exact preservation and restart.
- `driver-tests.txt`, `driver-clippy.txt`, `driver-build.txt`: benchmark support validation.

No application Rust source was ported or rewritten in this pass. Product presentation code was not modified during collection. Only benchmark support and this report changed.
