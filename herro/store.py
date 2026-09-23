"""SQLite storage for dictation history and the personal dictionary."""
from __future__ import annotations

import sqlite3
import threading
import time
from dataclasses import dataclass
from pathlib import Path

TYPING_WPM = 80  # typing speed the "minutes saved" stat compares dictation against

SEED_DICTIONARY = [
    ("Herro", "harrow, herrow, hurrel, hurrell, hero app"),
    ("Claude Code", "cloud code, claw code, clawed code, clod code"),
    ("Claude", "clawed, claud"),
    ("Parakeet", "parakeets"),
    ("Wispr Flow", "whisper flow, whisperflow"),
    ("Jev", "jeff, jove, jeve, juev, jeuv, jeuve, jueve"),
    ("TypeSafe", "Type Safe"),
    ("Lewis", "louis, luis, louie"),
]


@dataclass
class HistoryItem:
    id: int
    created: float
    raw: str
    text: str
    duration: float
    latency: float
    app: str
    speech: float | None = None  # seconds of actual speech (pauses excluded)

    @property
    def corrected(self) -> bool:
        return self.raw.strip() != self.text.strip()


@dataclass
class DictEntry:
    id: int
    word: str
    sounds_like: list[str]


class Store:
    def __init__(self, path: Path):
        self._db = sqlite3.connect(path, check_same_thread=False)
        self._lock = threading.Lock()
        with self._lock, self._db:
            self._db.execute("PRAGMA journal_mode=WAL")
            self._db.execute("PRAGMA synchronous=NORMAL")
            self._db.executescript(
                """
                CREATE TABLE IF NOT EXISTS history(
                    id INTEGER PRIMARY KEY, created REAL, raw TEXT, text TEXT,
                    duration REAL, latency REAL, app TEXT);
                CREATE TABLE IF NOT EXISTS dictionary(
                    id INTEGER PRIMARY KEY, word TEXT UNIQUE COLLATE NOCASE, sounds_like TEXT);
                CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
                CREATE INDEX IF NOT EXISTS idx_history_created ON history(created DESC);
                """
            )
            columns = {r[1] for r in self._db.execute("PRAGMA table_info(history)")}
            if "speech" not in columns:
                self._db.execute("ALTER TABLE history ADD COLUMN speech REAL")
            seeded = self._db.execute("SELECT 1 FROM meta WHERE key='seeded'").fetchone()
            if not seeded:
                self._db.executemany("INSERT OR IGNORE INTO dictionary(word, sounds_like) VALUES(?,?)", SEED_DICTIONARY)
                self._db.execute("INSERT INTO meta VALUES('seeded','1')")

    # history -------------------------------------------------------------
    def add_history(self, raw: str, text: str, duration: float, latency: float, app: str,
                    speech: float | None = None) -> None:
        with self._lock, self._db:
            self._db.execute(
                "INSERT INTO history(created, raw, text, duration, latency, app, speech) VALUES(?,?,?,?,?,?,?)",
                (time.time(), raw, text, duration, latency, app, speech),
            )

    def history(self, query: str = "", limit: int = 300) -> list[HistoryItem]:
        sql = "SELECT id, created, raw, text, duration, latency, app, speech FROM history"
        args: tuple = ()
        if query:
            sql += " WHERE text LIKE ? OR app LIKE ?"
            args = (f"%{query}%", f"%{query}%")
        sql += " ORDER BY created DESC LIMIT ?"
        with self._lock:
            rows = self._db.execute(sql, (*args, limit)).fetchall()
        return [HistoryItem(*r) for r in rows]

    def delete_history(self, item_id: int) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM history WHERE id=?", (item_id,))

    def clear_history(self) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM history")

    def stats(self) -> dict:
        with self._lock:
            rows = self._db.execute("SELECT text, duration, speech FROM history").fetchall()
        words = sum(len(t.split()) for t, _, _ in rows)
        # Speaking speed counts only time you were actually speaking; silence while the key is
        # held doesn't count. Older dictations, recorded before speech time was measured, fall
        # back to the full held duration.
        seconds = sum((sp if sp is not None else d) or 0 for _, d, sp in rows)
        return {
            "sessions": len(rows),
            "words": words,
            "wpm": round(words / (seconds / 60)) if seconds > 5 else 0,
            # Minutes saved compared with typing the same words at TYPING_WPM.
            "saved_min": max(0, round(words / TYPING_WPM - seconds / 60)),
        }

    # dictionary ----------------------------------------------------------
    def dictionary(self) -> list[DictEntry]:
        with self._lock:
            rows = self._db.execute("SELECT id, word, sounds_like FROM dictionary ORDER BY word COLLATE NOCASE").fetchall()
        return [DictEntry(i, w, split_aliases(s)) for i, w, s in rows]

    def upsert_word(self, word: str, sounds_like: str) -> None:
        aliases = ", ".join(split_aliases(sounds_like))
        with self._lock, self._db:
            self._db.execute(
                "INSERT INTO dictionary(word, sounds_like) VALUES(?,?) "
                "ON CONFLICT(word) DO UPDATE SET word=excluded.word, sounds_like=excluded.sounds_like",
                (word.strip(), aliases),
            )

    def delete_word(self, entry_id: int) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM dictionary WHERE id=?", (entry_id,))


def split_aliases(text: str | None) -> list[str]:
    return [a.strip() for a in (text or "").split(",") if a.strip()]
