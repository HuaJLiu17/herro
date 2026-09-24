# Herro

Local push-to-talk dictation for Windows, a Wispr Flow clone. Hold a key, talk, let go: the text is pasted
wherever your cursor is. Speech recognition runs on your machine with NVIDIA **Parakeet TDT 0.6B v3**,
and nothing is sent to the cloud.

Inspired by Pat Simmons' [murmur-youtube](https://github.com/per-simmons/murmur-youtube) (macOS / Swift).
Herro is the Windows / Python take on the same pipeline:

```
hotkey (pynput) → mic (sounddevice, 16 kHz) → Parakeet v3 (onnx-asr + ONNX Runtime) → cleanup → Ctrl+V paste
```

## Use it

| Action | How |
|---|---|
| Dictate | Hold **Right Ctrl**, speak, release |
| Hands-free | Double-tap **Right Ctrl**, speak, tap again to finish |
| Cancel | **Esc** while recording |
| Open window | Tray icon (click) or Start Menu → Herro |

Pressing another key while the shortcut is held (e.g. Right Ctrl+C) is treated as a normal shortcut and
does not dictate.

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
- **Settings**: hotkey, microphone, GPU/CPU, filler-word removal, clipboard restore, sounds, start at sign-in.

## Install

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1
```

That creates `.venv`, installs dependencies, downloads the model (~2.5 GB fp32 for GPU, ~650 MB int8 for CPU)
into the Hugging Face cache, and adds a Start Menu shortcut. Run from a terminal with
`.venv\Scripts\python.exe -m herro`.

## Model and speed

`nvidia/parakeet-tdt-0.6b-v3` is a NeMo checkpoint, and NeMo needs CUDA. This PC has an AMD Radeon RX 7800 XT,
so Herro runs the ONNX export (`istupakov/parakeet-tdt-0.6b-v3-onnx`) through ONNX Runtime:

| Backend | 11.6 s clip → text |
|---|---|
| GPU, DirectML, fp32 (default) | ~0.08 s warm, ~0.2–0.3 s in app |
| CPU, int8 (fallback) | ~0.30 s |
| CPU, fp32 | ~0.48 s |

If DirectML fails to load, Herro falls back to CPU automatically. Recordings longer than 24 s are split at the
quietest moment and transcribed in pieces. Parakeet v3 handles 25 European languages and punctuates on its own.

## The first word

Opening the microphone takes 50–100 ms, so a dictation that opens the mic at the key press loses
whatever you said in that window — the clipped first word. Herro keeps the microphone open for a
minute after each dictation and holds the last 0.6 s of audio in memory (`PreRoll` in `herro/audio.py`),
so the next dictation starts instantly and begins with the moment *before* the key went down.
Measured on this PC: cold start 54 ms and 0.47 s captured for a 0.5 s hold; warm start 0 ms and 1.09 s.

While the mic is open but no dictation is running, audio goes only into that rolling buffer: it is
overwritten continuously, never written to disk and never transcribed. Windows shows the microphone
as in use for that minute. Turn it off in Settings ("Keep the microphone ready for a minute after each
dictation") to release the mic the moment a dictation ends, at the cost of the first-word gap.

## Keyboard safety

Windows makes every keystroke wait for each global keyboard hook. Herro's hooks run in a small
helper process (`herro/hotkey_host.py`) that does nothing else, so model loading or UI work in the app can
never make keystrokes lag or lose a key release (which would leave Win or Ctrl "stuck").
The helper runs at above-normal priority and exits when Herro does, even if Herro crashes.

As a safety net, if Windows still reports Ctrl, Alt, Shift or Win as held more than a second after the
helper saw that key released, the helper releases it and logs it to `%APPDATA%\Herro\hotkey-host.log`.

If a modifier ever does get stuck (every key opens something), press and release both Windows keys,
both Ctrl keys and both Alt keys once.

## Icon

The logo is drawn in code (`herro/theme.py`), so the app icon, tray icon and window mark always match the
accent color. `install.ps1` writes `herro.ico` and copies it to `icons/herro-<hash>.ico`, and the shortcuts
point at that copy: Windows caches shortcut icons by path, so a recolored icon needs a new file name to
appear without clearing the icon cache.

## Crashes

Herro records where it dies: a native crash writes every thread's stack to `%APPDATA%\Herro\crash.log`,
and uncaught Python errors go to `herro.log`. Windows also logs each crash (Event Viewer → Windows Logs →
Application → "Application Error" for `pythonw.exe`). To see all of it at once:

```powershell
powershell -ExecutionPolicy Bypass -File tools\crash_report.ps1
```

Lines in `crash.log` with codes like `0x80010012` are exceptions Windows handles itself, not crashes.

**Windows (COM) objects stay on the thread that created them.** Herro's text-field search and audio
muting run on their own threads, and a Windows accessibility/audio object released on the UI thread
crashes the process, sometimes long after the fact, wherever Python happens to be cleaning up. Found text
fields are passed around as screen rectangles only, and errors from those threads are handed back
without their stack.

## Data

Everything lives in `%APPDATA%\Herro`: `herro.db` (history and dictionary), `settings.json`, `herro.log`.
Programs started from inside a packaged app (such as the Claude desktop app) see a private copy of
`%APPDATA%`, so a Herro launched from there uses separate data; start Herro from the Start Menu or taskbar.
Dictated text is marked so it stays out of Windows clipboard history, and your previous clipboard contents
are restored after pasting.

## Notes

- Windows blocks simulated keystrokes into apps running as administrator unless Herro also runs elevated.
- `tools/bench.py` compares backends; `tools/snapshot.py` renders the UI to PNGs; `tools/hook_check.py` checks key and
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
