"""Mute other apps' audio while dictating, then put it back exactly as it was.

Only sessions that are playing and not already muted are touched, on every active output
device; Herro's own sounds are left alone. The muted sessions are also written to disk so a
crash can't leave your music muted: the next start restores them.
"""
from __future__ import annotations

import json
import logging
import os
import queue
import sys
import threading
from ctypes import POINTER, cast

from .config import APP_DIR

log = logging.getLogger("herro.mute")
STATE_FILE = APP_DIR / "muted-sessions.json"
AUDIO_SESSION_STATE_ACTIVE = 1


class AudioMuter:
    def __init__(self):
        self._jobs: queue.Queue = queue.Queue()
        self._muted: list = []  # (instance id, ISimpleAudioVolume)
        threading.Thread(target=self._run, name="herro-mute", daemon=True).start()
        self._jobs.put(self._restore_after_crash)

    def mute_others(self, only_pids: set[int] | None = None) -> None:
        """only_pids limits muting to those processes (used by tests)."""
        self._jobs.put(lambda: self._mute(only_pids))

    def restore(self) -> None:
        self._jobs.put(self._unmute)

    def restore_now(self, timeout: float = 1.0) -> None:
        """Restore and wait (used when quitting)."""
        done = threading.Event()
        self._jobs.put(self._unmute)
        self._jobs.put(done.set)
        done.wait(timeout)

    # --- worker thread -----------------------------------------------------------------
    def _run(self) -> None:
        sys.coinit_flags = 0
        import comtypes

        comtypes.CoInitializeEx(0)
        while True:
            job = self._jobs.get()
            try:
                job()
            except Exception:  # noqa: BLE001 - muting is a nicety; never break dictation
                log.exception("audio mute job failed")

    def _sessions(self):
        from comtypes import CLSCTX_ALL
        from pycaw.pycaw import (
            DEVICE_STATE, AudioUtilities, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume,
        )

        devices = AudioUtilities.GetDeviceEnumerator().EnumAudioEndpoints(
            EDataFlow.eRender.value, DEVICE_STATE.ACTIVE.value
        )
        for i in range(devices.GetCount()):
            try:
                manager = cast(devices.Item(i).Activate(IAudioSessionManager2._iid_, CLSCTX_ALL, None),
                               POINTER(IAudioSessionManager2))
                sessions = manager.GetSessionEnumerator()
            except Exception:  # noqa: BLE001 - a device can disappear mid-enumeration
                continue
            for j in range(sessions.GetCount()):
                control = sessions.GetSession(j)
                if control is None:
                    continue
                control2 = control.QueryInterface(IAudioSessionControl2)
                yield control2, control2.QueryInterface(ISimpleAudioVolume)

    def _mute(self, only_pids: set[int] | None = None) -> None:
        if self._muted:
            return
        me = os.getpid()
        for control, volume in self._sessions():
            pid = control.GetProcessId()
            if only_pids is not None and pid not in only_pids:
                continue
            if pid in (0, me) or control.GetState() != AUDIO_SESSION_STATE_ACTIVE or volume.GetMute():
                continue
            volume.SetMute(1, None)
            self._muted.append((control.GetSessionInstanceIdentifier(), volume))
        if self._muted:
            STATE_FILE.write_text(json.dumps([sid for sid, _ in self._muted]), encoding="utf-8")
            log.info("muted %d audio session(s)", len(self._muted))

    def _unmute(self) -> None:
        for _, volume in self._muted:
            try:
                volume.SetMute(0, None)
            except Exception:  # noqa: BLE001 - the app may have closed meanwhile
                pass
        self._muted = []
        STATE_FILE.unlink(missing_ok=True)

    def _restore_after_crash(self) -> None:
        try:
            ids = set(json.loads(STATE_FILE.read_text(encoding="utf-8")))
        except (OSError, ValueError):
            return
        restored = 0
        for control, volume in self._sessions():
            if control.GetSessionInstanceIdentifier() in ids and volume.GetMute():
                volume.SetMute(0, None)
                restored += 1
        STATE_FILE.unlink(missing_ok=True)
        log.warning("restored %d audio session(s) left muted by a previous run", restored)
