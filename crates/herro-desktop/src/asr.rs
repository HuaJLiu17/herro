//! Supervised local inference. The Python child receives audio, never user context.
use herro_core::protocol::{self, Frame};
use herro_core::speech;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn startup_profile(stage: &str, started: Instant) {
    let Some(directory) = std::env::var_os("HERRO_STARTUP_PROFILE_DIR") else {
        return;
    };
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let ended_utc_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string();
    let directory = std::path::PathBuf::from(directory);
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let record = json!({"source":"rust-asr-client","pid":std::process::id(),"stage":stage,
        "elapsed_ms":elapsed_ms,"ended_utc_ns":ended_utc_ns});
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join(format!("asr-client-{}.jsonl", std::process::id())))
    {
        use std::io::Write;
        let _ = writeln!(file, "{record}");
    }
}

type WriteJob = (Frame, mpsc::SyncSender<Result<(), String>>);

pub struct AsrClient {
    child: Child,
    writer: Option<mpsc::SyncSender<WriteJob>>,
    responses: mpsc::Receiver<Result<Frame, String>>,
    diagnostics: Arc<Mutex<VecDeque<u8>>>,
    request_id: u64,
    session_id: u64,
    worker_epoch: u64,
    worker_process_id: u32,
    model_generation: u64,
    model_key: String,
    backend: String,
    failed: bool,
}

impl AsrClient {
    pub fn spawn(project_root: &Path, python: &Path) -> Result<Self, String> {
        Self::spawn_in_job(project_root, python, None)
    }

    /// Assign the suspended launcher before it can create the real interpreter.
    pub fn spawn_in_job(
        project_root: &Path,
        python: &Path,
        job: Option<&crate::supervisor::Job>,
    ) -> Result<Self, String> {
        Self::spawn_options(project_root, python, &[], job)
    }

    /// Explicit fixture mode, never selected by normal model/settings loading.
    pub fn spawn_fake(project_root: &Path, python: &Path, text: &str) -> Result<Self, String> {
        Self::spawn_options(project_root, python, &["--fake", "--fake-text", text], None)
    }

    fn spawn_options(
        project_root: &Path,
        python: &Path,
        options: &[&str],
        job: Option<&crate::supervisor::Job>,
    ) -> Result<Self, String> {
        let mut command = Command::new(python);
        command
            .args(["-B", "-u", "-m", "herro.asr_worker"])
            .args(options)
            .current_dir(project_root)
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let spawn_started = Instant::now();
        let mut child = match job {
            Some(job) => job.spawn(&mut command),
            None => command.spawn().map_err(|e| e.to_string()),
        }
        .map_err(|e| format!("start local inference worker {}: {e}", python.display()))?;
        startup_profile("worker_spawn", spawn_started);
        let mut stdin = child.stdin.take().ok_or("inference stdin was not piped")?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or("inference stdout was not piped")?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or("inference stderr was not piped")?;
        let (writer, writes) = mpsc::sync_channel::<WriteJob>(1);
        std::thread::Builder::new()
            .name("herro-asr-write".into())
            .spawn(move || {
                while let Ok((frame, ack)) = writes.recv() {
                    let result = protocol::write_frame(&mut stdin, &frame);
                    let failed = result.is_err();
                    let _ = ack.try_send(result);
                    if failed {
                        break;
                    }
                }
            })
            .map_err(|e| format!("start inference writer: {e}"))?;
        let (received, responses) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("herro-asr-read".into())
            .spawn(move || {
                loop {
                    let frame = match protocol::read_frame(&mut stdout) {
                        Ok(Some(frame)) => Ok(frame),
                        Ok(None) => Err("inference worker closed its output".to_owned()),
                        Err(e) => Err(e),
                    };
                    let failed = frame.is_err();
                    if received.try_send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|e| format!("start inference reader: {e}"))?;
        let diagnostics = Arc::new(Mutex::new(VecDeque::with_capacity(8192)));
        let tail = diagnostics.clone();
        std::thread::Builder::new()
            .name("herro-asr-diagnostics".into())
            .spawn(move || {
                let mut buffer = [0_u8; 1024];
                loop {
                    match stderr.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut tail) = tail.lock() {
                                for byte in &buffer[..n] {
                                    if tail.len() == 8192 {
                                        tail.pop_front();
                                    }
                                    tail.push_back(*byte);
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("start inference diagnostic drain: {e}"))?;
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let mut client = Self {
            child,
            writer: Some(writer),
            responses,
            diagnostics,
            request_id: 0,
            session_id: 0,
            worker_epoch: epoch,
            worker_process_id: 0,
            model_generation: 0,
            model_key: String::new(),
            backend: String::new(),
            failed: false,
        };
        let handshake_started = Instant::now();
        let response = client.exchange("Hello", json!({}), Vec::new(), Duration::from_secs(10))?;
        startup_profile("worker_handshake", handshake_started);
        if response["kind"] != "Hello"
            || !response["capabilities"]
                .as_array()
                .is_some_and(|caps| caps.iter().any(|cap| cap == "rust_chunking"))
        {
            client.abort();
            return Err("inference worker does not support the Rust chunking protocol".into());
        }
        client.worker_process_id = response["process_id"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0)
            .ok_or("inference worker did not report its process identity")?;
        Ok(client)
    }

    /// Compatibility helper. This cannot retroactively contain descendants;
    /// production inference must use `spawn_in_job` instead.
    pub fn assign_job(&self, job: &crate::supervisor::Job) -> Result<(), String> {
        job.assign(&self.child)
    }

    pub fn model_key(&self) -> &str {
        &self.model_key
    }
    pub fn backend(&self) -> &str {
        &self.backend
    }

    pub fn worker_process_id(&self) -> u32 {
        self.worker_process_id
    }

    pub fn diagnostics(&self) -> String {
        self.diagnostics
            .lock()
            .map(|tail| {
                String::from_utf8_lossy(&tail.iter().copied().collect::<Vec<_>>()).into_owned()
            })
            .unwrap_or_default()
    }

    pub fn load(&mut self, device: &str, model: &str, language: &str) -> Result<String, String> {
        let load_started = Instant::now();
        if !matches!(device, "cpu" | "gpu")
            || !matches!(model, "bark_pro" | "bark_pro_int8" | "whisper_turbo")
        {
            return Err("unknown speech model or device".into());
        }
        self.model_generation = self
            .model_generation
            .checked_add(1)
            .ok_or("model generation exhausted")?;
        self.model_key.clear();
        self.backend.clear();
        let response = self.exchange(
            "LoadModel",
            json!({"device":device,"model":model,"language":language}),
            Vec::new(),
            Duration::from_secs(600),
        )?;
        if response["kind"] != "ModelReady" || response["model"] != model {
            self.abort();
            return Err("inference worker loaded an unexpected speech model".into());
        }
        self.model_key = model.to_owned();
        self.backend = response["backend"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("inference worker did not report its backend")?
            .to_owned();
        startup_profile("model_ready_total", load_started);
        Ok(self.backend.clone())
    }

    pub fn transcribe(&mut self, audio: &[f32], sr: u32) -> Result<String, String> {
        if audio.is_empty() {
            return Ok(String::new());
        }
        if self.model_key.is_empty() {
            return Err("speech model is not loaded".into());
        }
        let audio = speech::resample(audio, sr)?;
        let chunks = speech::split_long(&audio, speech::SAMPLE_RATE)?;
        self.session_id = self
            .session_id
            .checked_add(1)
            .ok_or("recognition session exhausted")?;
        let mut texts = Vec::new();
        for range in chunks {
            let samples = &audio[range];
            if samples.len() < speech::SAMPLE_RATE as usize / 10 {
                continue;
            }
            let response = self.exchange("Recognize",json!({"model":self.model_key,"sample_rate":16000,"channels":1,"format":"f32le","sample_count":samples.len()}),protocol::encode_audio(samples)?,Duration::from_secs(60))?;
            if response["kind"] != "Transcript" || response["model"] != self.model_key {
                self.abort();
                return Err("inference worker returned an unexpected transcript response".into());
            }
            texts.push(
                response["text"]
                    .as_str()
                    .ok_or("inference transcript is not text")?
                    .to_owned(),
            );
        }
        Ok(speech::join_chunks(&texts))
    }

    fn exchange(
        &mut self,
        kind: &str,
        mut extra: Value,
        payload: Vec<u8>,
        timeout: Duration,
    ) -> Result<Value, String> {
        if self.failed {
            return Err("inference worker is unavailable; explicitly reload it".into());
        }
        self.request_id = self
            .request_id
            .checked_add(1)
            .ok_or("inference request exhausted")?;
        let request_id = self.request_id;
        let header = extra
            .as_object_mut()
            .ok_or("invalid internal inference request")?;
        header.insert("protocol".into(), json!(protocol::VERSION));
        header.insert("kind".into(), json!(kind));
        header.insert("request_id".into(), json!(request_id));
        header.insert("session_id".into(), json!(self.session_id));
        header.insert("worker_epoch".into(), json!(self.worker_epoch));
        header.insert("model_generation".into(), json!(self.model_generation));
        let expected = extra.clone();
        let (acknowledge, written) = mpsc::sync_channel(1);
        let began = Instant::now();
        let result = (|| {
            self.writer
                .as_ref()
                .ok_or("inference input is closed")?
                .try_send((
                    Frame {
                        header: extra,
                        payload,
                    },
                    acknowledge,
                ))
                .map_err(|e| format!("queue inference request: {e}"))?;
            written
                .recv_timeout(timeout)
                .map_err(|e| format!("inference request write timed out/disconnected: {e}"))??;
            let remaining = timeout
                .checked_sub(began.elapsed())
                .ok_or("inference request deadline expired")?;
            let response = self
                .responses
                .recv_timeout(remaining)
                .map_err(|e| format!("inference response timed out/disconnected: {e}"))??;
            if !response.payload.is_empty() {
                return Err("unexpected payload in inference response".into());
            }
            for key in [
                "request_id",
                "session_id",
                "worker_epoch",
                "model_generation",
            ] {
                if response.header[key] != expected[key] {
                    return Err(format!("inference response {key} mismatch"));
                }
            }
            Ok(response.header)
        })();
        match result {
            Ok(response) if response["kind"] == "Error" => Err(format!(
                "{}: {}",
                response["code"].as_str().unwrap_or("InferenceFailed"),
                response["message"]
                    .as_str()
                    .unwrap_or("local inference failed")
            )),
            Ok(response) => Ok(response),
            Err(error) => {
                self.abort();
                Err(error)
            }
        }
    }

    fn abort(&mut self) {
        self.failed = true;
        self.model_key.clear();
        self.backend.clear();
        self.writer.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn shutdown(&mut self) {
        if !self.failed && self.writer.is_some() {
            let _ = self.exchange("Shutdown", json!({}), Vec::new(), Duration::from_secs(2));
        }
        self.writer.take();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    self.failed = true;
                    return;
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    self.abort();
                    return;
                }
            }
        }
    }
}

impl Drop for AsrClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths() -> (std::path::PathBuf, std::path::PathBuf) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let python = root.join(".venv/Scripts/python.exe");
        (root, python)
    }
    #[test]
    fn fake_worker_round_trip_and_model_switch() {
        let (root, python) = paths();
        if !python.is_file() {
            return;
        }
        let mut client =
            AsrClient::spawn_fake(&root, &python, "Hello from the local worker.").unwrap();
        assert!(
            client
                .load("cpu", "bark_pro", "auto")
                .unwrap()
                .contains("Fake")
        );
        assert_eq!(client.model_key(), "bark_pro");
        assert_eq!(
            client.transcribe(&vec![0.1; 16_000], 16_000).unwrap(),
            "Hello from the local worker."
        );
        client.load("cpu", "whisper_turbo", "en").unwrap();
        assert_eq!(client.model_key(), "whisper_turbo");
        client.load("cpu", "bark_pro_int8", "auto").unwrap();
        assert_eq!(client.model_key(), "bark_pro_int8");
        client.shutdown();
    }
    #[test]
    fn obsolete_generation_and_worker_crash_fail_without_replay() {
        let (root, python) = paths();
        if !python.is_file() {
            return;
        }
        for flag in ["--fake-mismatch", "--fake-crash-on-recognize"] {
            let mut client =
                AsrClient::spawn_options(&root, &python, &["--fake", flag], None).unwrap();
            client.load("cpu", "bark_pro", "auto").unwrap();
            assert!(client.transcribe(&vec![0.1; 1600], 16_000).is_err());
            assert!(client.failed);
            assert!(client.transcribe(&vec![0.1; 1600], 16_000).is_err());
        }
    }

    #[test]
    fn deadline_terminates_a_hung_inference_without_replay() {
        let (root, python) = paths();
        if !python.is_file() {
            return;
        }
        let mut client = AsrClient::spawn_options(
            &root,
            &python,
            &["--fake", "--fake-delay-ms", "30000"],
            None,
        )
        .unwrap();
        client.load("cpu", "bark_pro", "auto").unwrap();
        let result=client.exchange("Recognize",json!({"model":"bark_pro","sample_rate":16000,"channels":1,"format":"f32le","sample_count":1600}),protocol::encode_audio(&vec![0.1;1600]).unwrap(),Duration::from_millis(50));
        assert!(result.is_err());
        assert!(client.failed);
        assert!(client.child.try_wait().unwrap().is_some());
    }

    #[test]
    fn deadline_covers_a_blocked_pipe_writer() {
        let (root, python) = paths();
        if !python.is_file() {
            return;
        }
        let mut client = AsrClient::spawn_options(
            &root,
            &python,
            &["--fake", "--fake-read-delay-ms", "30000"],
            None,
        )
        .unwrap();
        client.load("cpu", "bark_pro", "auto").unwrap();
        let started = Instant::now();
        let result=client.exchange("Recognize",json!({"model":"bark_pro","sample_rate":16000,"channels":1,"format":"f32le","sample_count":384000}),protocol::encode_audio(&vec![0.1;384000]).unwrap(),Duration::from_millis(50));
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(client.failed);
    }

    #[test]
    #[ignore = "explicit real local-model qualification, never a routine test"]
    fn real_bark_sample_round_trip() {
        let (root, python) = paths();
        let job = crate::supervisor::Job::new().unwrap();
        let mut client = AsrClient::spawn_in_job(&root, &python, Some(&job)).unwrap();
        let tick = Instant::now();
        let backend = client.load("cpu", "bark_pro", "auto").unwrap();
        let load_seconds = tick.elapsed().as_secs_f64();
        assert_eq!(client.model_key(), "bark_pro");
        assert!(backend.contains("CPU FP32"));
        let (samples, rate) = crate::audio::read_wav(&root.join("tools/sample.wav")).unwrap();
        let tick = Instant::now();
        let text = client.transcribe(&samples, rate).unwrap();
        let seconds = tick.elapsed().as_secs_f64();
        assert_eq!(
            text,
            "Hey, this is a quick test of Harrow, a local dictation app. It should transcribe what I say and paste it wherever my cursor is, without sending anything to the cloud."
        );
        eprintln!(
            "{}",
            json!({"model":client.model_key(),"backend":backend,"sample_seconds":samples.len() as f64/f64::from(rate),"load_seconds":load_seconds,"inference_seconds":seconds,"text":text})
        );
        client.shutdown();
    }

    #[test]
    #[ignore = "explicit real INT8 Bark qualification, never a routine test"]
    fn real_int8_bark_sample_round_trip() {
        let (root, python) = paths();
        let job = crate::supervisor::Job::new().unwrap();
        let mut client = AsrClient::spawn_in_job(&root, &python, Some(&job)).unwrap();
        let started = Instant::now();
        let backend = client.load("gpu", "bark_pro_int8", "auto").unwrap();
        assert_eq!(client.model_key(), "bark_pro_int8");
        assert!(backend.contains("CPU INT8"));
        let (samples, rate) = crate::audio::read_wav(&root.join("tools/sample.wav")).unwrap();
        let text = client.transcribe(&samples, rate).unwrap();
        assert!(text.contains("a local dictation app"));
        assert!(text.contains("without sending anything to the cloud"));
        eprintln!(
            "{}",
            json!({"backend":backend,"model":client.model_key(),"worker_pid":client.worker_process_id(),"load_and_inference_seconds":started.elapsed().as_secs_f64(),"text":text})
        );
        client.shutdown();
    }

    #[test]
    #[ignore = "explicit installed Whisper runtime qualification, never a routine test"]
    fn real_whisper_sample_round_trip() {
        let (root, python) = paths();
        assert!(
            root.join("models/whisper-turbo/onnx/encoder_model_int8.onnx")
                .is_file(),
            "install the optional model explicitly before running this qualification"
        );
        assert!(
            root.join("models/whisper-turbo/onnx/decoder_model_merged_int8.onnx")
                .is_file()
        );
        let job = crate::supervisor::Job::new().unwrap();
        let mut client = AsrClient::spawn_in_job(&root, &python, Some(&job)).unwrap();
        let (samples, rate) = crate::audio::read_wav(&root.join("tools/sample.wav")).unwrap();
        let mut results = Vec::new();
        for language in ["en", "auto"] {
            let tick = Instant::now();
            let backend = client.load("cpu", "whisper_turbo", language).unwrap();
            let load_seconds = tick.elapsed().as_secs_f64();
            assert_eq!(client.model_key(), "whisper_turbo");
            assert!(backend.contains("Whisper Turbo / CPU int8"));
            let tick = Instant::now();
            let text = client.transcribe(&samples, rate).unwrap();
            let inference_seconds = tick.elapsed().as_secs_f64();
            assert!(
                !text.trim().is_empty(),
                "installed Whisper must return a nonempty transcript"
            );
            results.push(
                json!({"model":client.model_key(),"backend":backend,"language":language,
                "sample_seconds":samples.len() as f64/f64::from(rate),"load_seconds":load_seconds,
                "inference_seconds":inference_seconds,"text":text}),
            );
        }
        eprintln!(
            "{}",
            json!({"qualification":"installed optional Whisper local runtime smoke","results":results})
        );
        client.shutdown();
    }

    #[test]
    #[cfg(windows)]
    fn suspended_spawn_contains_actual_venv_interpreter_before_handshake() {
        let (root, python) = paths();
        if !python.is_file() {
            return;
        }
        let job = crate::supervisor::Job::new().unwrap();
        let mut client = AsrClient::spawn_options(&root, &python, &["--fake"], Some(&job)).unwrap();
        let interpreter_id = client.worker_process_id();
        assert_ne!(
            interpreter_id,
            client.child.id(),
            "qualification expects the installed Windows venv launcher and its interpreter child"
        );
        assert!(job.contains(&client.child).unwrap());
        assert!(
            job.contains_pid(interpreter_id).unwrap(),
            "the actual base Python child must already be a member, not only its launcher"
        );
        client.load("cpu", "bark_pro", "auto").unwrap();
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(3);
        while client.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(client.child.try_wait().unwrap().is_some());
        client.shutdown();
    }
}
