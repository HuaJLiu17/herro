"""SQLite storage for dictation history and the personal dictionary."""
from __future__ import annotations

import sqlite3
import threading
import time
from dataclasses import dataclass
from pathlib import Path

TYPING_WPM = 80  # typing speed the "minutes saved" stat compares dictation against

SEED_DICTIONARY = [
    ("Herro", "harrow, herrow, hurrow, hurrel, hurrell"),
    ("Claude Code", "cloud code, claw code, clawed code, clod code"),
    ("Claude", "clawed, claud"),
    ("Wispr Flow", "whisper flow, whisperflow"),
    ("Jev", "jeff, jove, jeve, juev, jeuv, jeuve, jueve"),
    ("TypeSafe", "Type Safe"),
    ("Lewis", "louis, luis, louie"),
]
_OLD_HERRO_SEED = "harrow, herrow, hurrel, hurrell, hero app"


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


@dataclass
class Snippet:
    id: int
    trigger: str
    text: str


class Store:
    def __init__(self, path: Path):
        self._db = sqlite3.connect(path, check_same_thread=False)
        self._lock = threading.Lock()
        self._stats_cache: dict | None = None
        self._dict_cache: list[DictEntry] | None = None
        with self._lock, self._db:
            self._db.execute("PRAGMA journal_mode=WAL")
            self._db.execute("PRAGMA synchronous=NORMAL")
            self._db.execute("PRAGMA journal_size_limit=1048576")
            self._db.executescript(
                """
                CREATE TABLE IF NOT EXISTS history(
                    id INTEGER PRIMARY KEY, created REAL, raw TEXT, text TEXT,
                    duration REAL, latency REAL, app TEXT);
                CREATE TABLE IF NOT EXISTS dictionary(
                    id INTEGER PRIMARY KEY, word TEXT UNIQUE COLLATE NOCASE, sounds_like TEXT);
                CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
                CREATE TABLE IF NOT EXISTS snippets(
                    id INTEGER PRIMARY KEY, trigger TEXT UNIQUE COLLATE NOCASE, text TEXT NOT NULL);
                CREATE INDEX IF NOT EXISTS idx_history_created ON history(created DESC);
                CREATE TABLE IF NOT EXISTS learned_terms(
                    id INTEGER PRIMARY KEY, scope TEXT, word TEXT, alias TEXT,
                    UNIQUE(scope, alias COLLATE NOCASE));
                CREATE TABLE IF NOT EXISTS denied_terms(
                    scope TEXT, alias TEXT, word TEXT, UNIQUE(scope, alias COLLATE NOCASE, word COLLATE NOCASE));
                """
            )
            columns = {r[1] for r in self._db.execute("PRAGMA table_info(history)")}
            if "speech" not in columns:
                self._db.execute("ALTER TABLE history ADD COLUMN speech REAL")
            seeded = self._db.execute("SELECT 1 FROM meta WHERE key='seeded'").fetchone()
            if not seeded:
                self._db.executemany("INSERT OR IGNORE INTO dictionary(word, sounds_like) VALUES(?,?)", SEED_DICTIONARY)
                self._db.execute("INSERT INTO meta VALUES('seeded','1')")
            else:
                # Upgrade unmodified legacy Herro seed: add "hurrow" and drop "hero app" (which ate "app").
                self._db.execute(
                    "UPDATE dictionary SET sounds_like=? WHERE word='Herro' AND sounds_like=?",
                    (SEED_DICTIONARY[0][1], _OLD_HERRO_SEED),
                )

    def close(self) -> None:
        with self._lock:
            try:
                self._db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
                self._db.close()
            except sqlite3.Error:
                pass

    # history -------------------------------------------------------------
    def add_history(self, raw: str, text: str, duration: float, latency: float, app: str,
                    speech: float | None = None) -> None:
        with self._lock, self._db:
            self._db.execute(
                "INSERT INTO history(created, raw, text, duration, latency, app, speech) VALUES(?,?,?,?,?,?,?)",
                (time.time(), raw, text, duration, latency, app, speech),
            )
            self._stats_cache = None

    def history(self, query: str = "", limit: int = 300) -> list[HistoryItem]:
        sql = "SELECT id, created, raw, text, duration, latency, app, speech FROM history"
        args: tuple = ()
        if query:
            sql += " WHERE text LIKE ? OR raw LIKE ? OR app LIKE ?"
            args = (f"%{query}%", f"%{query}%", f"%{query}%")
        sql += " ORDER BY created DESC LIMIT ?"
        with self._lock:
            rows = self._db.execute(sql, (*args, limit)).fetchall()
        return [HistoryItem(*r) for r in rows]

    def delete_history(self, item_id: int) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM history WHERE id=?", (item_id,))
            self._stats_cache = None

    def clear_history(self) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM history")
            self._stats_cache = None

    def stats(self) -> dict:
        with self._lock:
            if self._stats_cache is not None:
                return dict(self._stats_cache)
            rows = self._db.execute("SELECT text, duration, speech FROM history").fetchall()
        words = sum(len(t.split()) for t, _, _ in rows)
        # Speaking speed counts only time you were actually speaking; silence while the key is
        # held doesn't count. Older dictations, recorded before speech time was measured, fall
        # back to the full held duration.
        seconds = sum((sp if sp is not None else d) or 0 for _, d, sp in rows)
        result = {
            "sessions": len(rows),
            "words": words,
            "wpm": round(words / (seconds / 60)) if seconds > 5 else 0,
            # Minutes saved compared with typing the same words at TYPING_WPM.
            "saved_min": max(0, round(words / TYPING_WPM - seconds / 60)),
        }
        with self._lock:
            self._stats_cache = result
        return dict(result)

    # dictionary ----------------------------------------------------------
    def dictionary(self) -> list[DictEntry]:
        with self._lock:
            if self._dict_cache is not None:
                return list(self._dict_cache)
            rows = self._db.execute("SELECT id, word, sounds_like FROM dictionary ORDER BY word COLLATE NOCASE").fetchall()
            entries = [DictEntry(i, w, split_aliases(s)) for i, w, s in rows]
            self._dict_cache = entries
            return list(entries)

    def upsert_word(self, word: str, sounds_like: str) -> None:
        aliases = ", ".join(split_aliases(sounds_like))
        with self._lock, self._db:
            self._db.execute(
                "INSERT INTO dictionary(word, sounds_like) VALUES(?,?) "
                "ON CONFLICT(word) DO UPDATE SET word=excluded.word, sounds_like=excluded.sounds_like",
                (word.strip(), aliases),
            )
            self._dict_cache = None

    def delete_word(self, entry_id: int) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM dictionary WHERE id=?", (entry_id,))
            self._dict_cache = None

    def snippets(self) -> list[Snippet]:
        with self._lock:
            return [Snippet(*row) for row in self._db.execute(
                "SELECT id, trigger, text FROM snippets ORDER BY trigger COLLATE NOCASE").fetchall()]

    def dictionary_for(self, scope):
        base = self.dictionary()
        with self._lock:
            learned = self._db.execute("SELECT id,word,alias FROM learned_terms WHERE scope IN ('global',?) ORDER BY scope='global'", (scope,)).fetchall()
        # Scoped aliases take precedence over a global alias, without changing the global dictionary.
        aliases = {alias.casefold() for _, _, alias in learned}
        return [DictEntry(e.id, e.word, [a for a in e.sounds_like if a.casefold() not in aliases]) for e in base] + [
            DictEntry(-i, word, [alias]) for i, word, alias in learned]

    def correction_allowed(self, scope, old, new):
        with self._lock:
            return not self._db.execute('SELECT 1 FROM denied_terms WHERE scope=? AND alias=? COLLATE NOCASE AND word=? COLLATE NOCASE',
                (scope, old, new)).fetchone() and not self._db.execute(
                'SELECT 1 FROM learned_terms WHERE scope=? AND alias=? COLLATE NOCASE', (scope, old)).fetchone()

    def remember_correction(self, scope, old, new):
        if not self.correction_allowed(scope, old, new):
            return False
        with self._lock, self._db:
            self._db.execute('INSERT OR IGNORE INTO learned_terms(scope,word,alias) VALUES(?,?,?)', (scope, new, old))
        return True

    def deny_correction(self, scope, old, new):
        with self._lock, self._db:
            self._db.execute('INSERT OR IGNORE INTO denied_terms VALUES(?,?,?)', (scope, old, new))

    def learned_terms(self):
        with self._lock:
            return self._db.execute('SELECT id,scope,word,alias FROM learned_terms ORDER BY scope,word').fetchall()

    def forget_term(self, term_id):
        with self._lock, self._db:
            self._db.execute('DELETE FROM learned_terms WHERE id=?', (term_id,))

    def save_snippet(self, trigger: str, text: str, entry_id: int | None = None) -> None:
        trigger, text = trigger.strip(), text.strip()
        if not trigger or len(trigger) > 120 or not text or len(text) > 12000:
            raise ValueError("Use a trigger of 1-120 characters and expansion of 1-12,000 characters")
        with self._lock, self._db:
            if entry_id is None:
                self._db.execute("INSERT INTO snippets(trigger,text) VALUES(?,?)", (trigger, text))
            else:
                self._db.execute("UPDATE snippets SET trigger=?,text=? WHERE id=?", (trigger, text, entry_id))

    def delete_snippet(self, entry_id: int) -> None:
        with self._lock, self._db:
            self._db.execute("DELETE FROM snippets WHERE id=?", (entry_id,))


def split_aliases(text: str | None) -> list[str]:
    return [a.strip() for a in (text or "").split(",") if a.strip()]

