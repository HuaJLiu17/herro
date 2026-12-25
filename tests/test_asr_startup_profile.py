"""Opt-in startup diagnostics expose operation timings, never speech content."""
import json

from herro.asr_worker import _startup_profile


def test_startup_profile_is_opt_in_and_metadata_only(tmp_path, monkeypatch):
    monkeypatch.delenv('HERRO_STARTUP_PROFILE_DIR', raising=False)
    _startup_profile('processor_load', (100, 10), 200, 40)
    assert not list(tmp_path.iterdir())
    monkeypatch.setenv('HERRO_STARTUP_PROFILE_DIR', str(tmp_path))
    _startup_profile('processor_load', (100, 10), 200, 40)
    records = list(tmp_path.glob('asr-worker-*.jsonl'))
    assert len(records) == 1
    row = json.loads(records[0].read_text())
    assert set(row) == {'source', 'pid', 'stage', 'started_qpc_ns', 'ended_qpc_ns',
                        'elapsed_ms', 'process_cpu_ms'}
    assert row['source'] == 'python-asr'
    assert row['stage'] == 'processor_load'
    assert row['started_qpc_ns'] == 100
    assert row['ended_qpc_ns'] == 200
    assert row['elapsed_ms'] == 0.0001
    assert row['process_cpu_ms'] == 0.00003


def test_bad_diagnostic_destination_does_not_disable_inference(tmp_path, monkeypatch):
    blocked = tmp_path / 'existing-file'
    blocked.write_text('keep')
    monkeypatch.setenv('HERRO_STARTUP_PROFILE_DIR', str(blocked))
    _startup_profile('weights_load', (100, 10), 200, 40)
    assert blocked.read_text() == 'keep'
