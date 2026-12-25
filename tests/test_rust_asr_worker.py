"""Protocol qualification with synthetic audio, never desktop input or user data."""
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import queue
import threading

import pytest

from herro.asr_worker import MAX_HEADER, MAX_PAYLOAD, read_frame, write_frame


class Worker:
    def __init__(self, *flags):
        self.process = subprocess.Popen(
            [sys.executable, '-B', '-u', '-m', 'herro.asr_worker', '--fake', *flags],
            cwd=Path(__file__).resolve().parents[1], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
        self.request_id = 0
        self.generation = 0
        self.request('Hello')

    def request(self, kind, payload=b'', **extra):
        self.request_id += 1
        header = dict(protocol=1, kind=kind, request_id=self.request_id, session_id=1,
                      worker_epoch=45, model_generation=self.generation, **extra)
        write_frame(self.process.stdin, header, payload)
        result = queue.Queue(maxsize=1)
        def read_response():
            try:
                result.put(read_frame(self.process.stdout))
            except BaseException as exc:
                result.put(exc)
        threading.Thread(target=read_response, daemon=True).start()
        try:
            response = result.get(timeout=5)
        except queue.Empty:
            self.process.kill()
            self.process.wait(timeout=3)
            raise AssertionError(f'worker response timed out for {kind}: {self.process.stderr.read()!r}')
        if isinstance(response, BaseException):
            raise response
        response, payload = response
        assert not payload
        assert all(response[key] == header[key] for key in
                   ('request_id', 'session_id', 'worker_epoch', 'model_generation'))
        return response

    def load(self, model='bark_pro'):
        self.generation += 1
        return self.request('LoadModel', model=model, device='cpu', language='auto')

    def close(self):
        if self.process.poll() is None:
            try:
                self.request('Shutdown')
                self.process.wait(timeout=3)
            except (BrokenPipeError, TypeError, EOFError, subprocess.TimeoutExpired):
                self.process.kill()
                self.process.wait(timeout=3)
        for stream in (self.process.stdin, self.process.stdout, self.process.stderr):
            stream.close()


def test_worker_frame_bounds_partial_reads_and_non_protocol_json():
    header = dict(protocol=1, kind='Hello')
    stream = io.BytesIO()
    write_frame(stream, header)
    encoded = stream.getvalue()
    for size in range(1, len(encoded)):
        with pytest.raises(EOFError):
            read_frame(io.BytesIO(encoded[:size]))
    assert read_frame(io.BytesIO()) is None
    with pytest.raises(ValueError):
        read_frame(io.BytesIO(struct.pack('<I', MAX_HEADER + 1)))
    raw = json.dumps(header).encode()
    with pytest.raises(ValueError):
        read_frame(io.BytesIO(struct.pack('<I', len(raw)) + raw + struct.pack('<I', MAX_PAYLOAD + 1)))
    raw = b'{"protocol":true}'
    with pytest.raises(ValueError):
        read_frame(io.BytesIO(struct.pack('<I', len(raw)) + raw + struct.pack('<I', 0)))


def test_worker_frame_handles_short_writes_and_short_reads():
    class ShortIO(io.BytesIO):
        def write(self, data):
            return super().write(data[:3])
        def read(self, size=-1):
            return super().read(min(size, 2) if size >= 0 else 2)
    stream = ShortIO()
    header = dict(protocol=1, kind='Recognize', sample_count=3)
    payload = struct.pack('<3f', 0.1, 0.2, 0.3)
    write_frame(stream, header, payload)
    stream.seek(0)
    assert read_frame(stream) == (header, payload)


def test_worker_fake_model_switch_and_audio_validation():
    worker = Worker('--fake-text', 'Exact local transcript.')
    try:
        assert worker.load()['kind'] == 'ModelReady'
        base = dict(model='bark_pro', sample_rate=16000, channels=1, format='f32le', sample_count=1600)
        result = worker.request('Recognize', struct.pack('<1600f', *([0.1] * 1600)), **base)
        assert result['text'] == 'Exact local transcript.'
        base['sample_count'] = 1
        assert worker.request('Recognize', struct.pack('<f', float('nan')), **base)['kind'] == 'Error'
        assert worker.request('Recognize', b'', **base)['kind'] == 'Error'
        assert worker.load('whisper_turbo')['model'] == 'whisper_turbo'
        assert worker.load('bark_pro_int8')['model'] == 'bark_pro_int8' 
        assert worker.request('Recognize', b'', **base)['kind'] == 'Error'
    finally:
        worker.close()


def test_parent_pipe_closure_terminates_even_during_inference():
    worker = Worker('--fake-delay-ms', '30000')
    try:
        worker.load()
        worker.request_id += 1
        write_frame(worker.process.stdin, dict(protocol=1, kind='Recognize',
                    request_id=worker.request_id, session_id=1, worker_epoch=45,
                    model_generation=worker.generation, model='bark_pro',
                    sample_rate=16000, channels=1, format='f32le', sample_count=1600),
                    struct.pack('<1600f', *([0.1] * 1600)))
        worker.process.stdin.close()
        worker.process.wait(timeout=3)
        assert worker.process.returncode == 0
    finally:
        worker.close()


@pytest.mark.skipif(os.name != 'nt', reason='Windows venv-launcher lifetime behavior')
def test_terminating_venv_launcher_also_stops_its_interpreter():
    worker = Worker('--fake-delay-ms', '30000')
    try:
        worker.load()
        worker.request_id += 1
        write_frame(worker.process.stdin, dict(protocol=1, kind='Recognize',
                    request_id=worker.request_id, session_id=1, worker_epoch=45,
                    model_generation=worker.generation, model='bark_pro',
                    sample_rate=16000, channels=1, format='f32le', sample_count=1600),
                    struct.pack('<1600f', *([0.1] * 1600)))
        worker.process.kill()
        worker.process.wait(timeout=3)
        result = queue.Queue(maxsize=1)
        threading.Thread(target=lambda: result.put(read_frame(worker.process.stdout)), daemon=True).start()
        assert result.get(timeout=3) is None
    finally:
        worker.close()
