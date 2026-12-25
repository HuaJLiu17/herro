//! Explicit local Accuracy samples and isolated recognition comparisons.
//!
//! Nothing in this module writes microphone audio until `save` is requested.
//! A comparison owns its model worker and snapshots vocabulary before leaving
//! the coordinator thread, so it cannot switch the active dictation model or
//! open another writable connection to the user's database.

use crate::{asr::AsrClient, audio, store::Store};
use herro_core::{app_context, writing};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);
const NOTE: &str =
    "Local corpus comparison. Synthetic recordings are not a personal voice benchmark.";

struct PendingAudio {
    samples: Vec<f32>,
    sample_rate: u32,
}

pub struct Accuracy {
    folder: PathBuf,
    project_root: PathBuf,
    python: PathBuf,
    pending: Option<PendingAudio>,
    recorder: Option<audio::Recorder>,
}

impl Accuracy {
    pub fn new(profile: &Path, project_root: &Path, python: &Path) -> Result<Self, String> {
        Ok(Self {
            folder: profile.join("accuracy"),
            project_root: project_root.to_owned(),
            python: python.to_owned(),
            pending: None,
            recorder: None,
        })
    }

    pub fn is_recording(&self) -> bool {
        self.recorder.is_some()
    }

    pub fn dispatch(
        &mut self,
        method: &str,
        args: &Value,
        settings: &Value,
        _store: &Store,
    ) -> Result<Value, String> {
        match method {
            "list" => self.list(),
            "record_start" => self.record_start(settings),
            "record_stop" => self.record_stop(),
            "import" => self.import(Path::new(required(args, "path")?)),
            "save" => self.save(args),
            "update" => self.update(args),
            "cancel_recording" => {
                self.cancel_recording();
                Ok(json!({"recording": false}))
            }
            "compare" => Err(
                "Prepare Accuracy comparison on the coordinator and run its owned job in a worker"
                    .into(),
            ),
            _ => Err(format!("Unknown Accuracy operation: {method}")),
        }
    }

    pub fn list(&self) -> Result<Value, String> {
        let manifest = self.read_manifest()?;
        Ok(json!({
            "cases": cases(&manifest)?,
            "recording": self.is_recording(),
            "pending": self.pending.is_some(),
            "folder": self.folder,
        }))
    }

    pub fn record_start(&mut self, settings: &Value) -> Result<Value, String> {
        if self.is_recording() {
            return Err("An Accuracy sample is already recording".into());
        }
        let mut recorder = audio::Recorder::new();
        recorder.set_warm_seconds(0.0);
        if let Err(error) = recorder.start(string(settings, "microphone")) {
            recorder.close();
            return Err(format!("Could not start Accuracy sample: {error}"));
        }
        self.recorder = Some(recorder);
        Ok(json!({"recording": true, "pending": self.pending.is_some()}))
    }

    pub fn record_stop(&mut self) -> Result<Value, String> {
        let mut recorder = self
            .recorder
            .take()
            .ok_or("No Accuracy sample is recording")?;
        let result = recorder.stop();
        recorder.close();
        let (samples, sample_rate) = result?;
        self.set_pending(samples, sample_rate)
    }

    pub fn cancel_recording(&mut self) {
        if let Some(mut recorder) = self.recorder.take() {
            recorder.cancel();
            recorder.close();
        }
    }

    pub fn import(&mut self, path: &Path) -> Result<Value, String> {
        if self.is_recording() {
            return Err("Stop the Accuracy recording before importing audio".into());
        }
        let (samples, sample_rate) = audio::read_wav(path)?;
        self.set_pending(samples, sample_rate)
    }

    fn set_pending(&mut self, samples: Vec<f32>, sample_rate: u32) -> Result<Value, String> {
        if sample_rate == 0 || samples.iter().any(|sample| !sample.is_finite()) {
            return Err("Accuracy audio must have a valid sample rate and finite samples".into());
        }
        let seconds = samples.len() as f64 / sample_rate as f64;
        self.pending = Some(PendingAudio {
            samples,
            sample_rate,
        });
        Ok(json!({
            "recording": false,
            "pending": true,
            "seconds": seconds,
            "sample_rate": sample_rate,
        }))
    }

    pub fn save(&mut self, args: &Value) -> Result<Value, String> {
        let expected = required(args, "expected")?.trim();
        if expected.is_empty() {
            return Err("Record or import audio and enter its intended text first".into());
        }
        let pending = self
            .pending
            .as_ref()
            .ok_or("Record or import audio and enter its intended text first")?;
        let seconds = pending.samples.len() as f64 / pending.sample_rate as f64;
        if !(0.3..=120.0).contains(&seconds) {
            return Err("Use samples between 0.3 and 120 seconds".into());
        }
        let mut manifest = self.read_manifest()?;
        let id = self.fresh_id()?;
        let filename = format!("{id}.wav");
        let sample_path = self.folder.join(&filename);
        let case = json!({
            "id": id,
            "audio": filename,
            "expected": expected,
            "reference": string(args, "reference").trim(),
            "context": string(args, "context"),
            "app": string(args, "app"),
            "voice_source": "user",
        });
        manifest["cases"]
            .as_array_mut()
            .ok_or("Accuracy corpus cases must be an array")?
            .push(case.clone());
        fs::create_dir_all(&self.folder)
            .map_err(|error| format!("Could not create Accuracy folder: {error}"))?;
        audio::write_wav(&sample_path, &pending.samples, pending.sample_rate)?;
        if let Err(error) = write_json_atomic(&self.folder.join("corpus.json"), &manifest) {
            // Only this request's newly created file can be removed. The pending
            // samples remain in memory, so a failed manifest save is retryable.
            let _ = fs::remove_file(&sample_path);
            return Err(error);
        }
        self.pending = None;
        Ok(json!({
            "case": case, "cases": cases(&manifest)?,
            "pending": false, "recording": self.is_recording(),
        }))
    }

    pub fn update(&mut self, args: &Value) -> Result<Value, String> {
        let expected = required(args, "expected")?.trim();
        if expected.is_empty() {
            return Err("Enter the selected sample's intended text first".into());
        }
        let mut manifest = self.read_manifest()?;
        let rows = manifest["cases"]
            .as_array_mut()
            .ok_or("Accuracy corpus cases must be an array")?;
        let index = if let Some(id) = args.get("id").and_then(Value::as_str) {
            rows.iter()
                .position(|row| row.get("id").and_then(Value::as_str) == Some(id))
                .ok_or("Selected Accuracy sample no longer exists")?
        } else {
            args.get("index")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .filter(|index| *index < rows.len())
                .ok_or("Choose an Accuracy sample to update")?
        };
        let row = rows[index]
            .as_object_mut()
            .ok_or("Accuracy sample must be an object")?;
        row.insert("expected".into(), Value::String(expected.into()));
        for field in ["reference", "context", "app"] {
            if let Some(value) = args.get(field) {
                let value = value
                    .as_str()
                    .ok_or_else(|| format!("Accuracy {field} must be text"))?;
                row.insert(field.into(), Value::String(value.into()));
            }
        }
        write_json_atomic(&self.folder.join("corpus.json"), &manifest)?;
        Ok(json!({
            "cases": cases(&manifest)?, "recording": self.is_recording(),
            "pending": self.pending.is_some(),
        }))
    }

    pub fn prepare_comparison(
        &self,
        args: &Value,
        settings: &Value,
        store: &Store,
    ) -> Result<ComparisonJob, String> {
        if self.is_recording() {
            return Err("Stop the Accuracy recording before comparing samples".into());
        }
        let manifest = self.read_manifest()?;
        let rows = cases(&manifest)?;
        if rows.is_empty()
            || rows
                .iter()
                .any(|case| string(case, "expected").trim().is_empty())
        {
            return Err("Add audio and its intended text before comparing".into());
        }
        let models = parse_models(args)?;
        let snippets = store.dispatch("snippets", &json!({}))?;
        let mut prepared = Vec::with_capacity(rows.len());
        for case in rows {
            if case.get("id").is_none() {
                return Err("Accuracy sample is missing its ID".into());
            }
            let app = string(case, "app");
            let title = string(case, "title");
            let (site, category) = app_context::classify(app, title, "");
            let context = json!({
                "app": app,
                "title": title,
                "before": string(case, "context"),
                "after": "", "selected": "", "hwnd": 0,
                "focus_id": [], "protected": false,
                "site": site, "category": category, "visible": "",
            });
            let scope = app_context::vocabulary_scope(&context);
            let entries = store.dispatch("dictionary_for", &json!({"scope": scope}))?;
            let audio_name = required(case, "audio")?;
            if audio_name.is_empty() {
                return Err("Accuracy sample is missing its WAV filename".into());
            }
            prepared.push(PreparedCase {
                case: case.clone(),
                audio_path: self.folder.join(audio_name),
                context,
                entries,
            });
        }
        Ok(ComparisonJob {
            folder: self.folder.clone(),
            project_root: self.project_root.clone(),
            python: self.python.clone(),
            supervisor_job: None,
            settings: settings.clone(),
            snippets,
            models,
            cases: prepared,
        })
    }

    fn read_manifest(&self) -> Result<Value, String> {
        let path = self.folder.join("corpus.json");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(json!({"cases": []}));
            }
            Err(error) => return Err(format!("Could not read Accuracy corpus: {error}")),
        };
        let manifest: Value = serde_json::from_str(&text)
            .map_err(|error| format!("Accuracy corpus is invalid JSON: {error}"))?;
        cases(&manifest)?;
        Ok(manifest)
    }

    fn fresh_id(&self) -> Result<String, String> {
        for _ in 0..100 {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| format!("Could not create Accuracy sample ID: {error}"))?
                .as_nanos();
            let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed) as u128;
            let id = format!("{:012x}", (nanos ^ sequence) & 0xffff_ffff_ffff);
            if !self.folder.join(format!("{id}.wav")).exists() {
                return Ok(id);
            }
        }
        Err("Could not allocate a unique Accuracy sample filename".into())
    }
}

impl Drop for Accuracy {
    fn drop(&mut self) {
        self.cancel_recording();
    }
}

struct PreparedCase {
    case: Value,
    audio_path: PathBuf,
    context: Value,
    entries: Value,
}

/// Owned inputs captured on the coordinator; no Store/COM/Qt objects cross threads.
pub struct ComparisonJob {
    folder: PathBuf,
    project_root: PathBuf,
    python: PathBuf,
    supervisor_job: Option<Arc<crate::supervisor::Job>>,
    settings: Value,
    snippets: Value,
    models: Vec<String>,
    cases: Vec<PreparedCase>,
}

impl ComparisonJob {
    /// Keep the same containment object as the primary application supervisor.
    /// A comparison owns its worker, but it is still part of Herro's process tree.
    pub fn assign_job(&mut self, job: Arc<crate::supervisor::Job>) {
        self.supervisor_job = Some(job);
    }

    pub fn run(self, mut progress: impl FnMut(String)) -> Result<Value, String> {
        let mut recognizer = AsrClient::spawn_in_job(
            &self.project_root,
            &self.python,
            self.supervisor_job.as_deref(),
        )?;
        let result = self.run_with(&mut recognizer, &mut progress);
        recognizer.shutdown();
        result
    }

    fn run_with(
        &self,
        recognizer: &mut impl Recognizer,
        progress: &mut impl FnMut(String),
    ) -> Result<Value, String> {
        let mut results = Vec::new();
        let mut summary = serde_json::Map::new();
        for model in &self.models {
            progress(format!("Loading {model}…"));
            let backend = recognizer.load(
                string(&self.settings, "device"),
                model,
                string(&self.settings, "speech_language"),
            )?;
            for (index, prepared) in self.cases.iter().enumerate() {
                progress(format!("{model}: {}/{}", index + 1, self.cases.len()));
                let (audio, sample_rate) = audio::read_wav(&prepared.audio_path)?;
                let tick = Instant::now();
                let raw = recognizer.transcribe(&audio, sample_rate)?;
                let recognition_seconds = tick.elapsed().as_secs_f64();
                let edited = writing::process(
                    &raw,
                    &self.settings,
                    &prepared.entries,
                    &self.snippets,
                    &prepared.context,
                    None,
                )?;
                let expected = string(&prepared.case, "expected");
                let reference = string(&prepared.case, "reference");
                let reference = if reference.is_empty() {
                    expected
                } else {
                    reference
                };
                results.push(json!({
                    "id": prepared.case.get("id").cloned().unwrap_or(Value::Null),
                    "model": model,
                    "backend": backend,
                    "voice_source": prepared.case.get("voice_source").cloned().unwrap_or_else(|| Value::String("user".into())),
                    "raw": raw,
                    "edited": string(&edited, "text"),
                    "raw_word_error_rate": herro_core::accuracy::error_rate(reference, &raw),
                    "edited_word_error_rate": herro_core::accuracy::error_rate(expected, string(&edited, "text")),
                    "warning": string(&edited, "warning"),
                    "recognition_seconds": recognition_seconds,
                    "editing_seconds": edited.get("seconds").and_then(Value::as_f64).unwrap_or(0.0),
                    "total_seconds": tick.elapsed().as_secs_f64(),
                }));
            }
            let rows: Vec<_> = results
                .iter()
                .filter(|row| string(row, "model") == model)
                .collect();
            summary.insert(model.clone(), summarize(&rows)?);
        }
        let report = json!({
            "note": NOTE,
            "corpus": self.folder.join("corpus.json"),
            "cases": self.cases.len(),
            "results": results,
            "summary": summary,
        });
        write_json_atomic(&self.folder.join("comparison.json"), &report)?;
        Ok(report)
    }
}

trait Recognizer {
    fn load(&mut self, device: &str, model: &str, language: &str) -> Result<String, String>;
    fn transcribe(&mut self, audio: &[f32], sample_rate: u32) -> Result<String, String>;
}

impl Recognizer for AsrClient {
    fn load(&mut self, device: &str, model: &str, language: &str) -> Result<String, String> {
        let backend = AsrClient::load(self, device, model, language)?;
        if self.model_key() != model {
            return Err(format!(
                "{model} fell back to {}; comparison stopped",
                self.model_key()
            ));
        }
        Ok(backend)
    }

    fn transcribe(&mut self, audio: &[f32], sample_rate: u32) -> Result<String, String> {
        AsrClient::transcribe(self, audio, sample_rate)
    }
}

fn summarize(rows: &[&Value]) -> Result<Value, String> {
    if rows.is_empty() {
        return Err("An Accuracy comparison produced no result rows".into());
    }
    let mean = |key| {
        rows.iter()
            .map(|row| row.get(key).and_then(Value::as_f64).unwrap_or(0.0))
            .sum::<f64>()
            / rows.len() as f64
    };
    let mut times: Vec<_> = rows
        .iter()
        .map(|row| row["total_seconds"].as_f64().unwrap_or(0.0))
        .collect();
    times.sort_by(f64::total_cmp);
    let middle = times.len() / 2;
    let median = if times.len().is_multiple_of(2) {
        (times[middle - 1] + times[middle]) / 2.0
    } else {
        times[middle]
    };
    Ok(json!({
        "raw_mean_word_error_rate": mean("raw_word_error_rate"),
        "edited_mean_word_error_rate": mean("edited_word_error_rate"),
        "median_seconds": median,
    }))
}

fn parse_models(args: &Value) -> Result<Vec<String>, String> {
    let Some(value) = args.get("models") else {
        return Ok(vec![crate::settings::SPEECH_MODELS[0].into()]);
    };
    let rows = value.as_array().ok_or("Accuracy models must be an array")?;
    if rows.is_empty() {
        return Err("Choose at least one installed speech model".into());
    }
    rows.iter()
        .map(|value| match value.as_str() {
            Some(model) if crate::settings::SPEECH_MODELS.contains(&model) => Ok(model.to_owned()),
            _ => Err("Accuracy supports only the speech models Herro offers here".into()),
        })
        .collect()
}

fn string<'a>(value: &'a Value, field: &str) -> &'a str {
    value.get(field).and_then(Value::as_str).unwrap_or("")
}

fn required<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Accuracy {field} must be text"))
}

fn cases(manifest: &Value) -> Result<&Vec<Value>, String> {
    let rows = manifest
        .get("cases")
        .and_then(Value::as_array)
        .ok_or("Accuracy corpus cases must be an array")?;
    if rows.iter().any(|row| !row.is_object()) {
        return Err("Every Accuracy sample must be an object".into());
    }
    Ok(rows)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or("Accuracy file has no parent folder")?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create Accuracy folder: {error}"))?;
    let filename = path.file_name().ok_or("Accuracy filename is missing")?;
    let mut temporary_name = filename.to_os_string();
    temporary_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = parent.join(temporary_name);
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("Could not encode Accuracy metadata: {error}"))?;
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| format!("Could not stage Accuracy metadata: {error}"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("Could not flush Accuracy metadata: {error}"))?;
        drop(file);
        fs::rename(&temporary, path)
            .map_err(|error| format!("Could not replace Accuracy metadata: {error}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "herro-accuracy-{}-{stamp}-{sequence}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            // This exact directory was created by this test and contains only
            // synthetic samples, never the user's APPDATA profile.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn accuracy(root: &Path) -> Accuracy {
        Accuracy::new(root, root, Path::new("python.exe")).unwrap()
    }

    #[test]
    fn construction_and_pending_audio_do_not_save_recordings() {
        let root = TempRoot::new();
        let mut accuracy = accuracy(&root.0);
        assert!(!root.0.join("accuracy").exists());
        accuracy.set_pending(vec![0.2; 16_000], 16_000).unwrap();
        assert!(!root.0.join("accuracy").exists());
        assert!(accuracy.save(&json!({"expected": " "})).is_err());
        assert!(!root.0.join("accuracy").exists());
    }

    #[test]
    fn explicit_save_preserves_text_metadata_and_updates_only_selected_case() {
        let root = TempRoot::new();
        let mut accuracy = accuracy(&root.0);
        accuracy.set_pending(vec![0.2; 16_000], 16_000).unwrap();
        let saved = accuracy
            .save(&json!({
                "expected": "  Meet Jev at 12.  ", "reference": "  meet jeff at twelve  ",
                "context": " Preserve spaces ", "app": "outlook",
            }))
            .unwrap();
        assert_eq!(saved["case"]["expected"], "Meet Jev at 12.");
        assert_eq!(saved["case"]["reference"], "meet jeff at twelve");
        assert_eq!(saved["case"]["context"], " Preserve spaces ");
        assert!(accuracy.pending.is_none());
        let path = root
            .0
            .join("accuracy")
            .join(saved["case"]["audio"].as_str().unwrap());
        let (audio, rate) = audio::read_wav(&path).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(audio.len(), 16_000);
        accuracy
            .update(&json!({"id": saved["case"]["id"], "expected": "  Updated.  "}))
            .unwrap();
        let list = accuracy.list().unwrap();
        assert_eq!(list["cases"][0]["expected"], "Updated.");
        assert_eq!(list["cases"][0]["reference"], "meet jeff at twelve");
        assert_eq!(list["cases"][0]["audio"], saved["case"]["audio"]);
    }

    #[test]
    fn save_rejects_short_long_and_nonfinite_audio_without_writing() {
        let root = TempRoot::new();
        let mut accuracy = accuracy(&root.0);
        assert!(accuracy.set_pending(vec![f32::NAN], 16_000).is_err());
        for samples in [100, 120 * 16_000 + 1] {
            accuracy.set_pending(vec![0.1; samples], 16_000).unwrap();
            assert!(accuracy.save(&json!({"expected":"Hello"})).is_err());
            assert!(!root.0.join("accuracy").exists());
        }
    }

    #[test]
    fn invalid_manifest_is_not_overwritten_and_pending_audio_survives() {
        let root = TempRoot::new();
        let mut accuracy = accuracy(&root.0);
        fs::create_dir_all(&accuracy.folder).unwrap();
        let manifest = accuracy.folder.join("corpus.json");
        fs::write(&manifest, "{broken").unwrap();
        accuracy.set_pending(vec![0.1; 16_000], 16_000).unwrap();
        assert!(accuracy.save(&json!({"expected":"Hello"})).is_err());
        assert!(accuracy.pending.is_some());
        assert_eq!(fs::read_to_string(manifest).unwrap(), "{broken");
        assert_eq!(fs::read_dir(&accuracy.folder).unwrap().count(), 1);
    }

    #[test]
    fn model_selection_and_summary_match_existing_report_semantics() {
        assert_eq!(
            parse_models(&json!({})).unwrap(),
            [crate::settings::SPEECH_MODELS[0]]
        );
        assert!(parse_models(&json!({"models":[]})).is_err());
        assert!(parse_models(&json!({"models":["parakeet"]})).is_err());
        let rows = [
            json!({"raw_word_error_rate":0.5,"edited_word_error_rate":0.0,"total_seconds":1.0}),
            json!({"raw_word_error_rate":0.0,"edited_word_error_rate":0.5,"total_seconds":3.0}),
        ];
        let summary = summarize(&rows.iter().collect::<Vec<_>>()).unwrap();
        assert_eq!(summary["raw_mean_word_error_rate"], 0.25);
        assert_eq!(summary["edited_mean_word_error_rate"], 0.25);
        assert_eq!(summary["median_seconds"], 2.0);
    }

    #[test]
    fn replacement_is_atomic_and_preserves_other_manifest_metadata() {
        let root = TempRoot::new();
        let path = root.0.join("corpus.json");
        write_json_atomic(&path, &json!({"cases":[],"owner_note":"保留"})).unwrap();
        write_json_atomic(&path, &json!({"cases":[{"id":"x"}],"owner_note":"保留"})).unwrap();
        let value: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(value["owner_note"], "保留");
        assert_eq!(value["cases"][0]["id"], "x");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    }

    struct FakeRecognizer {
        models: Vec<String>,
        fail: bool,
    }

    impl Recognizer for FakeRecognizer {
        fn load(&mut self, _device: &str, model: &str, _language: &str) -> Result<String, String> {
            self.models.push(model.into());
            if self.fail {
                Err("Synthetic model-load failure".into())
            } else {
                Ok(format!("{model} / synthetic"))
            }
        }

        fn transcribe(&mut self, samples: &[f32], sample_rate: u32) -> Result<String, String> {
            assert_eq!(sample_rate, 16_000);
            assert_eq!(samples.len(), 16_000);
            Ok("Hello world.".into())
        }
    }

    fn comparison_job(root: &Path) -> ComparisonJob {
        let folder = root.join("accuracy");
        fs::create_dir_all(&folder).unwrap();
        let audio_path = folder.join("synthetic.wav");
        let samples = vec![0.1; 16_000];
        audio::write_wav(&audio_path, &samples, 16_000).unwrap();
        ComparisonJob {
            folder,
            project_root: root.to_owned(),
            python: PathBuf::from("python.exe"),
            supervisor_job: None,
            settings: json!({
                "device":"cpu", "speech_language":"auto", "writing_style":"verbatim",
                "app_styles":{}, "remove_fillers":false,
            }),
            snippets: json!([]),
            models: vec!["bark_pro".into(), "whisper_turbo".into()],
            cases: vec![PreparedCase {
                case: json!({"id":"synthetic", "expected":"hello world", "reference":"", "voice_source":"synthetic"}),
                audio_path,
                context: json!({"app":"", "title":"", "protected":false}),
                entries: json!([]),
            }],
        }
    }

    #[test]
    fn owned_comparison_job_scores_each_model_and_keeps_report_schema() {
        let root = TempRoot::new();
        let job = comparison_job(&root.0);
        let settings_before = job.settings.clone();
        let mut recognizer = FakeRecognizer {
            models: Vec::new(),
            fail: false,
        };
        let mut progress = Vec::new();
        let report = job
            .run_with(&mut recognizer, &mut |text| progress.push(text))
            .unwrap();
        assert_eq!(recognizer.models, ["bark_pro", "whisper_turbo"]);
        assert_eq!(report["note"], NOTE);
        assert_eq!(report["cases"], 1);
        assert_eq!(report["results"].as_array().unwrap().len(), 2);
        assert_eq!(report["results"][0]["voice_source"], "synthetic");
        assert_eq!(report["results"][0]["raw_word_error_rate"], 0.0);
        assert_eq!(report["results"][0]["edited_word_error_rate"], 0.0);
        assert_eq!(
            report["summary"]["bark_pro"]["raw_mean_word_error_rate"],
            0.0
        );
        assert_eq!(progress.len(), 4);
        assert_eq!(job.settings, settings_before);
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(job.folder.join("comparison.json")).unwrap())
                .unwrap();
        assert_eq!(saved, report);

        // Generated independently from the existing Python run_comparison with
        // the same synthetic recognizer/corpus. Only measured timing and the
        // temporary path are normalized; no private recordings are used.
        let mut stable = report.clone();
        stable["corpus"] = Value::String("<isolated-corpus>/corpus.json".into());
        for row in stable["results"].as_array_mut().unwrap() {
            let row = row.as_object_mut().unwrap();
            row.remove("recognition_seconds");
            row.remove("total_seconds");
        }
        for summary in stable["summary"].as_object_mut().unwrap().values_mut() {
            summary.as_object_mut().unwrap().remove("median_seconds");
        }
        assert_eq!(
            stable,
            json!({
                "note": NOTE,
                "corpus":"<isolated-corpus>/corpus.json",
                "cases":1,
                "results":[
                    {"id":"synthetic","model":"bark_pro","backend":"bark_pro / synthetic",
                     "voice_source":"synthetic","raw":"Hello world.","edited":"Hello world.",
                     "raw_word_error_rate":0.0,"edited_word_error_rate":0.0,"warning":"","editing_seconds":0.0},
                    {"id":"synthetic","model":"whisper_turbo","backend":"whisper_turbo / synthetic",
                     "voice_source":"synthetic","raw":"Hello world.","edited":"Hello world.",
                     "raw_word_error_rate":0.0,"edited_word_error_rate":0.0,"warning":"","editing_seconds":0.0}
                ],
                "summary":{
                    "bark_pro":{"raw_mean_word_error_rate":0.0,"edited_mean_word_error_rate":0.0},
                    "whisper_turbo":{"raw_mean_word_error_rate":0.0,"edited_mean_word_error_rate":0.0}
                }
            })
        );
    }

    #[test]
    fn comparison_failure_does_not_replace_previous_report() {
        let root = TempRoot::new();
        let job = comparison_job(&root.0);
        let report_path = job.folder.join("comparison.json");
        fs::write(&report_path, "previous report").unwrap();
        let mut recognizer = FakeRecognizer {
            models: Vec::new(),
            fail: true,
        };
        assert!(job.run_with(&mut recognizer, &mut |_| {}).is_err());
        assert_eq!(fs::read_to_string(report_path).unwrap(), "previous report");
    }

    #[test]
    fn comparison_retains_shared_supervision_when_moved_to_worker_thread() {
        let root = TempRoot::new();
        let mut comparison = comparison_job(&root.0);
        let supervisor = Arc::new(crate::supervisor::Job::new().unwrap());
        comparison.assign_job(supervisor.clone());
        assert_eq!(Arc::strong_count(&supervisor), 2);
        std::thread::spawn(move || {
            assert!(comparison.supervisor_job.is_some());
            drop(comparison);
        })
        .join()
        .unwrap();
        assert_eq!(Arc::strong_count(&supervisor), 1);
    }
}
