//! Profile-compatible settings with durable replacement and recoverable backup.
use herro_core::context::casefold;
use serde_json::{Map, Value, json};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(not(target_os = "macos"))]
pub const SPEECH_MODELS: &[&str] = &["bark_pro", "bark_pro_int8", "whisper_turbo"];
#[cfg(target_os = "macos")]
pub const SPEECH_MODELS: &[&str] = &["apple_speech", "apple_dictation"];
/// Right Ctrl, or Right Option on a Mac, where many keyboards lack Right Ctrl.
const DEFAULT_HOTKEY: &str = if cfg!(target_os = "macos") {
    "165"
} else {
    "163"
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub fn defaults() -> Value {
    json!({
        "hotkey":DEFAULT_HOTKEY, "device":"gpu", "speech_model":SPEECH_MODELS[0], "speech_language":"auto",
        "ai_editing":false, "ai_context":true, "writing_style":"natural", "writing_instructions":"",
        "writing_sample":"", "app_styles":{}, "custom_transforms":{}, "command_hotkey":"",
        "ai_timeout":18, "auto_paste":true, "learn_corrections":true, "learning_countdown":10,
        "richer_context":true, "preload_rewriter":false, "writer_idle_minutes":10, "writer_gpu_gb":10,
        "quick_shortcuts":{"restore":"17+18+8"}, "microphone":"", "remove_fillers":true,
        "trailing_space":true, "sounds":true, "restore_clipboard":true, "keep_mic_warm":true,
        "mute_audio":true, "match_context":true, "smart_target":true, "launch_at_login":false
    })
}

/// Python's stored VK-code grammar, including its legacy names and side-specific keys.
fn hotkey(spec: &str) -> Option<(String, Vec<u16>)> {
    let spec = match spec {
        "right_ctrl" => "163",
        "right_alt" => "165",
        "f9" => "120",
        "scroll_lock" => "145",
        "pause" => "19",
        other => other,
    };
    let keys: Vec<u16> = spec
        .split('+')
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.trim().parse::<u16>())
        .collect::<Result<_, _>>()
        .ok()?;
    if keys.is_empty() || keys.iter().any(|k| *k == 0 || *k >= 255) {
        return None;
    }
    Some((
        keys.iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join("+"),
        keys,
    ))
}

fn clamp_number(
    object: &mut Map<String, Value>,
    baseline: &Value,
    name: &str,
    low: f64,
    high: f64,
) {
    let input = object.get(name).unwrap_or(&Value::Null);
    let output = match input.as_f64().filter(|v| v.is_finite()) {
        Some(value) if input.is_i64() || input.is_u64() => json!(value.clamp(low, high) as i64),
        Some(value) => json!(value.clamp(low, high)),
        None => baseline[name].clone(),
    };
    object.insert(name.into(), output);
}

/// Load-compatible normalization; opaque legacy keys are retained unchanged.
/// A malformed document is an error, while recognized legacy choices normalize
/// using the existing Python loader's migration rules.
pub fn validate(value: Value) -> Result<Value, String> {
    let supplied = value
        .as_object()
        .ok_or("Settings document must be a JSON object")?;
    let baseline = defaults();
    let mut object = baseline
        .as_object()
        .expect("literal settings object")
        .clone();
    object.extend(supplied.clone());

    let normalized_hotkey = object
        .get("hotkey")
        .and_then(Value::as_str)
        .and_then(hotkey)
        .or_else(|| hotkey(DEFAULT_HOTKEY))
        .expect("the default shortcut is valid");
    object.insert("hotkey".into(), json!(normalized_hotkey.0));
    for (key, choices) in [
        ("device", &["gpu", "cpu"][..]),
        ("speech_model", SPEECH_MODELS),
        ("writing_style", &["natural", "verbatim"][..]),
    ] {
        if !object
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|v| choices.contains(&v))
        {
            object.insert(key.into(), baseline[key].clone());
        }
    }
    let language = object
        .get("speech_language")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.chars().count() <= 4 && s.chars().all(char::is_alphabetic))
        .map(str::to_lowercase)
        .unwrap_or_else(|| "auto".into());
    object.insert("speech_language".into(), json!(language));
    for key in ["writing_instructions", "writing_sample", "microphone"] {
        if !object.get(key).is_some_and(Value::is_string) {
            object.insert(key.into(), baseline[key].clone());
        }
    }
    let styles: Map<String, Value> = object
        .get("app_styles")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.iter())
        .filter_map(|(key, value)| {
            value
                .as_str()
                .filter(|s| matches!(*s, "natural" | "verbatim"))
                .map(|_| (casefold(key), value.clone()))
        })
        .collect();
    object.insert("app_styles".into(), Value::Object(styles));
    let transforms: Map<String, Value> = object
        .get("custom_transforms")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.iter())
        .filter_map(|(key, value)| {
            value
                .as_str()
                .filter(|v| !key.trim().is_empty() && !v.trim().is_empty())
                .map(|v| {
                    (
                        key.chars().take(80).collect(),
                        json!(v.chars().take(2000).collect::<String>()),
                    )
                })
        })
        .collect();
    object.insert("custom_transforms".into(), Value::Object(transforms));
    for key in [
        "ai_context",
        "auto_paste",
        "learn_corrections",
        "richer_context",
        "remove_fillers",
        "trailing_space",
        "sounds",
        "restore_clipboard",
        "keep_mic_warm",
        "mute_audio",
        "match_context",
        "smart_target",
        "launch_at_login",
    ] {
        if !object.get(key).is_some_and(Value::is_boolean) {
            object.insert(key.into(), baseline[key].clone());
        }
    }
    clamp_number(&mut object, &baseline, "ai_timeout", 3.0, 45.0);
    clamp_number(&mut object, &baseline, "learning_countdown", 5.0, 60.0);
    clamp_number(&mut object, &baseline, "writer_idle_minutes", 1.0, 120.0);
    clamp_number(&mut object, &baseline, "writer_gpu_gb", 0.0, 16.0);
    object.insert("ai_editing".into(), json!(false));
    object.insert("preload_rewriter".into(), json!(false));
    object.insert("command_hotkey".into(), json!(""));
    let restore = object
        .get("quick_shortcuts")
        .and_then(Value::as_object)
        .and_then(|m| m.get("restore"))
        .and_then(Value::as_str);
    let mut shortcuts = Map::new();
    if let Some(spec) = restore {
        if spec.is_empty() {
            shortcuts.insert("restore".into(), json!(""));
        } else if let Some((spec, keys)) = hotkey(spec)
            && keys != normalized_hotkey.1
        {
            shortcuts.insert("restore".into(), json!(spec));
        }
    }
    object.insert("quick_shortcuts".into(), Value::Object(shortcuts));
    Ok(Value::Object(object))
}

pub fn load(profile: &Path) -> Result<Value, String> {
    let path = profile.join("settings.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(defaults()),
        Err(e) => return Err(format!("Read settings {}: {e}", path.display())),
    };
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        format!(
            "Invalid settings JSON at {}: {e}; original retained; last valid backup is {}",
            path.display(),
            profile.join("settings.json.bak").display()
        )
    })?;
    validate(value).map_err(|e| {
        format!(
            "Invalid settings at {}: {e}; original retained",
            path.display()
        )
    })
}

fn temporary(profile: &Path, label: &str) -> PathBuf {
    profile.join(format!(
        ".{label}.{}-{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ))
}

fn durable_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("Create settings temporary file {}: {e}", path.display()))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Flush settings temporary file {}: {e}", path.display()))
}

/// Update on the coordinator's owner thread. Never replace or reset a corrupt
/// on-disk document, and keep a last-valid copy before replacing settings.json.
pub fn update(profile: &Path, current: &Value, changes: &Value) -> Result<Value, String> {
    let mut merged = current
        .as_object()
        .ok_or("Current settings must be an object")?
        .clone();
    let changes = changes
        .as_object()
        .ok_or("Settings changes must be an object")?;
    let baseline = defaults();
    for (key, value) in changes {
        if let Some(default) = baseline.get(key) {
            let compatible = if default.is_boolean() {
                value.is_boolean()
            } else if default.is_string() {
                value.is_string()
            } else if default.is_object() {
                value.is_object()
            } else {
                value.is_number()
            };
            if !compatible {
                return Err(format!("Invalid type for setting {key}"));
            }
        }
        merged.insert(key.clone(), value.clone());
    }
    if let Some(spec) = changes.get("hotkey").and_then(Value::as_str)
        && hotkey(spec).is_none()
    {
        return Err("Invalid dictation shortcut".into());
    }
    if let Some(bindings) = changes.get("quick_shortcuts").and_then(Value::as_object) {
        if let Some(spec) = bindings.get("restore") {
            let spec = spec.as_str().ok_or("Restore shortcut must be text")?;
            if !spec.is_empty() {
                let (_, restore_keys) = hotkey(spec).ok_or("Invalid Restore shortcut")?;
                let (_, dictation_keys) = hotkey(
                    merged
                        .get("hotkey")
                        .and_then(Value::as_str)
                        .unwrap_or(DEFAULT_HOTKEY),
                )
                .ok_or("Invalid dictation shortcut")?;
                if restore_keys == dictation_keys {
                    return Err("Each dictation and restore shortcut must be different.".into());
                }
            }
        }
    } else if changes.contains_key("hotkey")
        && let Some(spec) = merged
            .get("quick_shortcuts")
            .and_then(|v| v.get("restore"))
            .and_then(Value::as_str)
        && !spec.is_empty()
        && hotkey(spec).map(|(_, keys)| keys)
            == hotkey(
                merged
                    .get("hotkey")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_HOTKEY),
            )
            .map(|(_, keys)| keys)
    {
        return Err("Each dictation and restore shortcut must be different.".into());
    }
    let updated = validate(Value::Object(merged))?;
    fs::create_dir_all(profile)
        .map_err(|e| format!("Create settings profile {}: {e}", profile.display()))?;
    let path = profile.join("settings.json");
    let temp = temporary(profile, "settings");
    let backup_temp = temporary(profile, "settings-backup");
    let result = (|| {
        match fs::read(&path) {
            Ok(bytes) => {
                let old: Value = serde_json::from_slice(&bytes).map_err(|e| {
                    format!(
                        "Existing settings {} are invalid; refusing to overwrite: {e}",
                        path.display()
                    )
                })?;
                if !old.is_object() {
                    return Err("Existing settings are not an object; refusing to overwrite".into());
                }
                durable_write(&backup_temp, &bytes)?;
                fs::rename(&backup_temp, profile.join("settings.json.bak"))
                    .map_err(|e| format!("Replace last valid settings backup: {e}"))?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Read previous settings before update: {e}")),
        }
        let mut bytes =
            serde_json::to_vec_pretty(&updated).map_err(|e| format!("Serialize settings: {e}"))?;
        bytes.push(b'\n');
        durable_write(&temp, &bytes)?;
        // std::fs::rename replaces a destination file on Windows, on the same
        // filesystem; unlike remove-then-rename it never creates an empty gap.
        fs::rename(&temp, &path).map_err(|e| {
            format!(
                "Replace settings {}: {e}; original and backup retained",
                path.display()
            )
        })?;
        Ok(())
    })();
    if result.is_err() {
        // These are exclusively create_new paths allocated by this invocation.
        let _ = fs::remove_file(&temp);
        let _ = fs::remove_file(&backup_temp);
    }
    result?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "herro-settings-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn valid_existing_settings_and_opaque_legacy_fields_are_retained() {
        let p = profile();
        let raw = json!({"hotkey":"6","device":"cpu","speech_model":"whisper_turbo","speech_language":"EN","auto_paste":false,"microphone":"Microphone 😀","writing_sample":"private legacy text","mystery":{"arbitrary":[1,2]},"app_styles":{"Straße|HELLO":"verbatim"},"quick_shortcuts":{"restore":"17+18+8","rewrite":"17+18+82"},"ai_editing":true,"preload_rewriter":true,"command_hotkey":"17+18+32"});
        fs::write(p.join("settings.json"), serde_json::to_vec(&raw).unwrap()).unwrap();
        let before = fs::read(p.join("settings.json")).unwrap();
        let current = load(&p).unwrap();
        assert_eq!(fs::read(p.join("settings.json")).unwrap(), before);
        assert_eq!(current["hotkey"], "6");
        assert_eq!(current["speech_language"], "en");
        assert_eq!(current["auto_paste"], false);
        assert_eq!(current["mystery"], raw["mystery"]);
        assert_eq!(current["app_styles"]["strasse|hello"], "verbatim");
        assert_eq!(current["ai_editing"], false);
        assert_eq!(current["preload_rewriter"], false);
        assert_eq!(current["command_hotkey"], "");
        assert!(current["quick_shortcuts"].get("rewrite").is_none());
        let updated = update(&p, &current, &json!({"sounds":false})).unwrap();
        assert_eq!(load(&p).unwrap(), updated);
        assert_eq!(updated["mystery"], raw["mystery"]);
        assert_eq!(fs::read(p.join("settings.json.bak")).unwrap(), before);
    }

    #[test]
    fn invalid_document_is_not_reset_or_overwritten() {
        let p = profile();
        let path = p.join("settings.json");
        fs::write(&path, b"{broken").unwrap();
        assert!(load(&p).unwrap_err().contains("Invalid settings JSON"));
        assert!(update(&p, &defaults(), &json!({"sounds":false})).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
        assert!(!p.join("settings.json.bak").exists());
    }

    #[test]
    fn migration_clamps_values_and_keeps_disabled_restore() {
        let result=validate(json!({"hotkey":"right_ctrl","speech_model":"parakeet","speech_language":"bad-language","quick_shortcuts":{"restore":""},"learning_countdown":100,"writer_gpu_gb":true,"ai_timeout":1,"writing_style":"professional"})).unwrap();
        assert_eq!(result["hotkey"], "163");
        assert_eq!(result["speech_model"], SPEECH_MODELS[0]);
        assert_eq!(result["speech_language"], "auto");
        assert_eq!(result["learning_countdown"], 60);
        assert_eq!(result["writer_gpu_gb"], 10);
        assert_eq!(result["ai_timeout"], 3);
        assert_eq!(result["quick_shortcuts"]["restore"], "");
        assert_eq!(result["writing_style"], "natural");
    }

    #[test]
    fn invalid_update_and_duplicate_shortcuts_leave_files_unchanged() {
        let p = profile();
        let current = update(&p, &defaults(), &json!({"hotkey":"6"})).unwrap();
        let before = fs::read(p.join("settings.json")).unwrap();
        assert!(update(&p, &current, &json!({"auto_paste":"yes"})).is_err());
        assert!(update(&p, &current, &json!({"hotkey":"999"})).is_err());
        assert!(update(&p, &current, &json!({"quick_shortcuts":{"restore":"6"}})).is_err());
        assert_eq!(fs::read(p.join("settings.json")).unwrap(), before);
    }

    #[test]
    fn fresh_profile_does_not_write_until_explicit_update() {
        let p = profile();
        assert_eq!(load(&p).unwrap(), defaults());
        assert!(!p.join("settings.json").exists());
        let saved = update(
            &p,
            &defaults(),
            &json!({"hotkey":"17+ 18+8","quick_shortcuts":{}}),
        )
        .unwrap();
        assert_eq!(saved["hotkey"], "17+18+8");
        assert_eq!(load(&p).unwrap(), saved);
    }

    #[test]
    fn app_style_scopes_use_exact_python_unicode_15_casefold() {
        let current = validate(json!({"app_styles": {"Ა|HELLO": "verbatim"}})).unwrap();
        assert_eq!(current["app_styles"]["ა|hello"], "verbatim");
    }
}
