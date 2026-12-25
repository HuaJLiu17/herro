//! Bounded local diagnostics. Transcripts, nearby text and clipboard are omitted.
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
const MAX_LOG_BYTES: u64 = 1_000_000;

pub fn record(profile: &Path, event: &str, metadata: Value) -> Result<(), String> {
    append(profile,"herro-rust.log",&json!({"unix_seconds":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64(),"event":event,"metadata":metadata}).to_string())
}
fn append(profile: &Path, name: &str, text: &str) -> Result<(), String> {
    let path = profile.join(name);
    if fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
        let first = profile.join(format!("{name}.1"));
        let second = profile.join(format!("{name}.2"));
        if second.exists() {
            fs::remove_file(&second).map_err(|e| format!("rotate {}: {e}", second.display()))?;
        }
        if first.exists() {
            fs::rename(&first, &second).map_err(|e| format!("rotate {}: {e}", first.display()))?;
        }
        fs::rename(&path, &first).map_err(|e| format!("rotate {}: {e}", path.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.flush())
        .map_err(|e| format!("write {}: {e}", path.display()))
}
/// Install only in the application entry point, never in an imported library.
/// The panic payload is omitted because it may contain caller-provided text.
pub fn install(profile: &Path) {
    let profile = profile.to_owned();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let bounded: String = backtrace.chars().take(65_536).collect();
        let location = info
            .location()
            .map(|p| format!("{}:{}:{}", p.file(), p.line(), p.column()));
        let entry = json!({"event":"rust_panic","pid":std::process::id(),"thread":thread.name().unwrap_or("unnamed"),"location":location,"backtrace":bounded});
        let _ = append(&profile, "crash.log", &entry.to_string());
        eprintln!(
            "Herro encountered a Rust panic; diagnostic saved to {}",
            profile.join("crash.log").display()
        );
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_logging_rotates_without_profile_data() {
        let folder = std::env::temp_dir().join(format!(
            "herro-diagnostics-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&folder).unwrap();
        record(&folder, "runtime_started", json!({"pid":42})).unwrap();
        let text = fs::read_to_string(folder.join("herro-rust.log")).unwrap();
        let row: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(row["metadata"]["pid"], 42);
        assert!(row.get("transcript").is_none());
        fs::write(
            folder.join("herro-rust.log"),
            vec![b'x'; MAX_LOG_BYTES as usize],
        )
        .unwrap();
        record(&folder, "runtime_stopped", json!({})).unwrap();
        assert_eq!(
            fs::metadata(folder.join("herro-rust.log.1")).unwrap().len(),
            MAX_LOG_BYTES
        );
        assert!(fs::metadata(folder.join("herro-rust.log")).unwrap().len() < 1024);
        for name in ["herro-rust.log", "herro-rust.log.1"] {
            fs::remove_file(folder.join(name)).unwrap();
        }
        fs::remove_dir(folder).unwrap();
    }
}
