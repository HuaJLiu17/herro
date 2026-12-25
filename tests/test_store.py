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


def test_minutes_saved_uses_80_wpm(tmp_path: Path):
    store = Store(tmp_path / "t.db")
    # 800 words spoken in 5 minutes: typing them at 80 wpm takes 10 minutes, so 5 minutes saved.
    store.add_history("x", " ".join(["word"] * 800), 300, 0.2, "app")
    assert store.stats()["saved_min"] == 5


def test_history_searches_raw_and_migrates_legacy_seed(tmp_path: Path):
    db_path = tmp_path / "legacy.db"
    store = Store(db_path)
    store.add_history("Refine my hurrow app.", "Refine my Herro app.", 3.0, 0.2, "claude", speech=2.4)
    # Searching the misheard raw transcript finds the corrected entry.
    found = store.history("hurrow")
    assert len(found) == 1 and found[0].text == "Refine my Herro app."

    # Simulate an older database with the legacy Herro seed and verify reopening upgrades it.
    with store._lock, store._db:
        store._db.execute(
            "UPDATE dictionary SET sounds_like='harrow, herrow, hurrel, hurrell, hero app' WHERE word='Herro'"
        )
    store.close()

    upgraded = Store(db_path)
    herro_entry = next(e for e in upgraded.dictionary() if e.word == "Herro")
    assert "hurrow" in herro_entry.sounds_like
    assert "hero app" not in herro_entry.sounds_like
    upgraded.close()

