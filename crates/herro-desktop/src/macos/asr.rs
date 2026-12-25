//! Speech recognition with the model built into macOS. It runs in this
//! process, so there is no Python worker and no model file to download.
use crate::windows::ffi;
use herro_core::speech;
use std::ffi::{CStr, CString, c_char};
use std::path::Path;

use crate::settings::SPEECH_MODELS as MODELS;

pub struct AsrClient {
    model: String,
    language: CString,
    words: CString,
}

/// Take a string the bridge allocated, and free it.
fn take(text: *mut c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the bridge returned a NUL-terminated string that this side owns.
    unsafe {
        let value = CStr::from_ptr(text).to_string_lossy().into_owned();
        ffi::herro_speech_free(text);
        value
    }
}

fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).expect("NUL bytes were removed")
}

impl AsrClient {
    /// The arguments are the Windows worker's. The Mac needs none of them.
    pub fn spawn_in_job(
        _project_root: &Path,
        _python: &Path,
        _job: Option<&crate::supervisor::Job>,
    ) -> Result<Self, String> {
        Ok(Self {
            model: String::new(),
            language: c_string("auto"),
            words: c_string(""),
        })
    }

    pub fn model_key(&self) -> &str {
        &self.model
    }

    pub fn backend(&self) -> &str {
        match self.model.as_str() {
            "apple_dictation" => "Apple dictation model",
            _ => "Apple speech model",
        }
    }

    pub fn load(&mut self, _device: &str, model: &str, language: &str) -> Result<String, String> {
        if !MODELS.contains(&model) {
            return Err(format!("unknown speech model {model}"));
        }
        let language = c_string(language);
        let mut message = std::ptr::null_mut();
        // SAFETY: both strings outlive the call, and `message` receives one
        // string that `take` frees. This runs on the recognition thread.
        let status = unsafe {
            ffi::herro_speech_prepare(c_string(model).as_ptr(), language.as_ptr(), &mut message)
        };
        let message = take(message);
        if status != 0 {
            self.model.clear();
            return Err(message);
        }
        self.model = model.to_owned();
        self.language = language;
        Ok(self.backend().to_owned())
    }

    /// Names from the dictionary. Only "apple_dictation" uses them, and only as
    /// a nudge: on the sample it heard "Herro" in 11 of 42 tries. The spelling
    /// rules that run after recognition are what make names reliable.
    pub fn set_vocabulary(&mut self, words: &[String]) {
        let words: Vec<String> = words
            .iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|word| !word.is_empty())
            .take(100)
            .collect();
        self.words = c_string(&words.join("\n"));
    }

    pub fn transcribe(&mut self, audio: &[f32], sr: u32) -> Result<String, String> {
        if audio.is_empty() {
            return Ok(String::new());
        }
        if self.model.is_empty() {
            return Err("speech model is not loaded".into());
        }
        let audio = speech::resample(audio, sr)?;
        let model = c_string(&self.model);
        let mut texts = Vec::new();
        for range in speech::split_long(&audio, speech::SAMPLE_RATE)? {
            let samples = &audio[range];
            if samples.len() < speech::SAMPLE_RATE as usize / 10 {
                continue;
            }
            let mut message = std::ptr::null_mut();
            // SAFETY: every pointer stays valid for the call, `count` is the
            // exact length, and `message` receives one string `take` frees.
            let status = unsafe {
                ffi::herro_speech_transcribe(
                    samples.as_ptr(),
                    samples.len() as isize,
                    model.as_ptr(),
                    self.language.as_ptr(),
                    self.words.as_ptr(),
                    &mut message,
                )
            };
            let message = take(message);
            if status != 0 {
                return Err(message);
            }
            texts.push(message);
        }
        Ok(speech::join_chunks(&texts))
    }

    pub fn shutdown(&mut self) {
        self.model.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_models_and_unloaded_clients_are_errors() {
        let mut client = AsrClient::spawn_in_job(Path::new(""), Path::new(""), None).unwrap();
        assert!(client.load("cpu", "bark_pro", "auto").is_err());
        assert!(client.transcribe(&[0.1; 1600], 16_000).is_err());
        assert_eq!(client.transcribe(&[], 16_000).unwrap(), "");
    }

    /// Uses the model installed with macOS, so it only runs when asked for.
    #[test]
    #[ignore = "needs Apple's English model on this Mac"]
    fn the_sample_is_recognized() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/sample.wav");
        let (audio, rate) = crate::audio::read_wav(&sample).unwrap();
        for model in MODELS {
            let mut client = AsrClient::spawn_in_job(Path::new(""), Path::new(""), None).unwrap();
            client.load("cpu", model, "auto").unwrap();
            client.set_vocabulary(&["Herro".into()]);
            for _ in 0..3 {
                let started = std::time::Instant::now();
                let text = client.transcribe(&audio, rate).unwrap();
                println!("{model}: {} ms: {text}", started.elapsed().as_millis());
                assert!(text.contains("wherever my cursor is"));
            }
        }
    }

    #[test]
    #[ignore = "uses Apple's speech model"]
    fn the_accuracy_page_compares_both_models() {
        let folder = std::env::temp_dir().join(format!("herro-accuracy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let store = crate::store::Store::open(&folder.join("herro.db")).unwrap();
        let settings = crate::settings::defaults();
        let mut accuracy = crate::accuracy::Accuracy::new(&folder, &folder, Path::new("")).unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/sample.wav");
        accuracy.import(&sample).unwrap();
        let expected = "Hey, this is a quick test of Herro, a local dictation app. It should transcribe what I say and paste it wherever my cursor is, without sending anything to the cloud.";
        accuracy
            .save(&serde_json::json!({"expected":expected}))
            .unwrap();
        let result = accuracy
            .prepare_comparison(&serde_json::json!({"models":MODELS}), &settings, &store)
            .unwrap()
            .run(|_| {})
            .unwrap();
        println!("{:#}", result["summary"]);
        for model in MODELS {
            let errors = &result["summary"][model]["edited_mean_word_error_rate"];
            assert!(errors.as_f64().unwrap() < 0.1, "{model}: {errors}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
