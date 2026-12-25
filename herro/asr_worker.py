"""Private local inference child. Audio preparation and application rules live in Rust.

The stdout file descriptor is reserved for framed protocol traffic before any
model library is imported. This worker never opens settings, history or Qt.
"""
from __future__ import annotations

import argparse
import faulthandler
import json
import math
import os
import struct
import sys
import threading
import time

PROTOCOL = 1
MAX_HEADER = 65_536
MAX_SAMPLES = 24 * 16_000
MAX_PAYLOAD = MAX_SAMPLES * 4
_IDENTIFIERS = ("request_id", "session_id", "worker_epoch", "model_generation")


def _startup_profile(stage, started, ended_ns=None, cpu_ended_ns=None):
    """Opt-in metadata only; stdout remains exclusively the inference protocol."""
    directory = os.environ.get("HERRO_STARTUP_PROFILE_DIR")
    if not directory:
        return
    try:
        ended_ns = time.perf_counter_ns() if ended_ns is None else ended_ns
        cpu_ended_ns = time.process_time_ns() if cpu_ended_ns is None else cpu_ended_ns
        from pathlib import Path
        record = dict(source="python-asr", pid=os.getpid(), stage=stage,
                      started_qpc_ns=started[0], ended_qpc_ns=ended_ns,
                      elapsed_ms=(ended_ns - started[0]) / 1_000_000,
                      process_cpu_ms=(cpu_ended_ns - started[1]) / 1_000_000)
        folder = Path(directory)
        folder.mkdir(parents=True, exist_ok=True)
        with (folder / f"asr-worker-{os.getpid()}.jsonl").open("a", encoding="utf-8") as output:
            output.write(json.dumps(record, separators=(",", ":")) + "\n")
    except (OSError, ValueError):
        pass  # A diagnostic destination cannot disable dictation.


def _exact(stream, size):
    pieces = bytearray()
    while len(pieces) < size:
        block = stream.read(size - len(pieces))
        if not block:
            raise EOFError("partial inference frame")
        pieces.extend(block)
    return bytes(pieces)


def read_frame(stream):
    first = stream.read(1)
    if not first:
        return None
    size = struct.unpack("<I", first + _exact(stream, 3))[0]
    if not 0 < size <= MAX_HEADER:
        raise ValueError("invalid inference header length")
    header = json.loads(_exact(stream, size))
    if not isinstance(header, dict) or type(header.get("protocol")) is not int or header["protocol"] != PROTOCOL:
        raise ValueError("inference protocol version mismatch")
    payload_size = struct.unpack("<I", _exact(stream, 4))[0]
    if payload_size > MAX_PAYLOAD:
        raise ValueError("inference payload exceeds limit")
    return header, _exact(stream, payload_size)


def write_frame(stream, header, payload=b""):
    encoded = json.dumps(header, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
    if not 0 < len(encoded) <= MAX_HEADER or len(payload) > MAX_PAYLOAD:
        raise ValueError("inference response exceeds frame limit")
    for part in (struct.pack("<I", len(encoded)), encoded, struct.pack("<I", len(payload)), payload):
        remaining = memoryview(part)
        while remaining:
            written = stream.write(remaining)
            if written is None or written <= 0:
                raise BrokenPipeError("inference output made no progress")
            remaining = remaining[written:]
    stream.flush()


def _reply(request, kind, **fields):
    return {"protocol": PROTOCOL, "kind": kind,
            **{key: request.get(key) for key in _IDENTIFIERS}, **fields}


def _audio(request, payload, *, array=True):
    count = request.get("sample_count")
    if (type(count) is not int or not 0 <= count <= MAX_SAMPLES
            or len(payload) != count * 4 or request.get("sample_rate") != 16_000
            or request.get("channels") != 1 or request.get("format") != "f32le"):
        raise ValueError("invalid mono 16 kHz audio payload")
    if array:
        import numpy as np
        audio = np.frombuffer(payload, dtype="<f4")
        if not np.isfinite(audio).all():
            raise ValueError("audio contains nonfinite samples")
        return audio
    if any(not math.isfinite(value) for (value,) in struct.iter_unpack("<f", payload)):
        raise ValueError("audio contains nonfinite samples")
    return None


def serve(read_next, output, *, fake=False, fake_text="fake transcript", delay_ms=0,
          crash_on_recognize=False, mismatch=False, read_delay_ms=0):
    recognizer = None
    loaded_key = ""
    generation = None
    worker_epoch = None
    last_request = 0
    hello = False
    while True:
        if fake and loaded_key and read_delay_ms:
            time.sleep(read_delay_ms / 1000)
        frame = read_next()
        if frame is None:
            return 0
        request, payload = frame
        try:
            request_id = request.get("request_id")
            if type(request_id) is not int or request_id <= last_request:
                raise ValueError("request IDs must increase monotonically")
            if any(type(request.get(key)) is not int or request[key] < 0 for key in _IDENTIFIERS):
                raise ValueError("invalid inference request identifiers")
            last_request = request_id
            kind = request.get("kind")
            if kind == "Hello":
                if hello or payload:
                    raise ValueError("invalid repeated handshake")
                worker_epoch = request["worker_epoch"]
                hello = True
                response = _reply(request, "Hello", capabilities=["rust_chunking", "f32le", "local_models"],
                                  protocol_version=PROTOCOL, process_id=os.getpid())
            elif not hello or request["worker_epoch"] != worker_epoch:
                raise ValueError("handshake required or worker epoch mismatch")
            elif kind == "LoadModel":
                load_started = (time.perf_counter_ns(), time.process_time_ns())
                model, device = request.get("model"), request.get("device")
                language = request.get("language", "auto")
                if payload or model not in ("bark_pro", "bark_pro_int8", "whisper_turbo") or device not in ("cpu", "gpu"):
                    raise ValueError("unknown speech model or device")
                if not isinstance(language, str):
                    raise ValueError("invalid recognition language")
                generation = request["model_generation"]
                recognizer, loaded_key = None, ""
                if fake:
                    recognizer = object()
                    backend = "Fake inference / test only"
                elif model in ("bark_pro", "bark_pro_int8"):
                    started = (time.perf_counter_ns(), time.process_time_ns())
                    import numpy as np
                    _startup_profile("numpy_import", started)
                    started = (time.perf_counter_ns(), time.process_time_ns())
                    from .bark import BarkRecognizer
                    _startup_profile("bark_adapter_import", started)

                    if model == "bark_pro_int8":
                        recognizer = BarkRecognizer.load(device, quantized=True)
                    elif os.environ.get("HERRO_STARTUP_PROFILE_DIR"):
                        recognizer = BarkRecognizer.load(device, profile=_startup_profile)
                    else:
                        recognizer = BarkRecognizer.load(device)
                    started = (time.perf_counter_ns(), time.process_time_ns())
                    recognizer.recognize(np.zeros(16_000, np.float32))
                    _startup_profile("one_second_warmup", started)
                    backend = recognizer.backend
                else:
                    from .whisper import WhisperRecognizer

                    recognizer = WhisperRecognizer.load(language)
                    backend = recognizer.backend
                loaded_key = model
                _startup_profile("model_load_total", load_started)
                response = _reply(request, "ModelReady", model=loaded_key, backend=backend)
            elif kind == "Recognize":
                if recognizer is None or request["model_generation"] != generation or request.get("model") != loaded_key:
                    raise ValueError("speech model generation is not ready")
                audio = _audio(request, payload, array=not fake)
                if crash_on_recognize:
                    os._exit(17)
                if delay_ms:
                    time.sleep(delay_ms / 1000)
                text = fake_text if fake else recognizer.recognize(audio).strip()
                response = _reply(request, "Transcript", text=text, model=loaded_key)
                if mismatch:
                    response["model_generation"] += 1
            elif kind == "Shutdown":
                if payload:
                    raise ValueError("unexpected shutdown payload")
                write_frame(output, _reply(request, "Shutdown"))
                return 0
            else:
                raise ValueError("unknown inference operation")
        except Exception as exc:
            if request.get("kind") == "LoadModel":
                recognizer, loaded_key = None, ""
                code = "ModelMissing" if "not installed" in str(exc) or "missing" in str(exc).lower() else "LoadFailed"
            elif request.get("kind") == "Recognize":
                code = "InferenceFailed"
            else:
                code = "ProtocolError"
            response = _reply(request, "Error", code=code, message=str(exc)[:2000])
        write_frame(output, response)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fake", action="store_true", help="Explicit synthetic protocol qualification only")
    parser.add_argument("--fake-text", default="fake transcript")
    parser.add_argument("--fake-delay-ms", type=int, default=0)
    parser.add_argument("--fake-read-delay-ms", type=int, default=0)
    parser.add_argument("--fake-crash-on-recognize", action="store_true")
    parser.add_argument("--fake-mismatch", action="store_true")
    args = parser.parse_args(argv)
    # A separate descriptor preserves the protocol while native libraries' fd 1
    # output, not just Python print(), is redirected to stderr.
    output = os.fdopen(os.dup(sys.stdout.fileno()), "wb", buffering=0)
    os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
    sys.stdout = sys.stderr
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    diagnostic_seconds = os.environ.get("HERRO_ASR_STACK_TIMEOUT", "")
    if diagnostic_seconds.isdigit() and int(diagnostic_seconds) > 0:
        faulthandler.dump_traceback_later(int(diagnostic_seconds), repeat=True, file=sys.stderr)
    if os.name == "nt":
        # Never block a second Python thread in a CRT stdin read while importing
        # native model DLLs: that deadlocks NumPy initialization on this Windows
        # runtime. PeekNamedPipe observes closure without consuming input or
        # holding Python/CRT stream locks; all actual reads stay on this thread.
        import ctypes
        from ctypes import wintypes
        import msvcrt
        pipe_handle = msvcrt.get_osfhandle(sys.stdin.fileno())
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        peek = kernel.PeekNamedPipe
        peek.argtypes = (wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD,
                         ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p)
        peek.restype = wintypes.BOOL
        kernel.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
        kernel.OpenProcess.restype = wintypes.HANDLE
        kernel.WaitForSingleObject.argtypes = (wintypes.HANDLE, wintypes.DWORD)
        kernel.WaitForSingleObject.restype = wintypes.DWORD
        parent_handle = kernel.OpenProcess(0x00100000, False, os.getppid())

        def watch_pipe():
            while True:
                # Windows venv python.exe is a launcher with the real interpreter
                # as its child. Killing that launcher must also stop this worker,
                # even if a writer thread still owns the input pipe temporarily.
                if parent_handle and kernel.WaitForSingleObject(parent_handle, 0) == 0:
                    os._exit(0)
                if not peek(pipe_handle, None, 0, None, None, None):
                    if ctypes.get_last_error() in (6, 109, 232):
                        os._exit(0)
                time.sleep(0.1)

        threading.Thread(target=watch_pipe, name="herro-inference-lifetime", daemon=True).start()
    try:
        return serve(lambda: read_frame(sys.stdin.buffer), output, fake=args.fake, fake_text=args.fake_text,
                     delay_ms=args.fake_delay_ms, crash_on_recognize=args.fake_crash_on_recognize,
                     mismatch=args.fake_mismatch, read_delay_ms=args.fake_read_delay_ms)
    except (BrokenPipeError, EOFError):
        return 0
    finally:
        output.close()


if __name__ == "__main__":
    raise SystemExit(main())
