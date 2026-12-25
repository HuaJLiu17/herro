"""Asynchronous presentation transport for the Rust application owner.

The Qt thread only queues requests and renders responses. One reader and one
writer thread own the inherited process pipes; neither performs desktop input.
"""
from __future__ import annotations

from concurrent.futures import Future
import json
import logging
import queue
import sys
import threading
import time

from PySide6.QtCore import QObject, QTimer, Signal

log = logging.getLogger(__name__)
MAX_MESSAGE_BYTES = 8 * 1024 * 1024
MAX_QUEUED_MESSAGES = 256


class RustBridge(QObject):
    event = Signal(str, object)
    disconnected = Signal(str)
    _received = Signal(object)
    _closed = Signal(str)

    def __init__(self, reader=None, writer=None, *, autostart=True, parent=None):
        super().__init__(parent)
        self._reader = reader if reader is not None else sys.stdin.buffer
        self._writer = writer if writer is not None else sys.stdout.buffer
        self._outgoing = queue.Queue(maxsize=MAX_QUEUED_MESSAGES)
        self._pending = {}
        self._next_id = 0
        self._alive = True
        self._received.connect(self.dispatch_message)
        self._closed.connect(self._disconnect)
        self._timeouts = QTimer(self, interval=500, timeout=self._expire)
        self._timeouts.start()
        if autostart:
            threading.Thread(target=self._read, daemon=True, name='herro-ui-reader').start()
            threading.Thread(target=self._write, daemon=True, name='herro-ui-writer').start()

    def request(self, operation, arguments=None, callback=None, on_error=None, *, timeout=660):
        """Return immediately; callbacks run on Qt's thread after a response."""
        future = Future()
        if not self._alive:
            future.set_exception(ConnectionError('Herro application core is disconnected'))
            if on_error:
                on_error(str(future.exception()))
            return future
        self._next_id += 1
        request_id = self._next_id
        self._pending[request_id] = (future, time.monotonic() + timeout, callback, on_error)
        try:
            self._enqueue({'id': request_id, 'op': operation, 'args': arguments or {}})
        except (ValueError, TypeError, queue.Full) as exc:
            self._finish(request_id, error=f'Cannot queue {operation}: {exc}')
        return future

    def notify(self, operation, arguments=None):
        """Queue a bounded liveness/view notification without a pending reply."""
        if not self._alive:
            return False
        try:
            self._enqueue({'op': operation, 'args': arguments or {}})
            return True
        except (ValueError, TypeError, queue.Full):
            self._closed.emit('Herro interface transport is congested')
            return False

    def _enqueue(self, message):
        encoded = json.dumps(message, ensure_ascii=False, allow_nan=False,
                             separators=(',', ':')).encode('utf-8') + b'\n'
        if len(encoded) > MAX_MESSAGE_BYTES:
            raise ValueError('Interface message exceeds the transport limit')
        self._outgoing.put_nowait(encoded)

    def dispatch_message(self, message):
        if not isinstance(message, dict):
            self._disconnect('Invalid response from Herro application core')
            return
        if 'event' in message:
            self.event.emit(str(message['event']), message.get('data'))
            return
        request_id = message.get('id')
        if request_id is None:
            return
        # Numeric IDs remain integers in JSON. Accept their string form as well
        # for diagnostics clients that preserve all identifiers as strings.
        try:
            request_id = int(request_id)
        except (TypeError, ValueError):
            return
        if message.get('ok', 'error' not in message):
            self._finish(request_id, result=message.get('result'))
        else:
            error = message.get('error', 'Herro application request failed')
            if isinstance(error, dict):
                error = error.get('message') or error.get('detail') or str(error)
            self._finish(request_id, error=str(error))

    def _finish(self, request_id, result=None, error=None):
        record = self._pending.pop(request_id, None)
        if record is None:
            return
        future, _, callback, on_error = record
        if future.done():
            return
        try:
            if error is not None:
                future.set_exception(RuntimeError(error))
                if on_error:
                    on_error(error)
            else:
                future.set_result(result)
                if callback:
                    callback(result)
        except Exception:
            # A stale/deleted widget must not take down pipe handling or prevent
            # other requests from receiving their response.
            log.exception('Herro view response callback failed')

    def _expire(self):
        now = time.monotonic()
        for request_id, record in list(self._pending.items()):
            if record[1] <= now:
                self._finish(request_id, error='Herro application response timed out')

    def _read(self):
        try:
            while self._alive:
                line = self._reader.readline(MAX_MESSAGE_BYTES + 1)
                if not line:
                    self._closed.emit('Herro application core closed its connection')
                    return
                if len(line) > MAX_MESSAGE_BYTES or not line.endswith(b'\n'):
                    self._closed.emit('Invalid or oversized Herro interface frame')
                    return
                self._received.emit(json.loads(line.decode('utf-8')))
        except Exception as exc:
            self._closed.emit(f'Herro interface read failed: {exc}')

    def _write(self):
        try:
            while self._alive:
                encoded = self._outgoing.get()
                if encoded is None:
                    return
                view = memoryview(encoded)
                while view:
                    count = self._writer.write(view)
                    if count is None:
                        # Buffered file objects may return None only for an
                        # unsuccessful nonblocking write. These inherited pipes
                        # are blocking; treat it as a broken transport.
                        raise BrokenPipeError('No progress writing Herro interface frame')
                    if count <= 0:
                        raise BrokenPipeError('Herro interface pipe closed')
                    view = view[count:]
                self._writer.flush()
        except Exception as exc:
            self._closed.emit(f'Herro interface write failed: {exc}')

    def _disconnect(self, reason):
        if not self._alive:
            return
        self._alive = False
        self._timeouts.stop()
        for request_id in list(self._pending):
            self._finish(request_id, error=reason)
        self.disconnected.emit(reason)

    def close(self):
        self._alive = False
        self._timeouts.stop()
        try:
            self._outgoing.put_nowait(None)
        except queue.Full:
            pass
