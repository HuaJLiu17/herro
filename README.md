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

Pressing another key while Right Ctrl is held (e.g. Right Ctrl+C) is treated as a normal shortcut and
does not dictate. The key can be changed in Settings (Right Alt, F9, Scroll Lock, Pause).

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

## Data

Everything lives in `%APPDATA%\Herro`: `herro.db` (history and dictionary), `settings.json`, `herro.log`.
Dictated text is marked so it stays out of Windows clipboard history, and your previous clipboard contents
are restored after pasting.

## Notes

- Windows blocks simulated keystrokes into apps running as administrator unless Herro also runs elevated.
- `tools/bench.py` compares backends; `tools/snapshot.py` renders the UI to PNGs; `tools/e2e.py` drives the
  hotkey against a test window. **Only run the e2e test while you're not using the PC**: it presses real keys,
  and if another window takes focus, the text goes there.
- `HERRO_FAKE_AUDIO=path.wav` replays a file instead of the microphone; `HERRO_DEBUG=1` enables debug logging.
- `pytest tests` runs the cleanup and audio-splitting tests.
