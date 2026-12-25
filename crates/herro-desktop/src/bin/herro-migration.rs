//! Read-only verification, consistent profile snapshots and measured rewrite reports.
//! This binary never restores an older database over a newer profile.
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
    types::ValueRef,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TABLES: [&str; 6] = [
    "history",
    "dictionary",
    "meta",
    "snippets",
    "learned_terms",
    "denied_terms",
];
type Result<T> = std::result::Result<T, String>;

fn main() {
    match run(std::env::args().skip(1).collect()) {
        Ok(value) => println!("{value:#}"),
        Err(error) => {
            eprintln!("{}", json!({"ok": false, "error": error}));
            std::process::exit(2);
        }
    }
}

fn run(arguments: Vec<String>) -> Result<Value> {
    let Some(command) = arguments.first() else {
        return Ok(help());
    };
    if matches!(command.as_str(), "--help" | "-h" | "help") {
        return Ok(help());
    }
    let options = parse_options(&arguments[1..])?;
    match command.as_str() {
        "backup" => {
            reject_unknown(&options, &["profile", "output"])?;
            backup_profile(
                &required_path(&options, "profile")?,
                &required_path(&options, "output")?,
            )
        }
        "verify" => {
            reject_unknown(&options, &["profile", "baseline", "allow-additions"])?;
            let result = verify_profile(
                &required_path(&options, "profile")?,
                &required_path(&options, "baseline")?,
                options.contains_key("allow-additions"),
            )?;
            if result["ok"] != true {
                // Preserve detailed, content-free differences in machine-readable stdout.
                println!("{result:#}");
                return Err(
                    "profile verification found differences; no files were modified".into(),
                );
            }
            Ok(result)
        }
        "report" => {
            reject_unknown(&options, &["project-root", "evidence", "output"])?;
            let report = rewrite_report(
                &required_path(&options, "project-root")?,
                &required_path(&options, "evidence")?,
            )?;
            if let Some(path) = options.get("output") {
                write_json_new_or_replace(Path::new(path), &report)?;
            }
            Ok(report)
        }
        _ => Err(format!("unknown command {command:?}; use --help")),
    }
}

fn help() -> Value {
    json!({"tool":"herro-migration", "commands":[
        "backup --profile PROFILE --output NEW_SNAPSHOT_DIRECTORY",
        "verify --profile PROFILE --baseline SNAPSHOT_DIRECTORY [--allow-additions]",
        "report --project-root PROJECT --evidence EVIDENCE [--output REPORT_JSON]"
    ], "privacy":"Database comparisons emit table names, counts and difference counts, never row values.",
       "rollback":"Switch launch mode only. This tool deliberately has no destructive restore command."})
}

fn parse_options(arguments: &[String]) -> Result<BTreeMap<String, String>> {
    let mut options = BTreeMap::new();
    let mut index = 0;
    while index < arguments.len() {
        let key = arguments[index]
            .strip_prefix("--")
            .ok_or_else(|| format!("expected --option, got {:?}", arguments[index]))?;
        let value = if key == "allow-additions" {
            "true".to_string()
        } else {
            index += 1;
            arguments
                .get(index)
                .filter(|v| !v.starts_with("--"))
                .cloned()
                .ok_or_else(|| format!("--{key} requires a value"))?
        };
        if options.insert(key.to_string(), value).is_some() {
            return Err(format!("duplicate --{key}"));
        }
        index += 1;
    }
    Ok(options)
}

fn reject_unknown(options: &BTreeMap<String, String>, allowed: &[&str]) -> Result<()> {
    for key in options.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unsupported option --{key}"));
        }
    }
    Ok(())
}

fn required_path(options: &BTreeMap<String, String>, key: &str) -> Result<PathBuf> {
    options
        .get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("--{key} is required"))
}

fn read_json(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))
}

fn write_json_new_or_replace(path: &Path, value: &Value) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(format!(
            "report directory does not exist: {}",
            parent.display()
        ));
    }
    let filename = path
        .file_name()
        .ok_or_else(|| "output has no filename".to_string())?;
    let staging = parent.join(format!(
        ".{}.{}.pending",
        filename.to_string_lossy(),
        std::process::id()
    ));
    let mut stream = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .map_err(|e| format!("create {}: {e}", staging.display()))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| format!("encode report: {e}"))?;
    stream
        .write_all(&bytes)
        .and_then(|()| stream.write_all(b"\n"))
        .and_then(|()| stream.sync_all())
        .map_err(|e| format!("write {}: {e}", staging.display()))?;
    drop(stream);
    fs::rename(&staging, path).map_err(|e| {
        format!(
            "replace {} from {}: {e}; staged report retained",
            path.display(),
            staging.display()
        )
    })
}

fn open_readonly(path: &Path) -> Result<Connection> {
    if !path.is_file() {
        return Err(format!("database is missing: {}", path.display()));
    }
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open database read-only {}: {e}", path.display()))?;
    connection
        .busy_timeout(Duration::from_secs(10))
        .map_err(|e| format!("configure read-only database: {e}"))?;
    Ok(connection)
}

fn check_integrity(connection: &Connection) -> Result<()> {
    let result: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("check database integrity: {e}"))?;
    if result != "ok" {
        return Err("database integrity check failed; row contents omitted".into());
    }
    Ok(())
}

fn backup_profile(profile: &Path, destination: &Path) -> Result<Value> {
    let profile = profile
        .canonicalize()
        .map_err(|e| format!("resolve profile {}: {e}", profile.display()))?;
    if !profile.is_dir() {
        return Err("profile path must be an existing directory".into());
    }
    let output_parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = output_parent
        .canonicalize()
        .map_err(|e| format!("resolve snapshot parent {}: {e}", output_parent.display()))?;
    let filename = destination
        .file_name()
        .ok_or_else(|| "snapshot destination must name a new directory".to_string())?;
    let destination = parent.join(filename);
    if destination.starts_with(&profile) {
        return Err("snapshot must be outside the live profile directory".into());
    }
    if destination.exists() {
        return Err("snapshot destination already exists; refusing to overwrite it".into());
    }
    let database = profile.join("herro.db");
    let settings = profile.join("settings.json");
    if !database.is_file() && !settings.is_file() {
        return Err("profile has neither herro.db nor settings.json; refusing a silent fresh-profile snapshot".into());
    }
    let source = if database.is_file() {
        let connection = open_readonly(&database)?;
        check_integrity(&connection)?;
        Some(connection)
    } else {
        None
    };
    let settings_bytes = if settings.is_file() {
        let bytes = fs::read(&settings).map_err(|e| format!("read settings snapshot: {e}"))?;
        let _: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("settings are invalid JSON: {e}"))?;
        Some(bytes)
    } else {
        None
    };
    fs::create_dir(&destination)
        .map_err(|e| format!("create snapshot {}: {e}", destination.display()))?;
    if let Some(source) = &source {
        let mut target = Connection::open(destination.join("herro.db"))
            .map_err(|e| format!("create snapshot database: {e}"))?;
        {
            let backup = Backup::new(source, &mut target)
                .map_err(|e| format!("start SQLite backup: {e}"))?;
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                match backup.step(100).map_err(|e| {
                    format!("complete SQLite backup: {e}; incomplete snapshot retained")
                })? {
                    StepResult::Done => break,
                    StepResult::More | StepResult::Busy | StepResult::Locked => {
                        if Instant::now() >= deadline {
                            return Err("SQLite snapshot exceeded its 60-second deadline; incomplete snapshot retained without completion manifest".into());
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => return Err(
                        "SQLite reported an unsupported backup state; incomplete snapshot retained"
                            .into(),
                    ),
                }
            }
        }
        check_integrity(&target)?;
    }
    if let Some(bytes) = &settings_bytes {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination.join("settings.json"))
            .map_err(|e| format!("create settings snapshot: {e}"))?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("write settings snapshot: {e}"))?;
        if fs::read(&settings).map_err(|e| format!("recheck source settings: {e}"))? != *bytes {
            return Err("settings changed during snapshot; incomplete snapshot retained without completion manifest".into());
        }
    }
    let tables = if source.is_some() {
        database_summary(&open_readonly(&destination.join("herro.db"))?)?
    } else {
        json!({})
    };
    let manifest = json!({"ok":true,"kind":"consistent-profile-snapshot","created_utc":utc_now(),"profile":profile,"snapshot":destination,"database_present":source.is_some(),"settings_present":settings_bytes.is_some(),"tables":tables,"contents_emitted":false,"restoration_performed":false});
    write_json_new_or_replace(&destination.join("snapshot.json"), &manifest)?;
    Ok(manifest)
}

#[derive(Debug, PartialEq, Eq)]
struct TableContents {
    columns: Vec<String>,
    rows: BTreeMap<Vec<u8>, usize>,
}

fn table_exists(connection: &Connection, table: &str) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(|e| format!("inspect table {table}: {e}"))
}

fn table_contents(connection: &Connection, table: &str) -> Result<Option<TableContents>> {
    if !TABLES.contains(&table) {
        return Err("unsupported table name".into());
    }
    if !table_exists(connection, table)? {
        return Ok(None);
    }
    let mut statement = connection
        .prepare(&format!("SELECT * FROM \"{table}\""))
        .map_err(|e| format!("prepare table {table}: {e}"))?;
    let columns = statement
        .column_names()
        .iter()
        .map(|s| s.to_string())
        .collect();
    let column_count = statement.column_count();
    let mut query = statement
        .query([])
        .map_err(|e| format!("read table {table}: {e}"))?;
    let mut rows = BTreeMap::new();
    while let Some(row) = query
        .next()
        .map_err(|e| format!("iterate table {table}: {e}"))?
    {
        let mut encoded = Vec::new();
        for index in 0..column_count {
            encode_sql_value(
                &mut encoded,
                row.get_ref(index)
                    .map_err(|e| format!("read {table} column {index}: {e}"))?,
            );
        }
        *rows.entry(encoded).or_insert(0) += 1;
    }
    Ok(Some(TableContents { columns, rows }))
}

fn encode_sql_value(output: &mut Vec<u8>, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => output.push(0),
        ValueRef::Integer(integer) => {
            output.push(1);
            output.extend_from_slice(&integer.to_le_bytes());
        }
        ValueRef::Real(real) => {
            output.push(2);
            output.extend_from_slice(&real.to_bits().to_le_bytes());
        }
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            output.push(if matches!(value, ValueRef::Text(_)) {
                3
            } else {
                4
            });
            output.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            output.extend_from_slice(bytes);
        }
    }
}

fn database_summary(connection: &Connection) -> Result<Value> {
    let mut tables = Map::new();
    for table in TABLES {
        let contents = table_contents(connection, table)?;
        tables.insert(table.into(), match contents {
            Some(contents) => json!({"present":true,"rows":contents.rows.values().sum::<usize>(),"columns":contents.columns}),
            None => json!({"present":false,"rows":0}),
        });
    }
    Ok(Value::Object(tables))
}

fn verify_profile(profile: &Path, baseline: &Path, allow_additions: bool) -> Result<Value> {
    if !profile.is_dir() || !baseline.is_dir() {
        return Err("profile and baseline must be existing directories".into());
    }
    let source_path = baseline.join("herro.db");
    let current_path = profile.join("herro.db");
    if source_path.is_file() != current_path.is_file() {
        return Err("database presence differs from baseline".into());
    }
    let mut tables = Map::new();
    let mut matches = true;
    if source_path.is_file() {
        let source = open_readonly(&source_path)?;
        let current = open_readonly(&current_path)?;
        check_integrity(&source)?;
        check_integrity(&current)?;
        source
            .execute_batch("BEGIN DEFERRED")
            .map_err(|e| format!("begin baseline read transaction: {e}"))?;
        current
            .execute_batch("BEGIN DEFERRED")
            .map_err(|e| format!("begin current read transaction: {e}"))?;
        for table in TABLES {
            let before = table_contents(&source, table)?;
            let after = table_contents(&current, table)?;
            let result = match (before, after) {
                (None, None) => {
                    json!({"matches":true,"baseline_rows":0,"current_rows":0,"present":false})
                }
                (Some(before), Some(after)) => {
                    let missing = before
                        .rows
                        .iter()
                        .map(|(row, n)| n.saturating_sub(*after.rows.get(row).unwrap_or(&0)))
                        .sum::<usize>();
                    let added = after
                        .rows
                        .iter()
                        .map(|(row, n)| n.saturating_sub(*before.rows.get(row).unwrap_or(&0)))
                        .sum::<usize>();
                    let columns_match = before.columns == after.columns;
                    let equal = columns_match && missing == 0 && (allow_additions || added == 0);
                    json!({"matches":equal,"columns_match":columns_match,"baseline_rows":before.rows.values().sum::<usize>(),"current_rows":after.rows.values().sum::<usize>(),"missing_or_changed_rows":missing,"additional_or_changed_rows":added})
                }
                (before, after) => {
                    json!({"matches":false,"baseline_present":before.is_some(),"current_present":after.is_some()})
                }
            };
            matches &= result["matches"] == true;
            tables.insert(table.to_string(), result);
        }
    }
    let old_settings = baseline.join("settings.json");
    let new_settings = profile.join("settings.json");
    let settings = match (old_settings.is_file(), new_settings.is_file()) {
        (false, false) => json!({"matches":true,"present":false}),
        (true, true) => {
            let old_bytes =
                fs::read(&old_settings).map_err(|e| format!("read baseline settings: {e}"))?;
            let new_bytes =
                fs::read(&new_settings).map_err(|e| format!("read current settings: {e}"))?;
            let old: Value = serde_json::from_slice(&old_bytes)
                .map_err(|e| format!("parse baseline settings: {e}"))?;
            let new: Value = serde_json::from_slice(&new_bytes)
                .map_err(|e| format!("parse current settings: {e}"))?;
            json!({"matches":old==new,"bytes_identical":old_bytes==new_bytes,"present":true})
        }
        (before, after) => {
            json!({"matches":false,"baseline_present":before,"current_present":after})
        }
    };
    matches &= settings["matches"] == true;
    Ok(
        json!({"ok":matches,"checked_utc":utc_now(),"profile":profile,"baseline":baseline,"comparison":if allow_additions {"all baseline rows retained; additional rows allowed"}else{"exact logical rows"},"tables":tables,"settings":settings,"contents_emitted":false,"profile_modified":false}),
    )
}

fn walk_files(directory: &Path, extension: &str, output: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    for entry in
        fs::read_dir(directory).map_err(|e| format!("list {}: {e}", directory.display()))?
    {
        let entry = entry.map_err(|e| format!("read directory entry: {e}"))?;
        let kind = entry
            .file_type()
            .map_err(|e| format!("inspect {}: {e}", entry.path().display()))?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk_files(&entry.path(), extension, output)?;
        } else if entry.path().extension().and_then(|e| e.to_str()) == Some(extension) {
            output.push(entry.path());
        }
    }
    Ok(())
}

fn normalized_relative(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while normalized.contains("//") {
        normalized = normalized.replace("//", "/");
    }
    normalized.trim_start_matches("./").to_string()
}

fn metric_file_paths(value: &Value) -> Vec<String> {
    let values: Vec<&Value> = value
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_else(|| vec![value]);
    values
        .into_iter()
        .filter_map(|v| v.as_str().or_else(|| v["path"].as_str()))
        .map(normalized_relative)
        .collect()
}

fn span_pair(value: &Value) -> Option<(u64, u64)> {
    if let Some(parts) = value.as_array() {
        return Some((parts.first()?.as_u64()?, parts.get(1)?.as_u64()?));
    }
    if let Some(text) = value.as_str() {
        let parts: Vec<_> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .collect();
        return Some((parts.first()?.parse().ok()?, parts.get(1)?.parse().ok()?));
    }
    let start = value
        .get("start")
        .or_else(|| value.get("start_line"))
        .or_else(|| value.get("line_start"))?
        .as_u64()?;
    let end = value
        .get("end")
        .or_else(|| value.get("end_line"))
        .or_else(|| value.get("line_end"))?
        .as_u64()?;
    Some((start, end))
}

fn collect_metric_spans(metric: &Value) -> Vec<Value> {
    if metric_file_paths(&metric["rust_files"]).is_empty()
        && metric_file_paths(&metric["production_rust_files"]).is_empty()
    {
        return Vec::new();
    }
    let mut claims = Vec::new();
    let whole_complete = metric["functional_port_complete"]
        .as_bool()
        .unwrap_or(false)
        || metric["status"]
            .as_str()
            .is_some_and(|status| status.to_ascii_lowercase().starts_with("implemented"));
    let mut add = |path: &str, span: &Value, allowed: bool| {
        let status = span["status"].as_str().unwrap_or("").to_ascii_lowercase();
        let adapter_only =
            status.contains("retained thin python") || status.contains("startup reference");
        if allowed
            && span["complete"] != false
            && !adapter_only
            && let Some((start, end)) = span_pair(span)
        {
            claims.push(json!({"path":normalized_relative(path),"start":start,"end":end}));
        }
    };
    let spans = &metric["original_line_spans"];
    if let Some(items) = spans.as_array() {
        for span in items {
            if let Some(path) = span["path"].as_str() {
                add(path, span, whole_complete || span["complete"] == true);
            }
        }
    } else if let Some(mapping) = spans.as_object() {
        if let Some(path) = spans["path"].as_str() {
            add(path, spans, whole_complete || spans["complete"] == true);
        } else {
            for (path, ranges) in mapping {
                let declared =
                    whole_complete || metric["functional_port_complete"].get(path).is_some();
                if let Some(ranges) = ranges.as_array() {
                    for span in ranges {
                        add(path, span, declared);
                    }
                }
            }
        }
    }
    if claims.is_empty() && spans.is_null() {
        let files: Vec<&Value> = metric["original_files"]
            .as_array()
            .map(|v| v.iter().collect())
            .unwrap_or_default();
        for file in files {
            let Some(path) = file.as_str().or_else(|| file["path"].as_str()) else {
                continue;
            };
            let allowed = whole_complete
                || file["functional_port_complete"] == true
                || file["fully_ported"] == true;
            if !allowed {
                continue;
            }
            if let Some(ranges) = file["original_line_spans"]
                .as_array()
                .or_else(|| file["line_spans"].as_array())
            {
                for span in ranges {
                    if let Some((start, end)) = span_pair(span) {
                        claims.push(
                            json!({"path":normalized_relative(path),"start":start,"end":end}),
                        );
                    }
                }
            } else if let Some((start, end)) = span_pair(file) {
                claims.push(json!({"path":normalized_relative(path),"start":start,"end":end}));
            } else if file.is_string() || file["fully_ported"] == true {
                claims.push(json!({"path":normalized_relative(path),"start":1,"whole_file":true}));
            }
        }
    }
    claims
}

fn line_stats(source: &str) -> Value {
    json!({"physical_lines":source.lines().count(),"nonblank_lines":source.lines().filter(|line|!line.trim().is_empty()).count(),"code_lines_excluding_comment_only":rust_code_lines(source)})
}

fn rust_source_stats(path: &str, source: &str) -> Value {
    let lines: Vec<_> = source.lines().collect();
    let dedicated = path.contains("/tests/");
    let support = path.ends_with("/build.rs")
        || path.ends_with("/bin/herro-migration.rs")
        || (path.contains("/bin/") && path.ends_with("-qualification.rs"));
    let test_start = if dedicated {
        0
    } else {
        lines
            .iter()
            .position(|line| line.trim() == "#[cfg(test)]")
            .unwrap_or(lines.len())
    };
    let production = lines[..test_start].join("\n");
    let tests = lines[test_start..].join("\n");
    let mut result = line_stats(source);
    result["path"] = json!(path);
    result["kind"] = json!(if dedicated {
        "test"
    } else if support {
        "support"
    } else {
        "application"
    });
    result["application_production_physical_lines"] = json!(if !support && !dedicated {
        test_start
    } else {
        0
    });
    result["application_production_code_lines"] = json!(if !support && !dedicated {
        rust_code_lines(&production)
    } else {
        0
    });
    result["support_production_physical_lines"] = json!(if support { test_start } else { 0 });
    result["support_production_code_lines"] = json!(if support {
        rust_code_lines(&production)
    } else {
        0
    });
    result["test_physical_lines"] = json!(lines.len() - test_start);
    result["test_code_lines"] = json!(rust_code_lines(&tests));
    result["inline_test_split"] = json!(if dedicated {
        "dedicated test file"
    } else {
        "trailing #[cfg(test)] module; source layout audited at report implementation"
    });
    result
}

fn interval_union_seconds(intervals: &mut [(u64, u64)]) -> u64 {
    intervals.sort_unstable();
    let mut sum = 0;
    let mut active: Option<(u64, u64)> = None;
    for &(start, end) in intervals.iter() {
        if let Some((a, b)) = active {
            if start <= b {
                active = Some((a, b.max(end)));
            } else {
                sum += b - a;
                active = Some((start, end));
            }
        } else {
            active = Some((start, end));
        }
    }
    sum + active.map_or(0, |(a, b)| b - a)
}

fn timed_interval(value: &Value) -> Option<(u64, u64)> {
    let start = parse_utc_seconds(value["started_utc"].as_str()?)?;
    let end = parse_utc_seconds(value["finished_utc"].as_str()?)?;
    (end >= start).then_some((start, end))
}

fn assignment_intervals(record: &Value) -> Vec<(u64, u64)> {
    let metric = record.get("raw_metrics").unwrap_or(record);
    for key in ["task_intervals", "runs"] {
        let intervals: Vec<_> = metric[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(timed_interval)
            .collect();
        if !intervals.is_empty() {
            return intervals;
        }
    }
    timed_interval(metric).into_iter().collect()
}

fn safe_project_path(project: &Path, relative: &str) -> Option<PathBuf> {
    let relative = PathBuf::from(normalized_relative(relative));
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        None
    } else {
        Some(project.join(relative))
    }
}

fn rewrite_report(project: &Path, evidence: &Path) -> Result<Value> {
    let config_path = evidence.join("metrics-config.json");
    let config = if config_path.is_file() {
        read_json(&config_path)?
    } else {
        json!({})
    };
    let baseline_value = read_json(&evidence.join("source-baseline.json"))?;
    let baseline = baseline_value
        .as_array()
        .ok_or_else(|| "source baseline must be an array".to_string())?;
    let baseline_map: BTreeMap<_, _> = baseline
        .iter()
        .filter_map(|record| Some((normalized_relative(record["path"].as_str()?), record)))
        .collect();
    let mut rust_paths = Vec::new();
    walk_files(&project.join("crates"), "rs", &mut rust_paths)?;
    rust_paths.sort();
    let mut rust_sources = Vec::new();
    for path in rust_paths {
        let source = fs::read_to_string(&path)
            .map_err(|e| format!("read Rust source {}: {e}", path.display()))?;
        rust_sources.push(rust_source_stats(
            &path
                .strip_prefix(project)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/"),
            &source,
        ));
    }
    let mut metric_paths = Vec::new();
    walk_files(&evidence.join("agents"), "json", &mut metric_paths)?;
    metric_paths.sort();
    let mut agent_reports = Vec::new();
    let mut migrated: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut unknown_metrics = Vec::new();
    let mut excluded_non_agent_json = Vec::new();
    for metric_path in metric_paths {
        let metric = read_json(&metric_path)?;
        let Some(agent) = metric["agent"].as_str().filter(|s| !s.is_empty()) else {
            excluded_non_agent_json.push(metric_path);
            continue;
        };
        if metric["started_utc"]
            .as_str()
            .and_then(parse_utc_seconds)
            .is_none()
            || metric["finished_utc"]
                .as_str()
                .and_then(parse_utc_seconds)
                .is_none()
        {
            excluded_non_agent_json.push(metric_path);
            continue;
        }
        let alias = agent.trim_start_matches("/root/");
        let agent = config["agent_aliases"]
            .get(agent)
            .or_else(|| config["agent_aliases"].get(alias))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if agent == "/root" || agent.starts_with("/root/") {
                    agent.to_string()
                } else {
                    format!("/root/{agent}")
                }
            });
        let mut agent_spans = Vec::new();
        for span in collect_metric_spans(&metric) {
            let path = span["path"].as_str().unwrap_or("");
            let Some(base) = baseline_map.get(path) else {
                unknown_metrics.push(json!({"agent":agent,"unknown_source":path}));
                continue;
            };
            let line_count = base["physical_lines"].as_u64().unwrap_or(0);
            let start = span["start"].as_u64().unwrap_or(1);
            let end = if span["whole_file"] == true {
                line_count
            } else {
                span["end"].as_u64().unwrap_or(0)
            };
            if start == 0 || start > end || end > line_count {
                unknown_metrics
                    .push(json!({"agent":agent,"invalid_span":span,"baseline_lines":line_count}));
                continue;
            }
            migrated
                .entry(path.to_string())
                .or_default()
                .extend(start as usize..=end as usize);
            agent_spans
                .push(json!({"path":path,"start":start,"end":end,"physical_lines":end-start+1}));
        }
        let start = metric["started_utc"].as_str().and_then(parse_utc_seconds);
        let finish = metric["finished_utc"].as_str().and_then(parse_utc_seconds);
        let provided_elapsed = metric["elapsed_seconds"].as_f64();
        let valid_elapsed =
            provided_elapsed.filter(|elapsed| elapsed.is_finite() && *elapsed >= 0.0);
        let elapsed = valid_elapsed.or_else(|| Some((finish?.checked_sub(start?)?) as f64));
        agent_reports.push(json!({"agent":agent,"metrics_file":metric_path,"started_utc":metric["started_utc"],"finished_utc":metric["finished_utc"],"elapsed_seconds":elapsed,"elapsed_input_invalid":provided_elapsed.is_some() && valid_elapsed.is_none(),"elapsed_source":if valid_elapsed.is_some(){"provided valid elapsed"}else{"UTC timestamp difference"},"functional_port_complete":metric["functional_port_complete"],"counted_source_spans":agent_spans,"reported_rust_files":metric["rust_files"],"reported_checks":metric["tests"],"limitations":metric["limitations"],"raw_metrics":metric}));
    }
    let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for report in &agent_reports {
        groups
            .entry(report["agent"].as_str().unwrap_or("").to_string())
            .or_default()
            .push(report);
    }
    let mut agent_summaries = Vec::new();
    for (agent, records) in groups {
        let mut intervals: Vec<_> = records
            .iter()
            .flat_map(|record| assignment_intervals(record))
            .filter(|(a, b)| b >= a)
            .collect();
        let active_seconds = interval_union_seconds(&mut intervals);
        agent_summaries.push(json!({"agent":agent,"reported_intervals":records.len(),"active_interval_union_seconds":active_seconds,"sum_reported_elapsed_seconds_before_overlap_deduplication":records.iter().filter_map(|v|v["elapsed_seconds"].as_f64()).sum::<f64>(),"metrics_files":records.iter().map(|v|v["metrics_file"].clone()).collect::<Vec<_>>(),"time_definition":"Union of observed UTC assignment intervals; nested runs override outer timing only when they have their own valid start/finish timestamps. Overlapping progress/final receipts count once; fractional durations remain in the originals."}));
    }
    let mut data_paths = Vec::new();
    for extension in ["tsv", "json", "manifest"] {
        walk_files(&project.join("crates"), extension, &mut data_paths)?;
    }
    data_paths.sort();
    let data_files:Vec<_>=data_paths.into_iter().map(|path|{
        let relative=path.strip_prefix(project).unwrap_or(&path).to_string_lossy().replace('\\',"/");
        let text=fs::read_to_string(&path).unwrap_or_default();
        json!({"path":relative,"kind":if relative.ends_with(".manifest"){"application_manifest"}else if relative.contains("/tests/"){"test_fixture_data"}else{"runtime_mapping_data"},"physical_lines":text.lines().count(),"bytes":text.len(),"counted_as_rust_code":false})
    }).collect();
    let mut migrated_sources = Vec::new();
    for (path, lines) in &migrated {
        let base = baseline_map[path];
        let existing = safe_project_path(project, path).is_some_and(|path| path.is_file());
        migrated_sources.push(json!({"path":path,"ported_physical_lines":lines.len(),"baseline_physical_lines":base["physical_lines"],"whole_original_file_covered":lines.len() as u64==base["physical_lines"].as_u64().unwrap_or(0),"legacy_original_retained":existing}));
    }
    let start = read_json(&evidence.join("started.json")).ok();
    let started = start.as_ref().and_then(|v| v["started_utc"].as_str());
    let elapsed = started
        .and_then(parse_utc_seconds)
        .and_then(|start| now_seconds().checked_sub(start));
    let total = |key: &str| {
        rust_sources
            .iter()
            .map(|row| row[key].as_u64().unwrap_or(0))
            .sum::<u64>()
    };
    Ok(
        json!({"generated_utc":utc_now(),"rewrite_started_utc":started,"wall_elapsed_seconds_at_report":elapsed,"project":project,"evidence":evidence,
            "definitions":{
                "ported_files":"Distinct baseline source paths claimed complete by a reporting agent or explicitly complete source spans. This is not deletion of retained Python rollback sources.",
                "ported_lines":"Deduplicated original physical lines covered by complete port spans. Overlapping parent/subagent spans count once. This reports agent-declared functional coverage, not independent live qualification.",
                "rust_lines":"Current crates/**/*.rs line counts; inline tests and generated-in-source strings included. Code lines exclude blanks and comment-only lines using a lexical scanner.",
                "agent_time":"Observed start-to-finish wall time per reporting agent, including waits. Per-agent UTC interval unions deduplicate progress/final receipts; parallel agents still overlap and must not be summed as rewrite wall time. Test-result JSON without an agent and timed interval is excluded.",
                "rust_categories":"Application production, Rust tests, support production and non-Rust mapping/fixture data are separate. Inline test modules are trailing #[cfg(test)] blocks in the audited source layout; comments/blanks are excluded from code-line totals."
            },
            "totals":{"rust_source_files":rust_sources.len(),"rust_physical_lines_including_tests":total("physical_lines"),"rust_nonblank_lines_including_tests":total("nonblank_lines"),"rust_code_lines_excluding_comment_only_including_tests":total("code_lines_excluding_comment_only"),"application_rust_production_physical_lines":total("application_production_physical_lines"),"application_rust_production_code_lines":total("application_production_code_lines"),"support_rust_production_physical_lines":total("support_production_physical_lines"),"support_rust_production_code_lines":total("support_production_code_lines"),"rust_test_physical_lines":total("test_physical_lines"),"rust_test_code_lines":total("test_code_lines"),"non_rust_data_files":data_files.len(),"baseline_files_with_completed_port_spans":migrated.len(),"whole_baseline_files_covered":migrated_sources.iter().filter(|v|v["whole_original_file_covered"]==true).count(),"partial_baseline_files_covered":migrated_sources.iter().filter(|v|v["whole_original_file_covered"]==false).count(),"deduplicated_original_physical_lines_ported":migrated.values().map(BTreeSet::len).sum::<usize>(),"agent_interval_receipts":agent_reports.len(),"unique_agents":agent_summaries.len(),"sum_reported_agent_elapsed_seconds_overlapping":agent_reports.iter().filter_map(|v|v["elapsed_seconds"].as_f64()).sum::<f64>(),"retained_python_baseline_files_deleted":baseline_map.keys().filter(|path|(path.ends_with(".py")||path.ends_with(".pyw"))&&!safe_project_path(project,path).is_some_and(|p|p.is_file())).count()},
            "rust_sources":rust_sources,"non_rust_data_files":data_files,"migrated_original_sources":migrated_sources,"agents":agent_reports,"agent_summaries":agent_summaries,"agent_identity_ledger":config,"excluded_non_agent_json":excluded_non_agent_json,"unrecognized_metric_sources":unknown_metrics,"qualification":"Metrics do not assert launcher activation, live Windows parity or completed migration. Consult the release qualification receipt."
        }),
    )
}

/// Count physical lines with a Rust token/string, excluding comment-only lines.
/// Raw/normal string data is code; nested block comments are recognized.
fn rust_code_lines(source: &str) -> usize {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut block_depth = 0_usize;
    let mut string = false;
    let mut escaped = false;
    let mut raw_hashes: Option<usize> = None;
    let mut code = false;
    let mut count = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            count += usize::from(code);
            code = string || raw_hashes.is_some();
            index += 1;
            continue;
        }
        if let Some(hashes) = raw_hashes {
            code = true;
            if byte == b'"'
                && bytes
                    .get(index + 1..index + 1 + hashes)
                    .is_some_and(|v| v.iter().all(|b| *b == b'#'))
            {
                index += hashes + 1;
                raw_hashes = None;
            } else {
                index += 1;
            }
            continue;
        }
        if string {
            code = true;
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string = false;
            }
            index += 1;
            continue;
        }
        if block_depth > 0 {
            if bytes.get(index..index + 2) == Some(b"/*") {
                block_depth += 1;
                index += 2;
            } else if bytes.get(index..index + 2) == Some(b"*/") {
                block_depth -= 1;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if bytes.get(index..index + 2) == Some(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes.get(index..index + 2) == Some(b"/*") {
            block_depth = 1;
            index += 2;
            continue;
        }
        if byte == b'r' {
            let mut quote = index + 1;
            while bytes.get(quote) == Some(&b'#') {
                quote += 1;
            }
            if bytes.get(quote) == Some(&b'"') {
                code = true;
                raw_hashes = Some(quote - index - 1);
                index = quote + 1;
                continue;
            }
        }
        if byte == b'"' {
            code = true;
            string = true;
            index += 1;
            continue;
        }
        // Character literals may contain quote/slash delimiters; lifetimes may not.
        if byte == b'\'' {
            let mut end = index + 1;
            let mut character_escape = false;
            while end < bytes.len() && bytes[end] != b'\n' && end - index < 14 {
                if !character_escape && bytes[end] == b'\'' {
                    code = true;
                    index = end + 1;
                    break;
                }
                character_escape = !character_escape && bytes[end] == b'\\';
                end += 1;
            }
            if index == end + 1 {
                continue;
            }
        }
        if !byte.is_ascii_whitespace() {
            code = true;
        }
        index += 1;
    }
    if !source.ends_with('\n') {
        count += usize::from(code);
    }
    count
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn utc_now() -> String {
    let seconds = now_seconds();
    let days = (seconds / 86400) as i64;
    let (year, month, day) = civil_from_days(days);
    let time = seconds % 86400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        (time / 60) % 60,
        time % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}

fn parse_utc_seconds(value: &str) -> Option<u64> {
    let normalized = value
        .trim()
        .replace('T', " ")
        .replace('Z', "")
        .replace(" UTC", "");
    let (normalized, offset) = if normalized.len() >= 6 {
        let split = normalized.len() - 6;
        let zone = &normalized[split..];
        if (zone.starts_with('+') || zone.starts_with('-')) && zone.as_bytes().get(3) == Some(&b':')
        {
            let hours = zone[1..3].parse::<i64>().ok()?;
            let minutes = zone[4..6].parse::<i64>().ok()?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            (
                &normalized[..split],
                (hours * 3600 + minutes * 60) * if zone.starts_with('-') { -1 } else { 1 },
            )
        } else {
            (normalized.as_str(), 0)
        }
    } else {
        (normalized.as_str(), 0)
    };
    let mut parts = normalized.split_whitespace();
    let date: Vec<_> = parts
        .next()?
        .split('-')
        .map(str::parse::<i64>)
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    let time: Vec<_> = parts
        .next()?
        .split(':')
        .map(|s| s.split('.').next()?.parse::<i64>().ok())
        .collect::<Option<_>>()?;
    if date.len() != 3
        || time.len() != 3
        || !(1..=12).contains(&date[1])
        || !(1..=31).contains(&date[2])
        || !(0..24).contains(&time[0])
        || !(0..60).contains(&time[1])
        || !(0..60).contains(&time[2])
    {
        return None;
    }
    let year = date[0] - i64::from(date[1] <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = date[1] + if date[1] > 2 { -3 } else { 9 };
    let doy = (153 * month + 2) / 5 + date[2] - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    u64::try_from(days * 86400 + time[0] * 3600 + time[1] * 60 + time[2] - offset).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "herro-migration-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).expect("test temp directory");
        root
    }
    fn fixture(root: &Path) {
        fs::create_dir(root).expect("fixture profile");
        let db = Connection::open(root.join("herro.db")).expect("fixture database");
        for table in TABLES {
            db.execute_batch(&format!("CREATE TABLE {table}(id INTEGER, value TEXT, optional REAL); INSERT INTO {table} VALUES(1,'私密 test',NULL);")).expect("fixture rows");
        }
        fs::write(
            root.join("settings.json"),
            b"{\"hotkey\":\"6\",\"unknown\":{\"preserve\":true}}\n",
        )
        .expect("fixture settings");
    }
    #[test]
    fn backup_and_verify_preserve_rows_settings_and_reject_overwrite() {
        let root = temp_root("snapshot");
        let profile = root.join("profile");
        let snapshot = root.join("snapshot");
        fixture(&profile);
        assert_eq!(backup_profile(&profile, &snapshot).unwrap()["ok"], true);
        assert_eq!(
            verify_profile(&profile, &snapshot, false).unwrap()["ok"],
            true
        );
        assert!(backup_profile(&profile, &snapshot).is_err());
        assert!(backup_profile(&profile, &profile.join("nested")).is_err());
        let current = Connection::open(profile.join("herro.db")).unwrap();
        current
            .execute("INSERT INTO history VALUES(2,'new private text',1.0)", [])
            .unwrap();
        assert_eq!(
            verify_profile(&profile, &snapshot, false).unwrap()["ok"],
            false
        );
        assert_eq!(
            verify_profile(&profile, &snapshot, true).unwrap()["ok"],
            true
        );
        current
            .execute(
                "UPDATE dictionary SET value='changed private text' WHERE id=1",
                [],
            )
            .unwrap();
        let result = verify_profile(&profile, &snapshot, true).unwrap();
        assert_eq!(result["ok"], false);
        assert!(!result.to_string().contains("private text"));
        assert!(!result.to_string().contains("私密"));
    }
    #[test]
    fn settings_values_compare_without_reformatting_and_detect_changed_values() {
        let root = temp_root("settings");
        let profile = root.join("profile");
        let snapshot = root.join("snapshot");
        fixture(&profile);
        backup_profile(&profile, &snapshot).unwrap();
        fs::write(
            profile.join("settings.json"),
            b"{\"unknown\": {\"preserve\": true}, \"hotkey\": \"6\"}",
        )
        .unwrap();
        let result = verify_profile(&profile, &snapshot, false).unwrap();
        assert_eq!(result["ok"], true);
        assert_eq!(result["settings"]["bytes_identical"], false);
        fs::write(profile.join("settings.json"), b"{\"hotkey\":\"163\"}").unwrap();
        assert_eq!(
            verify_profile(&profile, &snapshot, false).unwrap()["ok"],
            false
        );
    }
    #[test]
    fn sqlite_types_and_column_boundaries_cannot_collide() {
        let mut left = Vec::new();
        let mut right = Vec::new();
        encode_sql_value(&mut left, ValueRef::Text(b"ab"));
        encode_sql_value(&mut left, ValueRef::Text(b"c"));
        encode_sql_value(&mut right, ValueRef::Text(b"a"));
        encode_sql_value(&mut right, ValueRef::Text(b"bc"));
        assert_ne!(left, right);
        left.clear();
        right.clear();
        encode_sql_value(&mut left, ValueRef::Text(b"x"));
        encode_sql_value(&mut right, ValueRef::Blob(b"x"));
        assert_ne!(left, right);
    }
    #[test]
    fn line_counter_handles_strings_raw_strings_and_nested_comments() {
        assert_eq!(
            rust_code_lines(
                "// comment\nfn main() { // code\n /* nested /* c */ c */\n let s = r#\"// not a comment\"#;\n let c = '/';\n}\n"
            ),
            4
        );
        assert_eq!(rust_code_lines("/* comment */\n\n"), 0);
        assert_eq!(rust_code_lines("fn a() {}"), 1);
        assert_eq!(rust_code_lines("let s = \"/* not comment */\";\n"), 1);
    }
    #[test]
    fn utc_formats_and_parses_agent_formats() {
        assert_eq!(parse_utc_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_utc_seconds("2026-11-02 19:58:26 UTC"),
            parse_utc_seconds("2026-11-02T19:58:26Z")
        );
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(
            parse_utc_seconds("2026-11-02T14:58:26.4433965-05:00"),
            parse_utc_seconds("2026-11-02T19:58:26Z")
        );
        assert!(parse_utc_seconds("invalid").is_none());
    }
    #[test]
    fn option_parser_rejects_duplicates_unknown_and_missing_values() {
        assert!(parse_options(&["--profile".into()]).is_err());
        assert!(
            parse_options(&[
                "--profile".into(),
                "x".into(),
                "--profile".into(),
                "y".into()
            ])
            .is_err()
        );
        assert!(run(vec!["backup".into(), "--unsupported".into(), "x".into()]).is_err());
    }
    #[test]
    fn metrics_deduplicate_completed_spans_without_counting_incomplete_claims() {
        let root = temp_root("metrics");
        let project = root.join("project");
        let evidence = root.join("evidence");
        fs::create_dir_all(project.join("crates/example/src")).unwrap();
        fs::create_dir_all(project.join("herro")).unwrap();
        fs::create_dir_all(evidence.join("agents")).unwrap();
        fs::write(
            project.join("crates/example/src/lib.rs"),
            "// comment\npub fn port() {}\n",
        )
        .unwrap();
        fs::write(project.join("herro/example.py"), "one\ntwo\nthree\nfour\n").unwrap();
        write_json_new_or_replace(
            &evidence.join("source-baseline.json"),
            &json!([
                {"path":"herro\\example.py","physical_lines":4},
                {"path":"herro/incomplete.py","physical_lines":20}
            ]),
        )
        .unwrap();
        write_json_new_or_replace(
            &evidence.join("started.json"),
            &json!({"started_utc":"2026-11-02T19:50:38Z"}),
        )
        .unwrap();
        write_json_new_or_replace(&evidence.join("agents/parent.json"), &json!({"agent":"parent","started_utc":"2026-11-02T20:00:00Z","finished_utc":"2026-11-02T20:00:20Z","rust_files":["crates/example/src/lib.rs"],"functional_port_complete":true,"original_line_spans":[{"path":"herro/example.py","start":1,"end":3}],"elapsed_seconds":20})).unwrap();
        write_json_new_or_replace(&evidence.join("agents/child.json"), &json!({"agent":"child","started_utc":"2026-11-02T20:00:00Z","finished_utc":"2026-11-02T20:00:10Z","rust_files":["crates/example/src/lib.rs"],"functional_port_complete":true,"original_line_spans":[{"path":"herro/example.py","start":2,"end":4}],"elapsed_seconds":10})).unwrap();
        write_json_new_or_replace(
            &evidence.join("agents/pending.json"),
            &json!({"agent":"pending","started_utc":"2026-11-02T20:00:00Z","finished_utc":"2026-11-02T20:00:00Z","functional_port_complete":false,"original_files":["herro/incomplete.py"]}),
        )
        .unwrap();
        let mut invalid_elapsed = read_json(&evidence.join("agents/parent.json")).unwrap();
        invalid_elapsed["elapsed_seconds"] = json!(-100);
        write_json_new_or_replace(&evidence.join("agents/parent.json"), &invalid_elapsed).unwrap();
        let report = rewrite_report(&project, &evidence).unwrap();
        assert_eq!(
            report["totals"]["deduplicated_original_physical_lines_ported"],
            4
        );
        assert_eq!(
            report["totals"]["baseline_files_with_completed_port_spans"],
            1
        );
        assert_eq!(report["totals"]["rust_source_files"], 1);
        assert_eq!(
            report["totals"]["rust_code_lines_excluding_comment_only_including_tests"],
            1
        );
        assert_eq!(
            report["totals"]["sum_reported_agent_elapsed_seconds_overlapping"],
            30.0
        );
        let corrected = report["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["agent"] == "/root/parent")
            .unwrap();
        assert_eq!(corrected["elapsed_input_invalid"], true);
        assert_eq!(corrected["elapsed_seconds"], 20.0);
        assert_eq!(
            report["migrated_original_sources"][0]["legacy_original_retained"],
            true
        );
    }
    #[test]
    fn varied_agent_schemas_preserve_partial_ranges_and_skip_adapters() {
        let nested = json!({"functional_port_complete":true,"rust_files":[{"path":"crates\\\\example.rs"}],"original_files":[{"path":"herro/audio.py","original_line_spans":[[1,55],[87,266]]}]});
        assert_eq!(collect_metric_spans(&nested).len(), 2);
        let mapped = json!({"functional_port_complete":{"herro/context.py":true,"herro/learning_ui.py":false},"rust_files":["context.rs"],"original_line_spans":{"herro/context.py":[[1,124]],"herro/learning_ui.py":[[16,19],[52,60]]}});
        assert_eq!(collect_metric_spans(&mapped).len(), 3);
        let named = json!({"functional_port_complete":true,"rust_files":["store.rs"],"original_files":[{"path":"herro/store.py","line_start":1,"line_end":237},{"path":"herro/config.py","line_start":25,"line_end":130,"fully_ported":false}]});
        assert_eq!(collect_metric_spans(&named).len(), 2);
        let adapter = json!({"functional_port_complete":true,"rust_files":[],"original_files":["herro/ui.py"]});
        assert!(collect_metric_spans(&adapter).is_empty());
        let source = json!({"functional_port_complete":true,"rust_files":["supervisor.rs"],"original_line_spans":[{"path":"Herro.pyw","start":1,"end":10,"status":"Retained thin Python launcher adapter"}]});
        assert!(collect_metric_spans(&source).is_empty());
        assert_eq!(
            normalized_relative("crates\\\\example\\\\lib.rs"),
            "crates/example/lib.rs"
        );
    }
    #[test]
    fn reported_intervals_and_source_categories_are_separate() {
        assert_eq!(
            interval_union_seconds(&mut [(100, 120), (100, 130), (150, 160)]),
            40
        );
        let qa = json!({"started_utc":"2026-11-02T20:14:38Z","finished_utc":"2026-11-02T21:33:46.865+00:00","runs":[{"receipt":"native.json","elapsed_seconds":34.6}]});
        let mut qa_intervals = assignment_intervals(&qa);
        assert_eq!(interval_union_seconds(&mut qa_intervals), 4748);
        let worker = json!({"started_utc":"2026-11-02T20:00:00Z","finished_utc":"2026-11-02T21:00:00Z","runs":[{"started_utc":"2026-11-02T20:00:00Z","finished_utc":"2026-11-02T20:01:00Z"},{"started_utc":"2026-11-02T20:50:00Z","finished_utc":"2026-11-02T20:51:00Z"}]});
        let mut worker_intervals = assignment_intervals(&worker);
        assert_eq!(interval_union_seconds(&mut worker_intervals), 120);
        let stats = rust_source_stats(
            "crates/example/src/lib.rs",
            "// application\npub fn f() {}\n\n#[cfg(test)]\nmod tests {}\n",
        );
        assert_eq!(stats["application_production_physical_lines"], 3);
        assert_eq!(stats["application_production_code_lines"], 1);
        assert_eq!(stats["test_physical_lines"], 2);
        let support = rust_source_stats(
            "crates/herro-desktop/src/bin/herro-migration.rs",
            "fn main() {}\n",
        );
        assert_eq!(support["application_production_physical_lines"], 0);
        assert_eq!(support["support_production_physical_lines"], 1);
        let build = rust_source_stats("crates/herro-desktop/build.rs", "fn main() {}\n");
        assert_eq!(build["support_production_physical_lines"], 1);
        assert_eq!(build["application_production_physical_lines"], 0);
        let probe = rust_source_stats(
            "crates/herro-desktop/src/bin/herro-mute-qualification.rs",
            "fn main() {}\n",
        );
        assert_eq!(probe["support_production_physical_lines"], 1);
    }
}
