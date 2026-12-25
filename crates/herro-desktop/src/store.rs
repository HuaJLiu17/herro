//! SQLite compatibility layer. The coordinator is its only application owner.
use herro_core::context::casefold;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SEEDS: &[(&str, &str)] = &[
    ("Herro", "harrow, herrow, hurrow, hurrel, hurrell"),
    (
        "Claude Code",
        "cloud code, claw code, clawed code, clod code",
    ),
    ("Claude", "clawed, claud"),
    ("Wispr Flow", "whisper flow, whisperflow"),
    ("Jev", "jeff, jove, jeve, juev, jeuv, jeuve, jueve"),
    ("TypeSafe", "Type Safe"),
    ("Lewis", "louis, luis, louie"),
];
const OLD_HERRO_SEED: &str = "harrow, herrow, hurrel, hurrell, hero app";

pub struct Store {
    db: Connection,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}

fn trim(value: &str) -> &str {
    value.trim_matches(python_space)
}

fn aliases(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

fn required_string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} must be text"))
}

fn required_i64(args: &Value, key: &str) -> Result<i64, String> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{key} must be an integer"))
}

fn required_number(args: &Value, key: &str) -> Result<f64, String> {
    args.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key} must be a finite number"))
}

fn sql_error(context: &str, error: rusqlite::Error) -> String {
    format!("{context}: {error}")
}

fn history_row(row: &Row<'_>) -> rusqlite::Result<Value> {
    let raw: Option<String> = row.get(2)?;
    let text: Option<String> = row.get(3)?;
    let corrected = trim(raw.as_deref().unwrap_or("")) != trim(text.as_deref().unwrap_or(""));
    Ok(json!({
        "id": row.get::<_, i64>(0)?, "created": row.get::<_, Option<f64>>(1)?,
        "raw": raw, "text": text, "duration": row.get::<_, Option<f64>>(4)?,
        "latency": row.get::<_, Option<f64>>(5)?, "app": row.get::<_, Option<String>>(6)?,
        "speech": row.get::<_, Option<f64>>(7)?, "corrected": corrected
    }))
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut db = Connection::open(path)
            .map_err(|e| format!("Open history database {}: {e}", path.display()))?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(|e| sql_error("Set database busy timeout", e))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA journal_size_limit=1048576;")
            .map_err(|e| sql_error("Configure history database", e))?;
        let tx = db
            .transaction()
            .map_err(|e| sql_error("Begin database compatibility transaction", e))?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS history(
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
                scope TEXT, alias TEXT, word TEXT,
                UNIQUE(scope, alias COLLATE NOCASE, word COLLATE NOCASE));",
        )
        .map_err(|e| sql_error("Create compatible database schema", e))?;
        let has_speech = {
            let mut statement = tx
                .prepare("PRAGMA table_info(history)")
                .map_err(|e| sql_error("Inspect history schema", e))?;
            let rows = statement
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| sql_error("Inspect history columns", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| sql_error("Read history columns", e))?
                .iter()
                .any(|name| name == "speech")
        };
        if !has_speech {
            tx.execute("ALTER TABLE history ADD COLUMN speech REAL", [])
                .map_err(|e| sql_error("Add legacy speech timing column", e))?;
        }
        let seeded = tx
            .query_row("SELECT 1 FROM meta WHERE key='seeded'", [], |_| Ok(()))
            .optional()
            .map_err(|e| sql_error("Read dictionary seed marker", e))?
            .is_some();
        if seeded {
            tx.execute(
                "UPDATE dictionary SET sounds_like=? WHERE word='Herro' AND sounds_like=?",
                params![SEEDS[0].1, OLD_HERRO_SEED],
            )
            .map_err(|e| sql_error("Upgrade unchanged legacy dictionary seed", e))?;
        } else {
            for (word, sounds_like) in SEEDS {
                tx.execute(
                    "INSERT OR IGNORE INTO dictionary(word,sounds_like) VALUES(?,?)",
                    params![word, sounds_like],
                )
                .map_err(|e| sql_error("Seed dictionary", e))?;
            }
            tx.execute("INSERT INTO meta VALUES('seeded','1')", [])
                .map_err(|e| sql_error("Record dictionary seed marker", e))?;
        }
        tx.commit()
            .map_err(|e| sql_error("Commit database compatibility transaction", e))?;
        Ok(Self { db })
    }

    pub fn backup(&self, destination: &Path) -> Result<(), String> {
        if destination.exists() {
            return Err(format!(
                "Backup destination already exists: {}",
                destination.display()
            ));
        }
        let mut destination_db = Connection::open(destination)
            .map_err(|e| format!("Create database backup {}: {e}", destination.display()))?;
        let backup = rusqlite::backup::Backup::new(&self.db, &mut destination_db)
            .map_err(|e| sql_error("Start consistent database backup", e))?;
        backup
            .run_to_completion(128, Duration::from_millis(10), None)
            .map_err(|e| sql_error("Complete database backup", e))
    }

    fn dictionary(&self) -> Result<Vec<Value>, String> {
        let mut statement = self
            .db
            .prepare("SELECT id,word,sounds_like FROM dictionary ORDER BY word COLLATE NOCASE")
            .map_err(|e| sql_error("Prepare dictionary read", e))?;
        statement.query_map([], |r| {
            let sounds_like: Option<String> = r.get(2)?;
            Ok(json!({"id": r.get::<_,i64>(0)?, "word": r.get::<_,String>(1)?, "sounds_like": aliases(sounds_like.as_deref().unwrap_or(""))}))
        }).map_err(|e| sql_error("Read dictionary", e))?.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| sql_error("Decode dictionary", e))
    }

    fn allowed(&self, scope: &str, old: &str, new: &str) -> Result<bool, String> {
        let denied = self.db.query_row("SELECT 1 FROM denied_terms WHERE scope=? AND alias=? COLLATE NOCASE AND word=? COLLATE NOCASE", params![scope, old, new], |_| Ok(())).optional().map_err(|e| sql_error("Check correction denial", e))?.is_some();
        let learned = self
            .db
            .query_row(
                "SELECT 1 FROM learned_terms WHERE scope=? AND alias=? COLLATE NOCASE",
                params![scope, old],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| sql_error("Check learned correction", e))?
            .is_some();
        Ok(!denied && !learned)
    }

    pub fn dispatch(&self, method: &str, args: &Value) -> Result<Value, String> {
        match method {
            "history" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or("");
                let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(300);
                let mut statement = self.db.prepare(if query.is_empty() {
                    "SELECT id,created,raw,text,duration,latency,app,speech FROM history ORDER BY created DESC LIMIT ?1"
                } else {
                    "SELECT id,created,raw,text,duration,latency,app,speech FROM history WHERE text LIKE ?2 OR raw LIKE ?2 OR app LIKE ?2 ORDER BY created DESC LIMIT ?1"
                }).map_err(|e| sql_error("Prepare history search", e))?;
                let rows = if query.is_empty() {
                    statement.query_map(params![limit], history_row)
                } else {
                    statement.query_map(params![limit, format!("%{query}%")], history_row)
                }
                .map_err(|e| sql_error("Search history", e))?;
                Ok(Value::Array(
                    rows.collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(|e| sql_error("Decode history", e))?,
                ))
            }
            "add_history" => {
                let created = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|e| format!("Read history timestamp: {e}"))?
                    .as_secs_f64();
                let speech = match args.get("speech") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(
                        v.as_f64()
                            .filter(|n| n.is_finite())
                            .ok_or("speech must be a finite number or null")?,
                    ),
                };
                self.db.execute("INSERT INTO history(created,raw,text,duration,latency,app,speech) VALUES(?,?,?,?,?,?,?)", params![created, required_string(args,"raw")?, required_string(args,"text")?, required_number(args,"duration")?, required_number(args,"latency")?, required_string(args,"app")?, speech]).map_err(|e| sql_error("Save dictation history", e))?;
                Ok(Value::Null)
            }
            "delete_history" => self.execute(
                "DELETE FROM history WHERE id=?",
                required_i64(args, "item_id")?,
                "Delete history entry",
            ),
            "clear_history" => {
                self.db
                    .execute("DELETE FROM history", [])
                    .map_err(|e| sql_error("Clear history", e))?;
                Ok(Value::Null)
            }
            "stats" => {
                let mut statement = self
                    .db
                    .prepare("SELECT text,duration,speech FROM history")
                    .map_err(|e| sql_error("Prepare history statistics", e))?;
                let rows = statement
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<f64>>(1)?,
                            r.get::<_, Option<f64>>(2)?,
                        ))
                    })
                    .map_err(|e| sql_error("Read history statistics", e))?;
                let (mut sessions, mut words, mut seconds) = (0_i64, 0_i64, 0.0_f64);
                for row in rows {
                    let (text, duration, speech) =
                        row.map_err(|e| sql_error("Decode history statistics", e))?;
                    sessions += 1;
                    words += text
                        .as_deref()
                        .unwrap_or("")
                        .split(python_space)
                        .filter(|word| !word.is_empty())
                        .count() as i64;
                    seconds += speech.or(duration).unwrap_or(0.0);
                }
                let wpm = if seconds > 5.0 {
                    (words as f64 / (seconds / 60.0)).round_ties_even() as i64
                } else {
                    0
                };
                let saved_min =
                    ((words as f64 / 80.0 - seconds / 60.0).round_ties_even() as i64).max(0);
                Ok(json!({"sessions":sessions,"words":words,"wpm":wpm,"saved_min":saved_min}))
            }
            "dictionary" => Ok(Value::Array(self.dictionary()?)),
            "upsert_word" => {
                let word = trim(required_string(args, "word")?);
                let sounds_like = aliases(required_string(args, "sounds_like")?).join(", ");
                self.db.execute("INSERT INTO dictionary(word,sounds_like) VALUES(?,?) ON CONFLICT(word) DO UPDATE SET word=excluded.word,sounds_like=excluded.sounds_like", params![word,sounds_like]).map_err(|e| sql_error("Save dictionary entry", e))?;
                Ok(Value::Null)
            }
            "delete_word" => self.execute(
                "DELETE FROM dictionary WHERE id=?",
                required_i64(args, "entry_id")?,
                "Delete dictionary entry",
            ),
            "dictionary_for" => {
                let scope = required_string(args, "scope")?;
                let mut base = self.dictionary()?;
                let mut statement = self.db.prepare("SELECT id,word,alias FROM learned_terms WHERE scope IN ('global',?) ORDER BY scope='global'").map_err(|e| sql_error("Prepare scoped dictionary", e))?;
                let learned = statement
                    .query_map([scope], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|e| sql_error("Read scoped dictionary", e))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| sql_error("Decode scoped dictionary", e))?;
                let masked: HashSet<String> = learned
                    .iter()
                    .map(|(_, _, alias)| casefold(alias))
                    .collect();
                for entry in &mut base {
                    if let Some(items) = entry["sounds_like"].as_array_mut() {
                        items.retain(|alias| {
                            !masked.contains(&casefold(alias.as_str().unwrap_or("")))
                        });
                    }
                }
                base.extend(
                    learned.into_iter().map(
                        |(id, word, alias)| json!({"id":-id,"word":word,"sounds_like":[alias]}),
                    ),
                );
                Ok(Value::Array(base))
            }
            "correction_allowed" | "remember_correction" | "deny_correction" => {
                let scope = required_string(args, "scope")?;
                let old = required_string(args, "old")?;
                let new = required_string(args, "new")?;
                if method == "deny_correction" {
                    self.db
                        .execute(
                            "INSERT OR IGNORE INTO denied_terms VALUES(?,?,?)",
                            params![scope, old, new],
                        )
                        .map_err(|e| sql_error("Save correction denial", e))?;
                    return Ok(Value::Null);
                }
                let allowed = self.allowed(scope, old, new)?;
                if method == "remember_correction" && allowed {
                    self.db
                        .execute(
                            "INSERT OR IGNORE INTO learned_terms(scope,word,alias) VALUES(?,?,?)",
                            params![scope, new, old],
                        )
                        .map_err(|e| sql_error("Remember correction", e))?;
                }
                Ok(json!(allowed))
            }
            "learned_terms" => {
                let mut statement = self
                    .db
                    .prepare("SELECT id,scope,word,alias FROM learned_terms ORDER BY scope,word")
                    .map_err(|e| sql_error("Prepare learned-term list", e))?;
                let rows = statement
                    .query_map([], |r| {
                        Ok(json!([
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?
                        ]))
                    })
                    .map_err(|e| sql_error("Read learned terms", e))?;
                Ok(Value::Array(
                    rows.collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(|e| sql_error("Decode learned terms", e))?,
                ))
            }
            "forget_term" => self.execute(
                "DELETE FROM learned_terms WHERE id=?",
                required_i64(args, "term_id")?,
                "Forget learned term",
            ),
            "snippets" => {
                let mut statement = self
                    .db
                    .prepare("SELECT id,trigger,text FROM snippets ORDER BY trigger COLLATE NOCASE")
                    .map_err(|e| sql_error("Prepare snippets", e))?;
                let rows = statement.query_map([], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"trigger":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?}))).map_err(|e| sql_error("Read snippets", e))?;
                Ok(Value::Array(
                    rows.collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(|e| sql_error("Decode snippets", e))?,
                ))
            }
            "save_snippet" => {
                let trigger = trim(required_string(args, "trigger")?);
                let text = trim(required_string(args, "text")?);
                if trigger.is_empty()
                    || trigger.chars().count() > 120
                    || text.is_empty()
                    || text.chars().count() > 12000
                {
                    return Err(
                        "Use a trigger of 1-120 characters and expansion of 1-12,000 characters"
                            .into(),
                    );
                }
                match args.get("entry_id") {
                    None | Some(Value::Null) => self.db.execute(
                        "INSERT INTO snippets(trigger,text) VALUES(?,?)",
                        params![trigger, text],
                    ),
                    Some(id) => self.db.execute(
                        "UPDATE snippets SET trigger=?,text=? WHERE id=?",
                        params![
                            trigger,
                            text,
                            id.as_i64().ok_or("entry_id must be an integer or null")?
                        ],
                    ),
                }
                .map_err(|e| sql_error("Save snippet", e))?;
                Ok(Value::Null)
            }
            "delete_snippet" => self.execute(
                "DELETE FROM snippets WHERE id=?",
                required_i64(args, "entry_id")?,
                "Delete snippet",
            ),
            "integrity_check" => {
                let result: String = self
                    .db
                    .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                    .map_err(|e| sql_error("Check database integrity", e))?;
                Ok(json!(result))
            }
            "close" | "checkpoint" => {
                self.db
                    .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
                    .map_err(|e| sql_error("Checkpoint history database", e))?;
                Ok(Value::Null)
            }
            _ => Err(format!("Unknown storage method: {method}")),
        }
    }

    fn execute(&self, sql: &str, id: i64, context: &str) -> Result<Value, String> {
        self.db
            .execute(sql, [id])
            .map_err(|e| sql_error(context, e))?;
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn test_path() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "herro-rust-store-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        root.join("test.db")
    }

    #[test]
    fn legacy_schema_migrates_without_losing_rows_or_custom_seed() {
        let path = test_path();
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE history(id INTEGER PRIMARY KEY,created REAL,raw TEXT,text TEXT,duration REAL,latency REAL,app TEXT); INSERT INTO history VALUES(42,1.5,'heard','written',7.5,0.2,'editor'); CREATE TABLE dictionary(id INTEGER PRIMARY KEY,word TEXT UNIQUE COLLATE NOCASE,sounds_like TEXT); INSERT INTO dictionary VALUES(19,'Herro','my custom alias'); CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT); INSERT INTO meta VALUES('seeded','1');").unwrap();
        drop(db);
        let store = Store::open(&path).unwrap();
        let history = store.dispatch("history", &json!({})).unwrap();
        assert_eq!(history[0]["id"], 42);
        assert_eq!(history[0]["speech"], Value::Null);
        assert_eq!(history[0]["corrected"], true);
        assert_eq!(
            store.dispatch("dictionary", &json!({})).unwrap()[0]["sounds_like"],
            json!(["my custom alias"])
        );
        assert_eq!(store.dispatch("integrity_check", &json!({})).unwrap(), "ok");
        let mode: String = store
            .db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn seeded_reopen_does_not_reseed_or_change_all_six_table_contents() {
        let path = test_path();
        let store = Store::open(&path).unwrap();
        store
            .db
            .execute(
                "INSERT INTO history VALUES(98,12.5,'Straße','STRASSE',1.5,0.2,'app',NULL)",
                [],
            )
            .unwrap();
        store
            .db
            .execute("INSERT INTO snippets VALUES(71,'greet','Hi\nLewis')", [])
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO learned_terms VALUES(72,'global','Jev','jove')",
                [],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO denied_terms VALUES('mail','cloud','Claude')",
                [],
            )
            .unwrap();
        let snapshot = |db: &Connection| -> Vec<Vec<Vec<Value>>> {
            [
                "history",
                "dictionary",
                "meta",
                "snippets",
                "learned_terms",
                "denied_terms",
            ]
            .iter()
            .map(|table| {
                let mut statement = db
                    .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                    .unwrap();
                let cols = statement.column_count();
                statement
                    .query_map([], |r| {
                        Ok((0..cols)
                            .map(|i| match r.get_ref(i).unwrap() {
                                rusqlite::types::ValueRef::Null => Value::Null,
                                rusqlite::types::ValueRef::Integer(n) => json!(n),
                                rusqlite::types::ValueRef::Real(n) => json!(n),
                                rusqlite::types::ValueRef::Text(s) => {
                                    json!(String::from_utf8_lossy(s))
                                }
                                rusqlite::types::ValueRef::Blob(b) => json!(b),
                            })
                            .collect())
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap()
            })
            .collect()
        };
        let before = snapshot(&store.db);
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(snapshot(&reopened.db), before);
    }

    #[test]
    fn history_crud_search_and_python_rounding() {
        let store = Store::open(&test_path()).unwrap();
        store.dispatch("add_history",&json!({"raw":"hurrow","text":"Herro","duration":300,"latency":0.2,"app":"editor","speech":5.0})).unwrap();
        let items = store
            .dispatch("history", &json!({"query":"hurrow"}))
            .unwrap();
        assert_eq!(items.as_array().unwrap().len(), 1);
        assert_eq!(store.dispatch("stats", &json!({})).unwrap()["wpm"], 0);
        store
            .dispatch("delete_history", &json!({"item_id":items[0]["id"]}))
            .unwrap();
        store.dispatch("add_history",&json!({"raw":"x","text":vec!["word";800].join(" "),"duration":300,"latency":0.2,"app":"app"})).unwrap();
        assert_eq!(store.dispatch("stats", &json!({})).unwrap()["saved_min"], 5);
        store.dispatch("clear_history", &json!({})).unwrap();
        assert_eq!(store.dispatch("history", &json!({})).unwrap(), json!([]));
    }

    #[test]
    fn learning_denial_scopes_and_unicode_alias_masking() {
        let path = test_path();
        let store = Store::open(&path).unwrap();
        store
            .dispatch(
                "upsert_word",
                &json!({"word":"Street","sounds_like":" Straße, avenue, "}),
            )
            .unwrap();
        assert_eq!(
            store
                .dispatch(
                    "remember_correction",
                    &json!({"scope":"mail","old":"STRASSE","new":"Straße"})
                )
                .unwrap(),
            true
        );
        assert_eq!(
            store
                .dispatch(
                    "remember_correction",
                    &json!({"scope":"mail","old":"strasse","new":"other"})
                )
                .unwrap(),
            false
        );
        let entries = store
            .dispatch("dictionary_for", &json!({"scope":"mail"}))
            .unwrap();
        let street = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["word"] == "Street")
            .unwrap();
        assert_eq!(street["sounds_like"], json!(["avenue"]));
        store
            .dispatch(
                "deny_correction",
                &json!({"scope":"global","old":"jove","new":"Jev"}),
            )
            .unwrap();
        assert_eq!(
            store
                .dispatch(
                    "correction_allowed",
                    &json!({"scope":"global","old":"JOVE","new":"JEV"})
                )
                .unwrap(),
            false
        );
        let terms = store.dispatch("learned_terms", &json!({})).unwrap();
        let term_id = terms[0][0].clone();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.dispatch("learned_terms", &json!({})).unwrap(), terms);
        store
            .dispatch("forget_term", &json!({"term_id":term_id}))
            .unwrap();
        assert_eq!(
            store.dispatch("learned_terms", &json!({})).unwrap(),
            json!([])
        );
    }

    #[test]
    fn snippets_preserve_unicode_and_newlines_and_backup_is_consistent() {
        let path = test_path();
        let store = Store::open(&path).unwrap();
        store
            .dispatch(
                "save_snippet",
                &json!({"trigger":" résumé ","text":" First\nSecond 😀 "}),
            )
            .unwrap();
        let list = store.dispatch("snippets", &json!({})).unwrap();
        assert_eq!(list[0]["text"], "First\nSecond 😀");
        store
            .dispatch(
                "save_snippet",
                &json!({"trigger":"résumé","text":"changed","entry_id":list[0]["id"]}),
            )
            .unwrap();
        assert!(
            store
                .dispatch("save_snippet", &json!({"trigger":"x","text":""}))
                .is_err()
        );
        let backup = path.with_file_name("snapshot.db");
        store.backup(&backup).unwrap();
        assert!(store.backup(&backup).is_err());
        let copy = Store::open(&backup).unwrap();
        assert_eq!(
            copy.dispatch("snippets", &json!({})).unwrap()[0]["text"],
            "changed"
        );
        store
            .dispatch("delete_snippet", &json!({"entry_id":list[0]["id"]}))
            .unwrap();
        assert_eq!(store.dispatch("snippets", &json!({})).unwrap(), json!([]));
    }

    #[test]
    fn scoped_alias_masking_uses_exact_python_unicode_15_casefold() {
        let store = Store::open(&test_path()).unwrap();
        store
            .dispatch(
                "upsert_word",
                &json!({"word":"Georgian", "sounds_like":"Ა, remaining"}),
            )
            .unwrap();
        store
            .dispatch(
                "remember_correction",
                &json!({"scope":"mail", "old":"ა", "new":"Learned"}),
            )
            .unwrap();
        let entries = store
            .dispatch("dictionary_for", &json!({"scope":"mail"}))
            .unwrap();
        let entry = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["word"] == "Georgian")
            .unwrap();
        assert_eq!(entry["sounds_like"], json!(["remaining"]));
    }
}
