from pathlib import Path
from herro.store import Store


def test_store_wal_and_index(tmp_path: Path):
    db_path = tmp_path / "test.db"
    store = Store(db_path)

    # Verify WAL mode
    cur = store._db.execute("PRAGMA journal_mode")
    mode = cur.fetchone()[0]
    assert mode.lower() == "wal"

    # Verify idx_history_created index exists
    cur = store._db.execute("SELECT name FROM sqlite_master WHERE type='index' AND name='idx_history_created'")
    assert cur.fetchone() is not None

    # Test history insertion and retrieval
    store.add_history("raw audio", "cleaned text", 2.5, 0.3, "notepad")
    items = store.history()
    assert len(items) == 1
    assert items[0].raw == "raw audio"
    assert items[0].text == "cleaned text"
    assert items[0].app == "notepad"
