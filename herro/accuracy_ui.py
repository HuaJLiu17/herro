"""Explicit local recording/import and expected-text entry for personal calibration."""
import json
import shutil
import threading
import uuid
import wave
from dataclasses import replace
from pathlib import Path
from PySide6.QtCore import Signal
from PySide6.QtWidgets import QWidget, QVBoxLayout, QHBoxLayout, QLineEdit, QPlainTextEdit, QFileDialog, QListWidget, QCheckBox
from .ui import button, label, scroll_page
from .config import APP_DIR


class AccuracyPage(QWidget):
    status_signal = Signal(str)
    done = Signal(object)

    def __init__(self, app):
        super().__init__()
        self.app = app
        self.setObjectName('Page')
        self.folder = APP_DIR / 'accuracy'
        self.manifest = self.folder / 'corpus.json'
        self.cases, self.pending, self.recorder = [], None, None
        self._paused_before = False
        self._busy = False
        self._remote_recording = False
        self._remote_request = False
        self._remote_refreshing = False
        outer = QVBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        body = QWidget()
        layout = QVBoxLayout(body)
        layout.setContentsMargins(40, 40, 40, 24)
        outer.addWidget(scroll_page(body))
        layout.addWidget(label('Accuracy', 'H1'))
        layout.addWidget(label('Build a private test set using your voice, microphone, names and everyday sentences. '
                               'Aim for 20–30 varied clips. Nothing is uploaded or recorded in the background.', 'Muted', True))
        row = QHBoxLayout()
        self.record = button('Record sample', slot=self.record_sample)
        row.addWidget(self.record)
        self.import_button = button('Import WAV', 'Ghost', self.import_audio)
        row.addWidget(self.import_button)
        layout.addLayout(row)
        self.expected = QPlainTextEdit(placeholderText='What the final writing should say (required)')
        self.expected.setMaximumHeight(110)
        self.reference = QLineEdit(placeholderText='Optional exact spoken transcript, including self-corrections')
        self.context = QLineEdit(placeholderText='Optional nearby text or names for context')
        self.app_name = QLineEdit(placeholderText='Optional app name, such as outlook or chrome')
        for widget in (self.expected, self.reference, self.context, self.app_name):
            layout.addWidget(widget)
        self.save_button = button('Save sample locally', slot=self.save_sample)
        layout.addWidget(self.save_button)
        self.samples = QListWidget()
        self.samples.currentRowChanged.connect(self.select_case)
        layout.addWidget(self.samples, 1)
        self.update_button = button('Update selected expected text', 'Ghost', self.update_case)
        layout.addWidget(self.update_button)
        row = QHBoxLayout()
        self.whisper = QCheckBox('Include optional Whisper Turbo (slower)')
        row.addWidget(self.whisper)
        self.compare_button = button('Run local comparison', 'Primary', self.compare)
        row.addWidget(self.compare_button)
        layout.addLayout(row)
        self.status = label('Samples and reports stay under this PC’s Herro data folder.', 'Muted', True)
        layout.addWidget(self.status)
        self.status_signal.connect(self.status.setText)
        self.done.connect(self.finish)

    def refresh(self):
        if getattr(self.app, 'rust_mode', False):
            if not self._remote_refreshing:
                self._remote_refreshing = True
                self.app.request('accuracy.list', {}, self._remote_refreshed, self._remote_error)
            return
        if self.manifest.is_file():
            self.cases = json.loads(self.manifest.read_text(encoding='utf-8')).get('cases', [])
        self._render_cases()

    def _render_cases(self):
        selected = self.samples.currentRow()
        self.samples.blockSignals(True)
        self.samples.clear()
        for case in self.cases:
            self.samples.addItem(f"{case['id']}: {case['expected'][:80]}")
        if 0 <= selected < len(self.cases):
            self.samples.setCurrentRow(selected)
        self.samples.blockSignals(False)

    def _remote_refreshed(self, result):
        self._remote_refreshing = False
        self._remote_state(result)

    def _remote_state(self, result):
        if not isinstance(result, dict):
            return
        if 'cases' in result:
            self.cases = result['cases']
            self._render_cases()
        if 'pending' in result:
            self.pending = True if result['pending'] else None
        if 'recording' in result:
            self._remote_recording = bool(result['recording'])
        self.record.setText('Stop sample recording' if self._remote_recording else 'Record sample')
        self.compare_button.setEnabled(not self._busy and not self._remote_recording and not self._remote_request)

    def _remote_error(self, error):
        self._remote_refreshing = False
        self._remote_request = False
        self._busy = False
        self.record.setEnabled(True)
        self.compare_button.setEnabled(not self._remote_recording)
        self.status.setText(str(error))
        if not self._remote_recording:
            self.resume()

    def _remote_call(self, operation, arguments, done):
        if self._remote_request:
            return
        self._remote_request = True
        self.compare_button.setEnabled(False)

        def completed(result):
            self._remote_request = False
            self._remote_state(result)
            done(result)
            self.compare_button.setEnabled(not self._busy and not self._remote_recording)

        try:
            self.app.request(operation, arguments, completed, self._remote_error)
        except Exception as error:
            self._remote_error(error)

    def handle_event(self, event, data):
        """Render Rust-owned progress/state; all capture and persistence stay there."""
        if event in ('accuracy_progress', 'accuracy.progress'):
            text = data.get('text', data.get('message', '')) if isinstance(data, dict) else data
            if text:
                self.status.setText(str(text))
        elif event == 'accuracy_state':
            self._remote_state(data)

    def _sample_fields(self):
        return {'expected': self.expected.toPlainText().strip(),
                'reference': self.reference.text().strip(),
                'context': self.context.text(), 'app': self.app_name.text()}

    def pause(self):
        self._paused_before = self.app.pause_action.isChecked()
        self.app.pause_action.setChecked(True)

    def resume(self):
        if not self._paused_before:
            self.app.pause_action.setChecked(False)

    def record_sample(self):
        if getattr(self.app, 'rust_mode', False):
            if self._remote_request or self._busy:
                return
            if not self._remote_recording:
                if self.app._recording or self.app._quick_busy:
                    self.status.setText('Finish the current dictation or restore operation first')
                    return
                self.pause()

                def started(result):
                    if not self.isVisible():
                        self.app.request('accuracy.cancel_recording', {},
                                         lambda value: self._remote_state({'recording': False}), self._remote_error)
                        self.resume()
                        return
                    self._remote_recording = True
                    self._remote_state({'recording': True})
                    self.status.setText('Recording only this sample. Click Stop when finished.')

                self._remote_call('accuracy.record_start', {}, started)
            else:
                def stopped(result):
                    self._remote_recording = False
                    self.pending = True
                    self._remote_state({'recording': False, 'pending': True})
                    self.resume()
                    self.status.setText('Sample held in memory. Enter intended text and save, or record again to discard it.')

                self._remote_call('accuracy.record_stop', {}, stopped)
            return
        try:
            if self.recorder is None:
                if self.app._recording or self.app._quick_busy:
                    raise ValueError('Finish the current dictation or restore operation first')
                self.pause()
                from .audio import Recorder
                self.recorder = Recorder()
                self.recorder.start(self.app.settings.microphone)
                self.record.setText('Stop sample recording')
                self.compare_button.setEnabled(False)
                self.status.setText('Recording only this sample. Click Stop when finished.')
            else:
                clip, sr = self.recorder.stop()
                self.recorder.close()
                self.recorder = None
                self.pending = (clip, sr)
                self.record.setText('Record sample')
                self.compare_button.setEnabled(True)
                self.resume()
                self.status.setText('Sample held in memory. Enter intended text and save, or record again to discard it.')
        except Exception as exc:
            if self.recorder:
                self.recorder.close()
            self.recorder = None
            self.record.setText('Record sample')
            self.resume()
            self.status.setText(str(exc))

    def import_audio(self):
        path, _ = QFileDialog.getOpenFileName(self, 'Choose local PCM WAV audio', '', 'WAV audio (*.wav)')
        if path:
            if getattr(self.app, 'rust_mode', False):
                def imported(result):
                    self.pending = True
                    self.status.setText('Audio loaded into memory. Enter intended text and save.')

                self._remote_call('accuracy.import', {'path': path}, imported)
                return
            try:
                from .accuracy import read_wav
                self.pending = read_wav(path)
                self.status.setText('Audio loaded into memory. Enter intended text and save.')
            except Exception as exc:
                self.status.setText(str(exc))

    def save_manifest(self):
        if getattr(self.app, 'rust_mode', False):
            self.refresh()
            return
        self.folder.mkdir(parents=True, exist_ok=True)
        self.manifest.write_text(json.dumps({'cases': self.cases}, indent=2, ensure_ascii=False), encoding='utf-8')
        self.refresh()

    def save_sample(self):
        expected = self.expected.toPlainText().strip()
        if self.pending is None or not expected:
            self.status.setText('Record or import audio and enter its intended text first.')
            return
        if getattr(self.app, 'rust_mode', False):
            def saved(result):
                self.pending = None
                self.status.setText('Sample saved only on this PC.')
                if not isinstance(result, dict) or 'cases' not in result:
                    self.refresh()

            self._remote_call('accuracy.save', self._sample_fields(), saved)
            return
        clip, sr = self.pending
        if len(clip) < .3 * sr or len(clip) > 120 * sr:
            self.status.setText('Use samples between 0.3 and 120 seconds.')
            return
        self.folder.mkdir(parents=True, exist_ok=True)
        identity = uuid.uuid4().hex[:12]
        filename = identity + '.wav'
        import numpy as np
        with wave.open(str(self.folder / filename), 'wb') as wav:
            wav.setnchannels(1)
            wav.setsampwidth(2)
            wav.setframerate(sr)
            wav.writeframes((np.clip(clip, -1, 1) * 32767).astype('<i2').tobytes())
        self.cases.append({'id': identity, 'audio': filename, 'expected': expected,
                           'reference': self.reference.text().strip(), 'context': self.context.text(),
                           'app': self.app_name.text(), 'voice_source': 'user'})
        self.pending = None
        self.save_manifest()
        self.status.setText('Sample saved only on this PC.')

    def select_case(self, index):
        if 0 <= index < len(self.cases):
            case = self.cases[index]
            self.expected.setPlainText(case['expected'])
            self.reference.setText(case.get('reference', ''))
            self.context.setText(case.get('context', ''))
            self.app_name.setText(case.get('app', ''))

    def update_case(self):
        index = self.samples.currentRow()
        if 0 <= index < len(self.cases) and self.expected.toPlainText().strip():
            if getattr(self.app, 'rust_mode', False):
                arguments = dict(self._sample_fields(), id=self.cases[index]['id'], index=index)
                self._remote_call('accuracy.update', arguments,
                                  lambda result: self.status.setText('Expected text updated locally.'))
                return
            self.cases[index].update(expected=self.expected.toPlainText().strip(), reference=self.reference.text(),
                                     context=self.context.text(), app=self.app_name.text())
            self.save_manifest()

    def compare(self):
        if self._busy or self.recorder or self._remote_recording or not self.cases:
            self.status.setText('Save at least one sample, then compare. A personal benchmark needs varied recordings.')
            return
        if self.app._recording or self.app._quick_busy:
            self.status.setText('Finish the current dictation or restore operation first.')
            return
        self.pause()
        self._busy = True
        self.compare_button.setEnabled(False)
        self.record.setEnabled(False)
        models = [self.app.settings.speech_model if self.app.settings.speech_model.startswith('bark_pro') else 'bark_pro'] + (['whisper_turbo'] if self.whisper.isChecked() else [])
        if getattr(self.app, 'rust_mode', False):
            def compared(result):
                try:
                    summary = result.get('summary', {})
                    message = '\n'.join(f"{name}: raw errors {row['raw_mean_word_error_rate']:.1%}, edited errors "
                        f"{row['edited_mean_word_error_rate']:.1%}, median {row['median_seconds']:.2f}s"
                        for name, row in summary.items())
                    report = result.get('report', result.get('report_path', str(self.folder / 'comparison.json')))
                    self.finish(message + '\nReport: ' + str(report))
                except (AttributeError, KeyError, TypeError, ValueError) as error:
                    self._remote_error(error)

            self._remote_call('accuracy.compare', {'models': models}, compared)
            return
        settings = replace(self.app.settings)
        def run():
            try:
                from .accuracy import run_comparison
                result = run_comparison(self.manifest, models=models, settings=settings, progress=self.status_signal.emit)
                report = self.folder / 'comparison.json'
                report.write_text(json.dumps(result, indent=2, ensure_ascii=False), encoding='utf-8')
                message = '\n'.join(f"{name}: raw errors {row['raw_mean_word_error_rate']:.1%}, edited errors "
                    f"{row['edited_mean_word_error_rate']:.1%}, median {row['median_seconds']:.2f}s" for name, row in result['summary'].items())
                self.done.emit(message + '\nReport: ' + str(report))
            except Exception as exc:
                self.done.emit(str(exc))
        threading.Thread(target=run, daemon=True, name='herro-accuracy').start()

    def finish(self, message):
        self._busy = False
        self.compare_button.setEnabled(True)
        self.record.setEnabled(True)
        self.resume()
        self.status.setText(message)

    def hideEvent(self, event):
        if getattr(self.app, 'rust_mode', False) and self._remote_recording:
            self.app.request('accuracy.cancel_recording', {},
                             lambda result: self._remote_state({'recording': False}), self._remote_error)
            self._remote_recording = False
            self.record.setText('Record sample')
            self.resume()
        if self.recorder:
            self.recorder.close()
            self.recorder = None
            self.record.setText('Record sample')
            self.resume()
        super().hideEvent(event)
