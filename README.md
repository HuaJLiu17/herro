# Herro

Local push-to-talk dictation for Windows. Hold a key, talk, let go: the text is pasted
wherever your cursor is. Speech recognition runs on your machine with **Bark 3.0 Pro** for English,
with optional **Whisper Turbo** for broader multilingual dictation. Cleanup uses local rules,
your dictionary and snippets. No writing model or writing-model server runs.

Inspired by Pat Simmons' [murmur-youtube](https://github.com/per-simmons/murmur-youtube) (macOS / Swift).
Herro combines a Rust application core and Windows adapters with the existing Qt
interface and local Python speech runtimes:

```
hotkey -> mic -> local speech recognition -> ordinary cleanup + dictionary + snippets -> fit to cursor -> paste or review
```

## Rust architecture

The [Rust architecture](HERRO_RUST_ARCHITECTURE.md) maps the implementation:
`herro-core` supplies text, shortcut, session, speech and learning rules;
`herro-desktop` owns application coordination, capture, Windows integration,
storage and child processes. Qt is a view adapter and Python performs Bark or
optional Whisper inference in a separate local worker. The original controller
and source remain available for compatible rollback and parity testing.

The [migration plan](HERRO_RUST_MIGRATION_PLAN.md) specifies implementation stages,
compatibility checks, live Windows qualification, preservation checks, rollback,
and per-agent file/line/time accounting. At the original rewrite activation,
176 Rust release tests, 1,557 release parity checks, 22 native checks
and 157 Python checks, including five Qt checks against the release executable,
passed. The actual production window reports Bark 3.0 Pro on CPU FP32, with all
seven pages and the existing Mouse Forward shortcut intact. Final readback
preserved all 2,565 history rows, 14 dictionary rows, all six tables and settings
bytes. The owner-created history addition during the rewrite was retained.

The [rewrite report](HERRO_RUST_REWRITE_REPORT.md) records the migration's aggregate
file/line counts, full per-agent time intervals, final qualification/adoption
receipts and measured limitations. Earlier failed candidates and the fixed
startup-heartbeat/history-render issue remain documented as history.

The [performance benchmark](HERRO_RUST_BENCHMARK_REPORT.md) compares the deployed
Rust app with the preserved previous Python app. It found no consistent warm
dictation speed improvement on this PC; startup, memory and CPU tradeoffs are
reported with the full process tree and retained raw measurements.

The subsequent [performance fixes report](HERRO_RUST_PERFORMANCE_FIX_REPORT.md)
records a balanced comparison of previous Python, frozen Rust and the optimized
release across 18 sessions and 90 matching dictations. The optimized release uses
less complete dictation CPU and private memory commitment than frozen Rust;
warm latency changes are small, idle CPU did not improve, and startup outliers
remain documented with launch-wrapper and model-ready delays distinguished.
The fixes are qualified and deployed with the original profile intact.

The [startup and history report](HERRO_STARTUP_HISTORY_REPORT.md) records the next
qualified release: 12.0% faster readiness and 60.6% faster history loading than
the prior optimized Rust version, with unchanged profile data. Its corrected
18-session comparison uses one canonical library path for all versions and
explains the import-path bias in the earlier startup comparison.

`Herro.pyw` and `python -m herro` delegate to `target/release/herro.exe` when that
binary exists. Without a release binary they use the retained Python controller.
Pass `--legacy` or set `HERRO_LEGACY=1` to select that compatible controller
explicitly. Both launch paths share the same profile instance gate.

The [correction and lower RAM report](HERRO_CORRECTION_AND_LOW_RAM_REPORT.md) records the
November 3 shared Windows correction-detector repair and local **Bark Pro INT8** option.
Select **Bark 3.0 Pro INT8 (CPU, lower RAM)** in Settings after explicitly preparing
its verified cache with `python tools/prepare_bark_int8.py`. This CPU option loads
quantized weights directly and keeps the original Pro selection available.

## Use it

The interface uses a Wispr Flow-inspired light/dark design with bundled Figtree
and EB Garamond fonts, a compact recording indicator, and matching correction
pop-ups. It follows your saved appearance preference and retains Herro's seven
pages, local data, shortcuts, and correction controls. Font licenses are in
`icons/fonts/` and [third-party notices](THIRD_PARTY_NOTICES.txt).

Use the sun/moon button beside Settings to switch between light and dark.
Settings → Appearance also offers System to follow Windows. The choice applies
immediately and is saved across restarts.

The [UI performance fixes report](HERRO_UI_PERFORMANCE_FIX_REPORT.md) records
the matched startup/history benchmarks, identical-design checks and exact
profile verification for the optimized interface.

| Action | How |
|---|---|
| Dictate | Hold **Right Ctrl**, speak, release |
| Hands-free | Double-tap **Right Ctrl**, speak, tap again to finish |
| Cancel | **Esc** while recording |
| Open window | Tray icon (click) or Start Menu → Herro |

Pressing another key while the shortcut is held (e.g. Right Ctrl+C) is treated as a normal shortcut and
does not dictate.

## Cleanup and review

**Writing** controls Standard cleanup or Verbatim mode, nearby-field reading, automatic pasting,
app-specific cleanup modes and correction learning. Standard mode removes optional fillers and
repetitions, applies dictionary aliases, and recognizes clear spoken lists and paragraph cues.
Verbatim preserves the recognized wording and skips cleanup/snippets. Turning automatic pasting
off sends dictation to Scratchpad for manual review.

Standard mode formats spoken numbers as digits, including American grouped forms:
“one twenty-five” and “one hundred twenty-five” become `125`, “thousand fifty”
becomes `1050`, and “twelve hundred” becomes `1200`. Both “point” and “dot”
introduce decimals: “one point two five” becomes `1.25` and “point zero five”
becomes `0.05`. Explicit decimal zeros are retained. Verbatim, saved dictionary
terms, snippet text, links and email addresses keep their exact wording.

Money, percentages and explicit ratios are also formatted: “twelve dollars and
fifty cents” becomes `$12.50`, “twenty-five percent” becomes `25%`, and “one out of
four” becomes `1/4`. Fraction ratios retain their spoken numerator and denominator
instead of being reduced or converted to a decimal.

Named fractions such as “one fourth,” “three quarters” and “two thirds” become
`1/4`, `3/4` and `2/3`. Spoken arithmetic uses spaced operators: “one plus one”
becomes `1 + 1`, “one divided by one” becomes `1 / 1`, and “one multiplied by
one” becomes `1 x 1`. “Thirteen minus fifty” becomes `13 - 50`, while “negative
fifty” stays `-50`. Expressions are formatted without evaluating their result.

**Snippets** stores distinctive spoken triggers and exact multiline plain text, such as a signature.
URLs, email addresses and snippet contents retain their exact wording. Snippets are plain text.

**Scratchpad** keeps original and result side by side for manual editing, copying, comparing changes,
undo and explicitly remembering a misheard word in the local dictionary. History Review opens
those versions again. AI rewrites, translation, reply drafting, tone generation and voice editing
were removed with the writing models on October 28, 2026.

### Correction learning

After Herro pastes up to 1,000 characters, it can watch that same active field for up to 45 seconds
for a small correction to its own recent text. It stops when you change fields or start another
dictation. It does not log arbitrary keystrokes or scan unrelated apps. Scratchpad also recognizes
small edits you make to its result. Corrections must settle briefly before an offer appears. Browser spaces and line breaks are normalized for matching, and learning reads the focused field independently of caret position. Temporary accessibility read errors are retried within the observation window.

On the screen under the pointer, a **Remember “misheard” → “correct”?** panel shows a visible **10-second countdown**, a
**Remember now** button and a **Deny** button. Expiry saves the phrase locally. Deny or closing the
panel suppresses the same pair in that scope. Pausing, disabling learning or quitting cancels a
pending offer. Hidden or suspended intervals do not consume the countdown.

Terms learned after a paste apply to that app or identified website. Scratchpad corrections without
an app scope can apply across apps. Configure the countdown from 5 to 60 seconds and forget terms
under Writing. This learns dictionary aliases, not neural-model weights.

The configurable **Ctrl + Alt + Backspace** shortcut restores the last original wording only if its
field, caret and surrounding text still match; otherwise the original opens for review.

### Context and accuracy

Nearby-field text and a bounded pass over active-window labels support text fitting and app/site
vocabulary scope. No screenshots, browser history access or external service are used. Password
fields are excluded. What can be read depends on each app's Windows accessibility support.

**Accuracy** lets you explicitly record or import WAV samples, enter intended text and test Bark or
compare it with optional Whisper. Audio and reports stay in `%APPDATA%\Herro\accuracy`. Samples
are saved only when you choose Save. The report measures raw recognition, ordinary cleanup and
processing latency; it never switches the active speech model. A useful personal comparison needs
20–30 varied samples from your own voice and microphone. Synthetic tests do not establish that accuracy.

The CLI equivalent is `python tools/accuracy.py corpus.json --receipt comparison.json`.

Whisper Turbo is optional: run `tools/install_whisper.ps1`, then select it in Settings. Language
can be detected automatically or chosen explicitly. It currently uses CPU int8, including on an
NVIDIA PC. Bark remains the default English recognizer.

### Where the text goes

Herro looks at where your mouse pointer is when you start talking:

1. **Already typing?** If the app you're using on the pointer's screen has a text field focused, the text goes there.
2. **Otherwise**, Herro takes the window under the pointer (or, over the desktop or taskbar, the top
   window on that screen), finds its text fields with Windows UI Automation, and picks the one closest to
   the pointer (the innermost one if the pointer is inside several). Herro focuses it, moves the caret to
   the end so nothing gets replaced, and pastes.
3. **Clicked somewhere else while talking?** The text field you clicked into wins.
4. **No text fields visible** (terminals, games, remote desktops): Herro brings that window forward and
   pastes, and the app puts the text wherever its own caret is.

On multi-monitor setups this means the screen your pointer is on decides where dictation goes.
Turn it off in Settings (“If I'm not typing in a text field, use the one nearest my mouse pointer”)
to always paste into whatever has keyboard focus. Windows doesn't let Herro look inside apps running as
administrator; for those Herro pastes into the current focus.

### Fitting into what you already wrote

Before pasting, Herro reads a few hundred characters around the caret (never password fields) and adjusts
the dictation so it reads as part of that text:

- **Mid-sentence** (including when you select a few words and re-dictate them): the first word is lowercased
  if it's an ordinary word ("Some words" → "some words"), and the model's closing period is dropped when the
  sentence carries on. Names, acronyms, "I" and your dictionary words keep their capitals; the Windows spell
  checker tells ordinary words ("quick") from names ("Claude").
- **After a finished sentence or at the start of a field**: capitalized as usual.
- **Before punctuation**: no doubled periods ("Herro. ." → "Herro.").
- **Spacing**: a space is added before/after only where one is missing.

Apps that don't expose their text to Windows get the old behavior. Turn it off in Settings ("Match capitals,
punctuation and spacing to the text around the cursor").

I also tried giving the speech model the audio of your previous dictation as context. It made no difference to
short re-dictations, so Herro doesn't do it. Words the model keeps mishearing belong in the Dictionary.

### Mute audio while dictating

While you hold the shortcut, Herro mutes every app that is playing sound (on all output devices) and unmutes
exactly those apps when you stop. Apps you had muted yourself stay muted, and Herro's own sounds still play.
If Herro crashes mid-dictation, the next start unmutes what it muted. Settings: "Mute music and other audio
while I dictate".

### Custom shortcut

Settings → **Dictation shortcut** → **Change**, then press any key, combination or mouse side button and let go
(Esc cancels). Quick picks: Right Ctrl, Right Alt, Ctrl + Win, Caps Lock, and the mouse Back / Forward buttons.

- Single keys (F-keys, Caps Lock, Pause, media keys…) and combinations (Ctrl + Space, Ctrl + Alt, Ctrl + Shift + D…) both work.
- Mouse side buttons (Back / Forward, a.k.a. Mouse 4 / 5) work alone or with modifiers (Ctrl + Mouse Back).
  The button's usual action (browser Back) is blocked while it's your shortcut. Herro only hooks the mouse
  while a side-button shortcut is set or you're recording a new shortcut.
- A single modifier keeps its side (Right Ctrl ≠ Left Ctrl); in combinations either side counts.
- The shortcut matches only when exactly those keys are down, so Ctrl + Shift + Space won't fire a Ctrl + Space shortcut.
- The shortcut's non-modifier key or button is swallowed, so Caps Lock won't toggle and Ctrl + Space won't reach the app.
  Shortcuts with Alt or Win don't open the Start menu or an app's menu bar.
- Typing keys on their own (letters, digits, Space, Enter, arrows…) and Shift + a letter are rejected.
  Esc is reserved for cancelling.
- The waveform and start sound appear after 120 ms, so tapping a modifier for another shortcut doesn't flash the HUD.

The window has:
- **Home**: stats and searchable history. Copy any past dictation. A *corrected* chip shows what the model actually heard.
- **Dictionary**: words the model gets wrong (e.g. *Claude Code* ← "cloud code"). Includes a live "Try it" box.
- **Settings**: hotkey, microphone, speech model/language, GPU/CPU, filler removal, clipboard, sounds and sign-in.
- **Writing / Snippets / Scratchpad**: ordinary cleanup, correction learning, reusable text and manual review.

## Install

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1
```

That creates `.venv`, installs dependencies, downloads Bark Pro (about 1.25 GB plus runtime dependencies),
and adds a Start Menu shortcut. It does not install a separate writing model.
Model downloads require internet access. Run from a terminal with
`.venv\Scripts\python.exe -m herro`.

Build the Rust runtime with the pinned Rust 1.99.1 MSVC toolchain and existing
Python environment:

```powershell
powershell -ExecutionPolicy Bypass -File tools/build_rust.ps1
powershell -ExecutionPolicy Bypass -File tools/install_rust.ps1
```

The second command is a preflight: it does not activate a launcher or change
profile files. Explicit activation takes a passed release qualification receipt
matching the executable hashes. The [migration plan](HERRO_RUST_MIGRATION_PLAN.md)
documents the activation and rollback commands. The original `install.ps1`
continues to install speech dependencies/models and create a Python shortcut;
that shortcut reaches Rust through the delegation described above when the
release binary is present.

## Model and speed

Bark Pro's published seven-set mean English word error rate is 4.29%.
Bark's figures are publisher-reported, use the leaderboard's scoring, and have not been submitted
to that leaderboard. They do not establish real-world latency or CPU/converted-runtime accuracy.

This PC has an AMD Radeon RX 7800 XT. Bark Pro's supplied PyTorch runtime uses CPU FP32 here; its CUDA
path requires an NVIDIA GPU. Herro adds the publisher's 0.25 seconds of leading silence and reuses the
loaded model. It never downloads weights during dictation. Run `tools/install_bark.ps1` to acquire the
pinned model and publisher runtime requirements, then compare the saved real-inference receipt.
The publisher documents Python 3.11; this installation passed dependency, source-test and real-inference
checks on Python 3.12.10. The active application was restarted and its Bark selection verified.

Historical Python-runtime baseline measured on the bundled sample before the
Rust rewrite; these figures do not establish native-path performance:

| Backend | 11.6 s clip → text |
|---|---|
| Bark Pro CPU, FP32 | 0.633 s warm median through Engine.transcribe (three runs after installation) |

If the selected model fails to load or warm up, Herro reports the error. You can select installed
Whisper Turbo manually in Settings. The previous standalone Parakeet model and automatic fallback
have been removed. Recordings longer than 24 s are split at the quietest moment and transcribed in
pieces. Bark recognizes English; optional Whisper supports broader multilingual dictation.

`python tools/compare_asr.py --device cpu --receipt comparison.json` measures Bark's warm median timings
and transcripts. Add `--models bark_pro whisper_turbo` to compare both installed models.
Use `--device gpu` to request Bark's CUDA path when available. This is a latency smoke test,
not an accuracy benchmark. Neither the model weights nor a paid hosted inference service are bundled.

Model source, license and attribution are recorded in `THIRD_PARTY_NOTICES.txt`.

## The first word

Opening the microphone takes 50–100 ms, so a dictation that opens the mic at the key press loses
whatever you said in that window — the clipped first word. Herro keeps the microphone open for a
minute after each dictation and holds the last 0.6 s of audio in memory
(`crates/herro-desktop/src/audio.rs`; legacy reference `herro/audio.py`),
so the next dictation starts instantly and begins with the moment *before* the key went down.
Measured on this PC: cold start 54 ms and 0.47 s captured for a 0.5 s hold; warm start 0 ms and 1.09 s.

While the mic is open but no dictation is running, audio goes only into that rolling buffer: it is
overwritten continuously, never written to disk and never transcribed. Windows shows the microphone
as in use for that minute. Turn it off in Settings ("Keep the microphone ready for a minute after each
dictation") to release the mic the moment a dictation ends, at the cost of the first-word gap.

## Keyboard safety

Windows makes every keystroke wait for each global keyboard hook. Herro's hooks run in a small
helper process (`herro-hook.exe` in Rust mode; retained `herro/hotkey_host.py` in legacy mode) that does nothing else, so model loading or UI work in the app can
never make keystrokes lag or lose a key release (which would leave Win or Ctrl "stuck").
The helper runs at above-normal priority and exits when Herro does, even if Herro crashes.

As a safety net, if Windows still reports Ctrl, Alt, Shift or Win as held more than a second after the
helper saw that key released, it attempts recovery without releasing a key that
is physically held. Native recovery reports a helper event; the legacy helper
records its recovery in `%APPDATA%\Herro\hotkey-host.log`.

If a modifier ever does get stuck (every key opens something), press and release both Windows keys,
both Ctrl keys and both Alt keys once.

## Icon

The logo is drawn in code (`herro/theme.py`), so the app icon, tray icon and window mark always match the
accent color. `install.ps1` writes `herro.ico` and copies it to `icons/herro-<hash>.ico`, and the shortcuts
point at that copy: Windows caches shortcut icons by path, so a recolored icon needs a new file name to
appear without clearing the icon cache.

## Crashes

Rust lifecycle/startup metadata uses the bounded, rotated `herro-rust.log`.
A Rust panic writes the panicking thread's name, source location and bounded
backtrace to `crash.log`; it omits the panic's text payload. This is a Rust panic
report, not an all-thread dump of arbitrary Windows native exceptions. Native
operating-system crashes also need Windows Event Viewer under Windows Logs →
Application. Qt child diagnostics continue in `herro-ui.log`; speech-worker
stderr diagnostics remain separate from the structured Rust metadata.

In explicit legacy mode, Python's `faulthandler` records native crash stacks in
`crash.log`, and uncaught Python errors use `herro.log`. The retained Python
diagnostic collector is:

```powershell
powershell -ExecutionPolicy Bypass -File tools\crash_report.ps1
```

In legacy Python crash output, codes such as `0x80010012` can be exceptions
Windows handles itself rather than application crashes.

**Windows (COM) objects stay on their owning threads.** Native accessibility,
clipboard and audio adapters keep those objects on their designated threads
and exchange owned snapshots. The retained Python controller follows the same
ownership rule to avoid cross-thread cleanup crashes. Native delivery and
correction-watch requests run off the coordinator and carry cancellation tokens,
so cancelled queued work cannot later move the caret or paste text.

## Data

Everything lives in `%APPDATA%\Herro`: `herro.db` (history and dictionary), `settings.json`, `herro.log`.
Programs started from inside a packaged app (such as the Claude desktop app) see a private copy of
`%APPDATA%`, so a Herro launched from there uses separate data; start Herro from the Start Menu or taskbar.
Dictated text is marked so it stays out of Windows clipboard history, and your previous clipboard contents
are restored after pasting.

## Notes

- Windows blocks simulated keystrokes into apps running as administrator unless Herro also runs elevated.
- `tools/compare_asr.py` measures speech models; `tools/snapshot.py` renders the UI to PNGs; `tools/hook_check.py` checks key and
  side-button swallowing through the real Windows hooks using F23/F24 and a guarded Back click (safe to run any time); `tools/e2e.py` drives the
  hotkey against a test window. **Only run the e2e test while you're not using the PC**: it presses real keys,
  and if another window takes focus, the text goes there.
- `HERRO_FAKE_AUDIO=path.wav` replays a file instead of the microphone; `HERRO_DEBUG=1` enables debug logging.
- `tools/stall_check.py in-process|helper` measures how long Windows holds a keystroke while the app is busy;
  `tools/host_check.py` exercises the helper with F24. Both are safe to run any time.
- `tools/mute_check.py` tests muting on a silent tone of its own (your audio isn't touched).
- `tools/target_check.py`, `tools/context_check.py` and `tools/e2e.py` type into windows, so they only run with
  `--unattended`; use them only while nobody is using the PC.
- `tools/target_check.py` exercises text-field targeting against a test window (briefly takes focus;
  keys are only sent while its window is in front); `tools/uia_probe.py` lists the text fields Windows
  exposes in your open windows (read-only).
- `pytest tests` runs the cleanup, context, targeting, audio-splitting and hotkey tests.
- `tools/rust_parity.py` compares the native RPC implementation with the preserved
  pre-rewrite Python source using synthetic fixtures and an isolated profile.
  `herro-migration report` records unique original spans, application/test/support
  Rust lines, non-Rust data, and each agent's observed elapsed intervals. Read
  [the accounting definitions](HERRO_RUST_MIGRATION_PLAN.md#rewrite-accounting)
  before interpreting those counts.
