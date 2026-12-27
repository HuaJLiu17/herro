//! Speech recognition with the model built into macOS. It runs in this
//! process, so there is no Python worker and no model file to download.
use crate::windows::ffi;
use herro_core::names::{settle, sounds_close};
use herro_core::speech;
use std::ffi::{CStr, CString, c_char};
use std::path::Path;

use crate::settings::SPEECH_MODELS as MODELS;

pub struct AsrClient {
    model: String,
    language: CString,
    words: Vec<String>,
}

/// The model that can be told names.
const NAMES_MODEL: &str = "apple_dictation";
/// Sentences per stretch of speech that get a second opinion.
const NAMES_LIMIT: usize = 6;

/// Some text and when it was said, in seconds.
#[derive(Debug, PartialEq)]
struct Piece {
    start: f64,
    end: f64,
    text: String,
}

fn piece(line: &str) -> Option<Piece> {
    let mut parts = line.splitn(3, '\t');
    Some(Piece {
        start: parts.next()?.parse().ok()?,
        end: parts.next()?.parse().ok()?,
        text: parts.next()?.to_owned(),
    })
}

fn text_of(pieces: &[Piece]) -> String {
    pieces.iter().map(|piece| piece.text.as_str()).collect()
}

fn sentences(pieces: &[Piece]) -> impl Iterator<Item = &[Piece]> {
    pieces.split_inclusive(|piece| piece.text.trim_end().ends_with(['.', '?', '!']))
}

/// The sound of one sentence, with a little room on both sides.
fn part<'a>(samples: &'a [f32], sentence: &[Piece]) -> Option<&'a [f32]> {
    let times = || sentence.iter().filter(|piece| piece.start >= 0.0);
    let at = |seconds: f64| {
        ((seconds.max(0.0) * f64::from(speech::SAMPLE_RATE)) as usize).min(samples.len())
    };
    let start = times().map(|piece| piece.start).reduce(f64::min)?;
    let end = times().map(|piece| piece.end).reduce(f64::max)?;
    let found = samples.get(at(start - 0.15)..at(end + 0.15))?;
    (found.len() >= speech::SAMPLE_RATE as usize / 5).then_some(found)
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
            words: Vec::new(),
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

    /// Names from the dictionary. "apple_dictation" can be told them, and
    /// "apple_speech" cannot, so `hear` lets the first settle names for the
    /// second.
    pub fn set_vocabulary(&mut self, words: &[String]) {
        self.words = words
            .iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|word| !word.is_empty())
            .take(100)
            .collect();
    }

    pub fn transcribe(&mut self, audio: &[f32], sr: u32) -> Result<String, String> {
        if audio.is_empty() {
            return Ok(String::new());
        }
        if self.model.is_empty() {
            return Err("speech model is not loaded".into());
        }
        let audio = speech::resample(audio, sr)?;
        let mut texts = Vec::new();
        for range in speech::split_long(&audio, speech::SAMPLE_RATE)? {
            let samples = &audio[range];
            if samples.len() < speech::SAMPLE_RATE as usize / 10 {
                continue;
            }
            texts.push(self.hear(samples)?);
        }
        Ok(speech::join_chunks(&texts))
    }

    /// One pass of the chosen model. Then each sentence that may hold a name
    /// goes to the model that knows the names, alone: with the whole dictation
    /// in view, one "Herro" makes it hear every later "hero" as "Herro" too.
    fn hear(&self, samples: &[f32]) -> Result<String, String> {
        let pieces = self.ask(samples, &self.model)?;
        if self.model == NAMES_MODEL || self.words.is_empty() {
            return Ok(text_of(&pieces).trim().to_owned());
        }
        let mut left = NAMES_LIMIT;
        let text: String = std::thread::scope(|scope| {
            let parts: Vec<_> = sentences(&pieces)
                .map(|sentence| {
                    let heard = text_of(sentence);
                    let close = left > 0 && sounds_close(&heard, &self.words);
                    let samples = close.then(|| part(samples, sentence)).flatten();
                    left -= usize::from(samples.is_some());
                    let second =
                        samples.map(|samples| scope.spawn(move || self.ask(samples, NAMES_MODEL)));
                    (heard, second)
                })
                .collect();
            parts
                .into_iter()
                .map(|(heard, second)| match second {
                    // Names are a bonus. A failure must not lose a dictation.
                    Some(second) => {
                        let hinted = second.join().ok().and_then(Result::ok).unwrap_or_default();
                        settle(&heard, &text_of(&hinted), &self.words)
                    }
                    None => heard,
                })
                .collect()
        });
        Ok(text.trim().to_owned())
    }

    fn ask(&self, samples: &[f32], model: &str) -> Result<Vec<Piece>, String> {
        let mut message = std::ptr::null_mut();
        // SAFETY: every pointer stays valid for the call, `count` is the exact
        // length, and `message` receives one string that `take` frees.
        let status = unsafe {
            ffi::herro_speech_transcribe(
                samples.as_ptr(),
                samples.len() as isize,
                c_string(model).as_ptr(),
                self.language.as_ptr(),
                c_string(&self.words.join("\n")).as_ptr(),
                &mut message,
            )
        };
        let message = take(message);
        if status != 0 {
            return Err(message);
        }
        Ok(message.lines().filter_map(piece).collect())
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

    #[test]
    fn a_sentence_keeps_its_own_words_and_sound() {
        let pieces: Vec<Piece> = [
            "0.0\t0.5\tOpen",
            "0.5\t1.0\t hero.",
            "2.0\t2.5\t Then",
            "2.5\t3.0\t go",
        ]
        .iter()
        .filter_map(|line| piece(line))
        .collect();
        let found: Vec<_> = sentences(&pieces).map(text_of).collect();
        assert_eq!(found, ["Open hero.", " Then go"]);
        let samples = vec![0.0; 3 * speech::SAMPLE_RATE as usize];
        let lengths: Vec<_> = sentences(&pieces)
            .map(|sentence| part(&samples, sentence).unwrap().len())
            .collect();
        assert_eq!(lengths, [18_400, 18_400]);
        assert_eq!(part(&samples, &[piece("-1\t-1\thero").unwrap()]), None);
        assert_eq!(piece("not a piece"), None);
    }

    /// Reads clips named NAME.wav with NAME.txt beside them.
    #[test]
    #[ignore = "needs HERRO_NAME_CLIPS and Apple's models"]
    fn names_are_right_in_clips() {
        let folder = std::env::var("HERRO_NAME_CLIPS").unwrap();
        let extra = std::env::var("HERRO_NAME_EXTRA").unwrap_or_default();
        let mut words = vec![
            "Herro",
            "Claude Code",
            "Claude",
            "Wispr Flow",
            "Jev",
            "TypeSafe",
            "Lewis",
        ];
        words.extend(extra.split(',').filter(|word| !word.is_empty()));
        let mut client = AsrClient::spawn_in_job(Path::new(""), Path::new(""), None).unwrap();
        client.load("cpu", "apple_speech", "auto").unwrap();
        let mut clips: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|end| end == "wav"))
            .collect();
        clips.sort();
        for clip in clips {
            let (audio, rate) = crate::audio::read_wav(&clip).unwrap();
            let mut results = Vec::new();
            for names in [&[][..], &words[..]] {
                client.set_vocabulary(
                    &names
                        .iter()
                        .map(|name| name.to_string())
                        .collect::<Vec<_>>(),
                );
                let started = std::time::Instant::now();
                let text = client.transcribe(&audio, rate).unwrap();
                results.push((started.elapsed().as_millis(), text));
            }
            let name = clip.file_stem().unwrap().to_string_lossy().into_owned();
            println!(
                "CLIP {name}\t{}\t{}\t{}\t{}",
                results[0].0, results[1].0, results[0].1, results[1].1
            );
        }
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
