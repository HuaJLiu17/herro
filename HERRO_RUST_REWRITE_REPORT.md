# Herro Rust rewrite report

**Report snapshot: 2026-11-02T22:01:13Z. The Rust architecture is implemented, qualified and activated.**
The final startup-fixed candidate was activated at 2026-11-02T21:52:42.4698786Z and actual production readback passed at 2026-11-02T21:54:02.0736312+00:00. The window reports Ready · Bark 3.0 Pro / CPU FP32 (CUDA unavailable), with all seven navigation pages and existing Mouse Forward instructions. Startup stayed unpaused with zero operation failures over 77.003 seconds. Both Start Menu and sign-in entries target Rust. All 2565 history rows, 14 dictionary rows, all six tables and settings bytes were preserved.

The implementation moves application coordination, capture, text rules, persistence, shortcuts and Windows delivery into Rust. Existing Qt widgets remain presentation adapters, and Bark/optional Whisper remain local Python inference workers. See the [architecture](HERRO_RUST_ARCHITECTURE.md) and [migration plan](HERRO_RUST_MIGRATION_PLAN.md) for the exact boundaries and acceptance requirements.

## Current measured scope

| Measure | Snapshot count |
|---|---:|
| Distinct current Rust source files | 39 |
| Original source paths with declared completed port spans | 20 |
| Original files with whole physical-line coverage | 12 |
| Original files with partial physical-line coverage | 8 |
| Deduplicated original physical source lines covered | 3653 |
| Retained baseline Python files deleted | 0 |
| Non-Rust mapping/fixture/manifest files | 5 |
| Canonical agents with timed receipts | 21 |

| Current Rust category | Physical lines | Code lines excluding blanks and comment-only lines |
|---|---:|---:|
| Application production | 11654 | 10680 |
| Support production | 3355 | 3230 |
| Rust tests | 4551 | 4308 |
| Total Rust | 19560 | 18218 |

Support includes build.rs and migration/qualification executables. The XML manifest, Python Unicode mapping and JSON fixtures are data, not Rust code. Original physical-line coverage includes comments and represents mapped functionality, not one-to-one translation. Legacy Python, Qt/model integration and rollback sources remain; retained files are not reported as deleted or wholly rewritten merely because they were touched.

## Qualified release evidence

| Check | Result |
|---|---:|
| Native release integration | 22 passed / 0 failed |
| Rust release unit/integration tests | 176 passed; 7 routine ignored |
| Python/Rust release parity | 1557 passed / 0 failed |
| Current-release Qt integration | 5 passed, included in Python total |
| Python compatibility, including release Qt | 157 passed |

release-qualification.json identifies core SHA-256 `C49AA2F59E8031D4F3178488F6280CCAC0D64C59AA6E6D3EB1A0837897700773` and hook SHA-256 `895257E951365375231D7FA4658EE388E65E947791E7E031898205FE527C8A33`; both match the current files. The nearest-field failure was traced to the owned test editor blocking Windows/COM message processing. Correcting that test fixture restored the actual-core check; production focus guards and deadlines were retained. This is not an overall speed or personal recognition-accuracy claim.
The first real-profile activation also exposed startup heartbeats being delayed by large history rendering. The final implementation gates input until the interface is ready, arms liveness checks afterward, and batches history cards through Qt timers with cancellation epochs. The full copied profile and final production window passed startup checks. Earlier failed candidates and receipts remain archived; they are not substituted for the final matching release evidence.

Qualification limits remain: multi-monitor/DPI hardware combinations were not exhaustive, elevated apps remain subject to Windows input restrictions, no personal voice corpus was run, and live mute testing used an owned silent playback session. Earlier failed receipts are retained as evidence of the diagnosis.

## Per-agent observed intervals

All intervals below are UTC on November 2, 2026. Durations union overlapping receipts for the same actual agent and use explicit runs/task_intervals when supplied. Gaps between assignments are excluded. Raw receipts retain fractional elapsed values; this table displays whole seconds. Different agents ran concurrently: neither their times nor their overlapping source/file contributions may be added as total rewrite time or ownership.

| Actual agent | Role | Recorded assigned time | Full recorded UTC intervals | Original covered lines* | Distinct current Rust references* |
|---|---|---:|---|---:|---:|
| /root | Coordinator, integration, preservation and release | 02:10:35 | 19:50:38–22:01:13 | 694 | 7 |
| /root/accuracy | Corpus backend and controlled audio QA | 00:16:37 | 20:01:31–20:10:55; 20:12:31–20:13:21; 20:36:37–20:43:00 | 93 | 2 |
| /root/asr | Speech IPC, model worker and Whisper parity | 00:35:51 | 19:52:54–20:21:23; 20:23:32–20:27:23; 20:41:46–20:45:17 | 170 | 3 |
| /root/asr/numeric_parity | Numeric/audio oracle parity | 00:01:58 | 20:17:22–20:19:20 | 0 | 1 |
| /root/capture | Native microphone, pre-roll and cues | 00:18:01 | 19:53:11–20:11:12 | 235 | 1 |
| /root/cleanup | Deterministic cleanup port | 00:17:24 | 19:52:14–20:09:38 | 231 | 2 |
| /root/cleanup_port | Cleanup assistance and review | 00:02:55 | 20:06:37–20:09:32 | 0 | 1 |
| /root/clipboard_mute | Clipboard/input and async cancellation | 00:22:24 | 19:53:38–20:12:48; 20:36:28–20:39:42 | 77 | 1 |
| /root/clipboard_mute/mute_native | Native audio-session muting | 00:03:13 | 20:07:00–20:10:13 | 137 | 1 |
| /root/context_learning | Text fitting, learning/countdown and scoring | 00:20:34 | 19:52:32–20:13:06 | 208 | 3 |
| /root/hooks | Shortcut state and native hook helper | 00:27:42 | 19:53:17–20:19:49; 20:24:55–20:26:05 | 540 | 4 |
| /root/migration_tools | Build/rollback, accounting and documentation | 00:52:27 | 19:58:26–20:07:27; 20:19:22–20:33:38; 21:07:04–21:10:38; 21:22:33–21:30:00; 21:38:05–21:51:14; 21:54:53–21:59:53 | 0 | 1 |
| /root/native_qualification | Controlled native desktop qualification | 01:20:12 | 20:14:38–21:33:46; 21:51:11–21:52:15 | 0 | 1 |
| /root/parity | Independent Python/Rust and release oracle | 00:09:20 | 19:58:11–20:04:20; 20:10:35–20:11:29; 20:48:25–20:50:42 | 0 | 0 |
| /root/qt_adapter | Qt view bridge and UI integration | 00:29:14 | 19:53:58–20:12:22; 20:20:38–20:23:48; 21:42:32–21:50:12 | 0 | 0 |
| /root/qt_adapter/accuracy_view | Accuracy page view adapter | 00:01:37 | 20:05:26–20:07:03 | 0 | 0 |
| /root/storage | SQLite/settings compatibility | 00:17:50 | 19:52:43–20:09:35; 20:17:55–20:18:53 | 343 | 2 |
| /root/supervisor | Profile gate, child containment and launchers | 00:16:51 | 19:59:33–20:12:07; 20:23:39–20:27:56 | 0 | 1 |
| /root/targeting | UI Automation, spelling and pointer routing | 00:34:27 | 19:53:29–20:11:30; 20:12:25–20:13:12; 20:36:19–20:38:43; 21:14:33–21:17:31; 21:21:46–21:32:03 | 657 | 2 |
| /root/toolchain_build | Toolchain, session gate, review, IPC and async delivery | 00:23:28 | 19:59:10–20:01:21; 20:02:17–20:04:04; 20:08:51–20:15:35; 20:36:14–20:42:39; 21:42:43–21:49:04 | 143 | 4 |
| /root/writing | Writing/snippets, fidelity and app/site rules | 00:18:34 | 19:52:23–20:10:57 | 280 | 4 |

*Per-agent source spans are deduplicated within that agent, but may overlap another agent. Rust references are existing files explicitly referenced by the receipts for that agent, including tests/support and follow-up edits; they are not exclusive file ownership or an additive rewrite count. Only the aggregate table above deduplicates across all agents. Two attempted child slots, native_hook and spell, produced no implementation or measured assignment interval and are excluded from participating-agent totals.

Overall recorded rewrite wall time is 02:10:35, from 2026-11-02T19:50:38Z to 2026-11-02T22:01:13Z, sourced from the final root receipt. Agent intervals include implementation, integration, tests and waits within assignments; idle gaps between separate assignments are excluded. They overlap and must not be added as wall time. Raw fractional durations are retained in the JSON receipts. Native QA includes its separate startup-fixed requalification interval; no additional original port was claimed for that follow-up.

## Accounting and preservation checks

The independent accounting audit found 0 duplicate Rust paths, 0 duplicate original paths and 0 duplicate canonical agent rows. A separate source-span union reproduced 3653 covered original lines; application/support/test categories reconcile exactly to the Rust totals. Unrecognized source claims: 0. Follow-up aliases and overlapping progress/final receipts are reconciled through metrics-config.json without changing the originals.

The initial preserved profile had 2564 history rows. The owner continued using the legacy app during the rewrite and added one row. Cutover used a fresh 2565-row snapshot. Final strict readback contains 2565 history rows and 14 dictionary rows, every value in all six tables matches the fresh activation backup, and settings bytes are identical. The original-retention comparison separately proves all initial rows plus the owner addition remain. No older database was restored.

retained-model-source-verification.json confirms the original Bark/Whisper adapters and third-party notices are byte-identical. launchers-before-activation.json retains the old launch entries; production-final-readback.json verifies the current direct Rust targets and --background sign-in argument. Preserved settings include Mouse Forward, Bark Pro, automatic language, the requested GPU selection with reported CPU fallback, and launch at sign-in. No personal dictation test or voice-accuracy claim was made.

Evidence root: `C:\Users\Hua\Documents\Codex\2026-11-02\herro-rust-rewrite`. Authoritative inputs are `source-baseline.json`, `before/`, `agents/*.json`, `metrics-config.json`, `rewrite-metrics-final.json` and `report-accounting-audit.json`. Rust source totals are recomputed from the current crates tree; original line numbers always refer to the preserved baseline. Final qualification must identify the actual executable hashes.

## Final adoption evidence

- [Release qualification](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/release-qualification.json): matching final executable hashes, tests and limitations.
- [Final activation](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/activation-startup-fixed/activation.json): Rust launcher ownership and fresh-profile backup.
- [Actual production readback](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/production-final-readback.json): Ready model, seven pages, healthy startup, process tree and launch entries.
- [Exact latest-profile verification](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/profile-final-after-activation-exact.json): all six tables and settings bytes retained.
- [Original rows retained](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/profile-final-original-retained.json): initial history plus the owner-created addition.
- [Measured source/time report](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/rewrite-metrics-final.json) and [independent accounting audit](C:/Users/Hua/Documents/Codex/2026-11-02/herro-rust-rewrite/report-accounting-audit.json): deduplicated files/spans and actual agent intervals.
