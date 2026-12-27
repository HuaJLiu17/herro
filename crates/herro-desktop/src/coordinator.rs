//! One owner for application state. Native callbacks and children submit events.
use crate::windows::{clipboard::ClipboardService, mute::AudioMuter, target::Targeter};
use crate::{asr::AsrClient, audio, settings, store::Store, supervisor::Job};
use herro_core::{app_context, context, learning, session::Gate, speech, writing};
use serde_json::{Value, json};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::{HashSet, VecDeque},
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

pub use crate::ipc::{Output, send};
type TargetSlot = Arc<(Mutex<Option<(Value, Value)>>, std::sync::Condvar)>;
pub enum Event {
    Request(Value),
    Disconnected,
    Hook(u32, Value),
    HookGone(u32),
    Model(u64, Result<String, String>),
    Recognized(Box<Work>, Result<String, String>, f64),
    Target(u64, Value, Value),
    AccuracyProgress(String),
    AccuracyDone(Value, Result<Value, String>),
    Armed(Arm, Result<Value, String>),
    Watched(u64, Result<Value, String>),
    Prepared(Box<PreparedDelivery>),
    Committed(Box<CommittedDelivery>),
}
#[derive(Clone)]
pub struct Work {
    id: u64,
    generation: u64,
    queued: Instant,
    audio: Vec<f32>,
    sr: u32,
    settings: Value,
    target: Value,
    context: Value,
    app: String,
    seconds: f64,
    target_slot: TargetSlot,
    target_complete: bool,
    start_window: u64,
    stop_window: u64,
    stop_context: Value,
    /// Dictionary words, for the Apple model that can be told names.
    #[cfg(target_os = "macos")]
    words: Vec<String>,
}
enum RecognitionJob {
    Load(u64, Value),
    Transcribe(Box<Work>),
    Shutdown,
}
struct Capture {
    id: u64,
    settings: Value,
    target: Value,
    context: Value,
    app: String,
    target_slot: TargetSlot,
    start_window: u64,
    point: Option<(i32, i32)>,
    target_started: bool,
    cancel: Arc<AtomicBool>,
}
#[derive(Clone)]
struct Delivery {
    id: u64,
    generation: u64,
    raw: String,
    text: String,
    target: Value,
    scope: String,
    queued: Instant,
    stop_window: u64,
    stop_context: Value,
}
pub struct PreparedDelivery {
    delivery: Delivery,
    cancel: Arc<AtomicBool>,
    result: Result<crate::delivery::Prepared, String>,
}
pub struct CommittedDelivery {
    delivery: Delivery,
    cancel: Arc<AtomicBool>,
    text: String,
    result: Result<Value, String>,
}
struct LastPaste {
    text: String,
    original: String,
    context: Value,
}
struct Watch {
    snapshot: Value,
    region: learning::CorrectionRegion,
    started: Instant,
    edited: String,
    changed: Instant,
}
struct Offer {
    id: u64,
    old: String,
    new: String,
    scope: String,
    countdown: learning::Countdown,
}
pub struct Arm {
    id: u64,
    text: String,
    original: String,
    scope: String,
    due: Instant,
}

pub struct App {
    pub profile: PathBuf,
    pub project: PathBuf,
    pub python: PathBuf,
    settings: Value,
    store: Store,
    gate: Gate,
    output: Output,
    events: SyncSender<Event>,
    recognizer: Option<SyncSender<RecognitionJob>>,
    recognition_jobs: usize,
    recorder: Option<audio::Recorder>,
    targeter: Option<Arc<Targeter>>,
    clipboard: Option<Arc<ClipboardService>>,
    muter: Option<AudioMuter>,
    hooks: Option<Child>,
    hook_input: Option<Output>,
    hook_held: bool,
    restore_held: bool,
    capture: Option<Capture>,
    pending: VecDeque<Delivery>,
    last_paste: Option<LastPaste>,
    arm: Option<Arm>,
    watch: Option<Watch>,
    offer: Option<Offer>,
    offer_serial: u64,
    last_watch: Instant,
    last_level: Instant,
    last_ui: Instant,
    ui_heartbeat_seen: bool,
    #[cfg(target_os = "macos")]
    last_tick: Instant,
    recording_feedback: Option<Instant>,
    feedback_shown: bool,
    locked: bool,
    accuracy: Option<crate::accuracy::Accuracy>,
    engine_status: String,
    pub quitting: bool,
    pub rpc: bool,
    job: Option<Arc<Job>>,
    hook_restart: Option<Instant>,
    clock_origin: Instant,
    discarded: HashSet<u64>,
    pending_restore: Option<Instant>,
    accuracy_busy: bool,
    load_pending: bool,
    hook_budget: herro_core::hook_lifecycle::RestartBudget,
    hook_log: Option<Output>,
    shutdown_done: bool,
    watch_epoch: u64,
    watch_request: Option<u64>,
    insertion: Option<(u64, Arc<AtomicBool>)>,
    capture_cancel: Option<Arc<AtomicBool>>,
}

pub fn read_messages(
    input: impl std::io::Read + Send + 'static,
    tx: SyncSender<Event>,
    hook: Option<u32>,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(input);
        'connection: loop {
            let mut line = Vec::new();
            // Bound a child request before allocating an arbitrarily large line.
            loop {
                let available = match reader.fill_buf() {
                    Ok(v) => v,
                    Err(_) => break 'connection,
                };
                if available.is_empty() {
                    break;
                }
                let n = available
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(available.len(), |p| p + 1);
                if line.len().saturating_add(n) > 32 * 1024 * 1024 {
                    break 'connection;
                }
                let finished = available[n - 1] == b'\n';
                line.extend_from_slice(&available[..n]);
                reader.consume(n);
                if finished {
                    break;
                }
            }
            if line.is_empty() {
                break;
            }
            match serde_json::from_slice(&line) {
                Ok(value) => {
                    if tx
                        .send(if let Some(pid) = hook {
                            Event::Hook(pid, value)
                        } else {
                            Event::Request(value)
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(if let Some(pid) = hook {
            Event::HookGone(pid)
        } else {
            Event::Disconnected
        });
    });
}
fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn bool_setting(v: &Value, k: &str) -> bool {
    v[k].as_bool().unwrap_or(false)
}
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
fn floats(v: &Value) -> Result<Vec<f32>, String> {
    v.as_array()
        .ok_or("audio must be an array")?
        .iter()
        .map(|x| {
            let f = x.as_f64().ok_or("audio sample must be numeric")? as f32;
            if f.is_finite() {
                Ok(f)
            } else {
                Err("audio sample must be finite".into())
            }
        })
        .collect()
}

impl App {
    pub fn new(
        profile: PathBuf,
        project: PathBuf,
        python: PathBuf,
        output: Output,
        events: SyncSender<Event>,
        rpc: bool,
        job: Option<Arc<Job>>,
    ) -> Result<Self, String> {
        let settings = settings::load(&profile)?;
        let store = Store::open(&profile.join("herro.db"))?;
        let now = Instant::now();
        Ok(Self {
            profile,
            project,
            python,
            settings,
            store,
            gate: Gate::new(),
            output,
            events,
            recognizer: None,
            recognition_jobs: 0,
            recorder: None,
            targeter: None,
            clipboard: None,
            muter: None,
            hooks: None,
            hook_input: None,
            hook_held: false,
            restore_held: false,
            capture: None,
            pending: VecDeque::new(),
            last_paste: None,
            arm: None,
            watch: None,
            offer: None,
            offer_serial: 0,
            last_watch: now,
            last_level: now,
            last_ui: now,
            ui_heartbeat_seen: false,
            #[cfg(target_os = "macos")]
            last_tick: now,
            recording_feedback: None,
            feedback_shown: false,
            locked: false,
            accuracy: None,
            engine_status: "Not loaded".into(),
            quitting: false,
            rpc,
            job,
            hook_restart: None,
            clock_origin: now,
            discarded: HashSet::new(),
            pending_restore: None,
            accuracy_busy: false,
            load_pending: false,
            hook_budget: herro_core::hook_lifecycle::RestartBudget::new(),
            hook_log: None,
            shutdown_done: false,
            watch_epoch: 0,
            watch_request: None,
            insertion: None,
            capture_cancel: None,
        })
    }
    fn event(&self, name: &str, data: Value) {
        let _ = send(&self.output, &json!({"event": name, "data": data}));
    }
    fn error(&self, message: impl AsRef<str>) {
        if !self.rpc {
            let _ = crate::diagnostics::record(
                &self.profile,
                "operation_failed",
                json!({"session":self.gate.current_session(),"generation":self.gate.model_generation(),"reason":message.as_ref()}),
            );
        }
        if !self.rpc && bool_setting(&self.settings, "sounds") {
            audio::play("error");
        }
        self.event("error", json!(message.as_ref()));
    }
    pub fn start_runtime(&mut self) -> Result<(), String> {
        self.hook_log = Some(crate::ipc::new_output(Box::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.profile.join("hotkey-host.log"))
                .map_err(|e| format!("Open shortcut diagnostics: {e}"))?,
        )));
        self.recorder = Some(audio::Recorder::new());
        self.recorder.as_mut().unwrap().set_warm_seconds(
            if bool_setting(&self.settings, "keep_mic_warm") {
                60.0
            } else {
                0.0
            },
        );
        self.targeter = Some(Arc::new(Targeter::new()?));
        self.clipboard = Some(Arc::new(ClipboardService::new()?));
        self.muter = Some(AudioMuter::new(&self.profile)?);
        self.accuracy = Some(crate::accuracy::Accuracy::new(
            &self.profile,
            &self.project,
            &self.python,
        )?);
        self.start_hook()?;
        let (job_tx, job_rx) = mpsc::sync_channel(2);
        let events = self.events.clone();
        let project = self.project.clone();
        let python = self.python.clone();
        let job = self.job.clone();
        thread::spawn(move || recognition_worker(project, python, events, job_rx, job));
        self.recognizer = Some(job_tx);
        self.load_model()?;
        self.publish_state();
        Ok(())
    }
    fn publish_state(&self) {
        self.event(
            "state",
            json!({"settings":self.settings,"engine_status":self.engine_status,
            "recording":self.gate.capturing(),"paused":self.gate.paused(),"profile":self.profile}),
        );
    }
    fn start_hook(&mut self) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // On a Mac the helper is this same program, so macOS sees one app and
        // the user grants permission once.
        #[cfg(target_os = "macos")]
        let mut command = Command::new(exe);
        #[cfg(target_os = "macos")]
        command.arg("--keys");
        #[cfg(not(target_os = "macos"))]
        let mut command = Command::new(exe.with_file_name("herro-hook.exe"));
        command.args([
            "--hotkey",
            string(&self.settings, "hotkey"),
            "--restore",
            string(&self.settings["quick_shortcuts"], "restore"),
            "--parent",
            &std::process::id().to_string(),
        ]);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = if let Some(job) = &self.job {
            job.spawn(&mut command)?
        } else {
            command
                .spawn()
                .map_err(|e| format!("start input helper: {e}"))?
        };
        self.hook_input = Some(crate::ipc::new_output(Box::new(
            child.stdin.take().ok_or("hook input pipe missing")?,
        )));
        read_messages(
            child.stdout.take().ok_or("hook output pipe missing")?,
            self.events.clone(),
            Some(child.id()),
        );
        self.hooks = Some(child);
        self.hook_restart = None;
        self.hook_send(
            json!({"cmd":"enabled","value":self.ui_heartbeat_seen && !self.gate.paused()}),
        )?;
        Ok(())
    }
    fn hook_send(&self, message: Value) -> Result<(), String> {
        let input = self.hook_input.as_ref().ok_or("input helper unavailable")?;
        send(input, &message)
    }
    fn load_model(&mut self) -> Result<(), String> {
        self.engine_status = "Loading speech model…".into();
        self.event("engine", json!(self.engine_status));
        match self
            .recognizer
            .as_ref()
            .ok_or("recognizer not started")?
            .try_send(RecognitionJob::Load(
                self.gate.model_generation(),
                self.settings.clone(),
            )) {
            Ok(()) => {
                self.load_pending = false;
                Ok(())
            }
            Err(mpsc::TrySendError::Full(_)) => {
                self.load_pending = true;
                Ok(())
            }
            Err(mpsc::TrySendError::Disconnected(_)) => Err("recognition worker stopped".into()),
        }
    }
    pub fn request(&mut self, request: Value) {
        let id = request["id"].clone();
        let op = string(&request, "op").to_owned();
        let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
        if op == "accuracy.compare" {
            if self.accuracy_busy
                || self.gate.capturing()
                || self.recognition_jobs > 0
                || self.accuracy.as_ref().is_some_and(|a| a.is_recording())
            {
                self.reply(
                    id,
                    Err("Finish recording and the current comparison first".into()),
                );
                return;
            }
            let result = self
                .accuracy
                .as_mut()
                .ok_or_else(|| "accuracy requires desktop mode".to_owned())
                .and_then(|a| a.prepare_comparison(&args, &self.settings, &self.store));
            match result {
                Ok(mut job) => {
                    if let Some(process_job) = &self.job {
                        job.assign_job(process_job.clone());
                    }
                    self.accuracy_busy = true;
                    let events = self.events.clone();
                    thread::spawn(move || {
                        let e = events.clone();
                        let result = job.run(move |p| {
                            let _ = e.send(Event::AccuracyProgress(p));
                        });
                        let _ = events.send(Event::AccuracyDone(id, result));
                    });
                }
                Err(e) => self.reply(id, Err(e)),
            }
            return;
        }
        let result = self.dispatch(&op, &args);
        if request.get("id").is_some() {
            self.reply(id, result);
        }
    }
    fn reply(&self, id: Value, result: Result<Value, String>) {
        let response = match result {
            Ok(result) => json!({"id":id,"ok":true,"result":result}),
            Err(error) => json!({"id":id,"ok":false,"error":error}),
        };
        let _ = send(&self.output, &response);
    }
    pub fn dispatch(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        if let Some(method) = op.strip_prefix("store.") {
            return self.store.dispatch(method, args);
        }
        if let Some(method) = op.strip_prefix("accuracy.") {
            if method == "record_start"
                && (self.gate.capturing() || self.recognition_jobs > 0 || self.accuracy_busy)
            {
                return Err("Finish the current dictation or comparison first".into());
            }
            return self
                .accuracy
                .as_mut()
                .ok_or("accuracy requires desktop mode")?
                .dispatch(method, args, &self.settings, &self.store);
        }
        match op {
            "ping" => Ok(
                json!({"runtime":"rust","version":env!("CARGO_PKG_VERSION"),"profile":self.profile}),
            ),
            "settings.get" => Ok(self.settings.clone()),
            "settings.update" => {
                let old = self.settings.clone();
                let changes = args.get("changes").unwrap_or(args);
                self.settings = settings::update(&self.profile, &old, changes)?;
                if !self.rpc {
                    if !bool_setting(&self.settings, "auto_paste") {
                        self.revoke_insertion();
                    }
                    if self.settings["hotkey"] != old["hotkey"] {
                        self.hook_send(json!({"cmd":"set","hotkey":self.settings["hotkey"]}))?;
                    }
                    if self.settings["quick_shortcuts"] != old["quick_shortcuts"] {
                        self.hook_send(json!({"cmd":"restore","hotkey":self.settings["quick_shortcuts"]["restore"]}))?;
                    }
                    if self.settings["speech_model"] != old["speech_model"]
                        || self.settings["speech_language"] != old["speech_language"]
                        || self.settings["device"] != old["device"]
                    {
                        if self.gate.capturing() {
                            self.cancel();
                        }
                        self.gate.try_model_changed()?;
                        self.cancel_pending();
                        self.load_model()?;
                    }
                    if let Some(recorder) = self.recorder.as_mut() {
                        recorder.set_warm_seconds(
                            if bool_setting(&self.settings, "keep_mic_warm") {
                                60.0
                            } else {
                                0.0
                            },
                        );
                        if self.settings["microphone"] != old["microphone"] {
                            recorder.close();
                        }
                    }
                    if !bool_setting(&self.settings, "learn_corrections") {
                        self.watch = None;
                        self.cancel_offer();
                    }
                    if self.settings["launch_at_login"] != old["launch_at_login"] {
                        crate::supervisor::set_launch_at_login(
                            &std::env::current_exe().map_err(|e| e.to_string())?,
                            &self.profile,
                            &self.project,
                            bool_setting(&self.settings, "launch_at_login"),
                        )?;
                    }
                }
                self.publish_state();
                Ok(self.settings.clone())
            }
            "text.clean" => Ok(json!(herro_core::cleanup::clean(
                string(args, "text"),
                &args["entries"],
                args["remove_fillers"].as_bool().unwrap_or(true),
                args["speech"].as_f64()
            ))),
            "text.process" => writing::process(
                string(args, "raw"),
                &args["settings"],
                &args["entries"],
                &args["snippets"],
                &args["context"],
                args["speech"].as_f64(),
            ),
            "text.fit" => Ok(json!(context::fit(
                string(args, "text"),
                args.get("context").filter(|x| !x.is_null()),
                args["trailing_space"].as_bool().unwrap_or(true),
                &strings(&args["keep"]),
                &strings(&args["ordinary"])
            ))),
            "text.classify" => {
                let (site, category) = app_context::classify(
                    string(args, "app"),
                    string(args, "title"),
                    string(args, "address"),
                );
                Ok(json!([site, category]))
            }
            "text.correction_pair" => Ok(json!(learning::correction_pair(
                string(args, "before"),
                string(args, "after")
            ))),
            "text.error_rate" => Ok(json!(herro_core::accuracy::error_rate(
                string(args, "reference"),
                string(args, "hypothesis")
            ))),
            "speech.join_chunks" => Ok(json!(speech::join_chunks(&strings(&args["parts"])))),
            "speech.resample" => Ok(json!(speech::resample(
                &floats(&args["audio"])?,
                args["sr"].as_u64().unwrap_or(16000) as u32
            )?)),
            "speech.split_long" => Ok(json!(
                speech::split_long(
                    &floats(&args["audio"])?,
                    args["sr"].as_u64().unwrap_or(16000) as u32
                )?
                .iter()
                .map(|r| r.len())
                .collect::<Vec<_>>()
            )),
            "speech.speech_seconds" => Ok(json!(speech::speech_seconds(
                &floats(&args["audio"])?,
                args["sr"].as_u64().unwrap_or(16000) as u32
            ))),
            "audio.input_devices" => Ok(json!(audio::input_devices()?)),
            "app.heartbeat" | "ui.heartbeat" => {
                self.last_ui = Instant::now();
                if !self.ui_heartbeat_seen {
                    self.ui_heartbeat_seen = true;
                    if self.hook_input.is_some() {
                        self.hook_send(json!({"cmd":"enabled","value":!self.gate.paused()}))?;
                    }
                    if !self.rpc {
                        let _ = crate::diagnostics::record(
                            &self.profile,
                            "interface_ready",
                            json!({"paused":self.gate.paused()}),
                        );
                    }
                }
                Ok(Value::Null)
            }
            "app.pause" => {
                let paused = args["paused"]
                    .as_bool()
                    .or_else(|| args["value"].as_bool())
                    .unwrap_or(false);
                self.pause(paused);
                Ok(json!(paused))
            }
            "app.quit" => {
                self.quitting = true;
                Ok(Value::Null)
            }
            "app.show" => {
                self.event("show", Value::Null);
                Ok(Value::Null)
            }
            "dictation.start" => {
                self.begin()?;
                Ok(Value::Null)
            }
            "dictation.stop" => {
                self.stop()?;
                Ok(Value::Null)
            }
            "dictation.cancel" => {
                self.cancel();
                Ok(Value::Null)
            }
            "hook.capture" => {
                self.hook_send(json!({"cmd":"capture"}))?;
                Ok(Value::Null)
            }
            "hook.cancel_capture" => {
                self.hook_send(json!({"cmd":"cancel_capture"}))?;
                Ok(Value::Null)
            }
            "hook.enabled" => {
                self.hook_send(json!({"cmd":"enabled","target":args["action"],"value":args["enabled"].as_bool().or_else(||args["value"].as_bool()).unwrap_or(true)}))?;
                Ok(Value::Null)
            }
            "hook.validate_capture" => {
                let keys = args["keys"]
                    .as_array()
                    .ok_or("keys must be an array")?
                    .iter()
                    .map(|v| {
                        v.as_u64()
                            .filter(|v| *v < 255)
                            .map(|v| v as u16)
                            .ok_or("invalid key code")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let (hotkey, error) = herro_core::hotkey::Hotkey::from_capture(&keys);
                Ok(json!({"spec":hotkey.map(|h|h.to_string()),"error":error}))
            }
            "hook.reset" => {
                self.hook_send(json!({"cmd":"reset"}))?;
                Ok(Value::Null)
            }
            "windows.ordinary_words" => self
                .targeter
                .as_ref()
                .ok_or("desktop adapter unavailable")?
                .dispatch("ordinary_words", args),
            "windows.identity" => self
                .targeter
                .as_ref()
                .ok_or("desktop adapter unavailable")?
                .dispatch("identity", args),
            "windows.resolve" => self
                .targeter
                .as_ref()
                .ok_or("desktop adapter unavailable")?
                .dispatch("resolve", args),
            "windows.writing_context" => self
                .targeter
                .as_ref()
                .ok_or("desktop adapter unavailable")?
                .dispatch("writing_context", args),
            "app.diagnostics" => Ok(
                json!({"last_paste":self.last_paste.is_some(),"arm":self.arm.is_some(),"watch":self.watch.is_some(),"pending_restore":self.pending_restore.is_some(),"capture":self.gate.capturing(),"recognition_jobs":self.recognition_jobs,"pending_deliveries":self.pending.len(),"hook_pid":self.hooks.as_ref().map(Child::id),"engine_status":self.engine_status,"dpi_awareness":crate::windows::dpi_awareness(),"ui_ready":self.ui_heartbeat_seen,"paused":self.gate.paused()}),
            ),
            "restore" | "dictation.restore" => {
                self.pending_restore = Some(Instant::now());
                Ok(Value::Null)
            }
            "learning.propose" => {
                self.propose(
                    string(args, "old"),
                    string(args, "new"),
                    args["scope"].as_str().unwrap_or("global"),
                )?;
                Ok(Value::Null)
            }
            "learning.heartbeat" => {
                self.offer_heartbeat(args);
                Ok(Value::Null)
            }
            "learning.accept" => {
                self.finish_offer(args, "accept")?;
                Ok(Value::Null)
            }
            "learning.deny" => {
                self.finish_offer(args, "deny")?;
                Ok(Value::Null)
            }
            "learning.cancel" => {
                self.cancel_offer();
                Ok(Value::Null)
            }
            _ => Err(format!("unknown application operation: {op}")),
        }
    }
    fn begin(&mut self) -> Result<(), String> {
        if self.rpc {
            return Err("capture is disabled in RPC mode".into());
        }
        if !self.ui_heartbeat_seen {
            return Err("The interface is still starting; try again when Herro is ready".into());
        }
        if self.accuracy_busy || self.accuracy.as_ref().is_some_and(|a| a.is_recording()) {
            return Err("Finish the Accuracy operation before dictating".into());
        }
        if self.recognition_jobs >= 2 {
            return Err("Finish the waiting dictation before starting another".into());
        }
        let id = self.gate.begin()?;
        if let Some(cancel) = self.capture_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        let capture_cancel = Arc::new(AtomicBool::new(false));
        self.capture_cancel = Some(capture_cancel.clone());
        self.revoke_insertion();
        self.cancel_pending();
        self.watch = None;
        self.arm = None;
        let recorder = self.recorder.as_mut().ok_or("microphone not initialized")?;
        if let Err(e) = recorder.start(string(&self.settings, "microphone")) {
            self.gate.cancel();
            return Err(e);
        }
        let target_slot: TargetSlot = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
        self.capture = Some(Capture {
            id,
            settings: self.settings.clone(),
            target: Value::Null,
            context: json!({}),
            app: crate::windows::target::foreground_app(),
            target_slot: target_slot.clone(),
            start_window: crate::windows::foreground_hwnd(),
            point: crate::windows::target::cursor_pos().ok(),
            target_started: false,
            cancel: capture_cancel,
        });
        self.recording_feedback = Some(Instant::now());
        self.feedback_shown = false;
        self.locked = false;
        self.event(
            "recording",
            json!({"active":true,"level":0,"locked":false,"session":id}),
        );
        Ok(())
    }
    fn start_targeting(&mut self) {
        let Some(capture) = self.capture.as_mut() else {
            return;
        };
        if capture.target_started || capture.cancel.load(Ordering::Acquire) {
            return;
        }
        capture.target_started = true;
        let id = capture.id;
        let point = capture.point;
        let target_slot = capture.target_slot.clone();
        let cancel = capture.cancel.clone();
        if let Some(targeter) = self.targeter.clone() {
            let events = self.events.clone();
            let smart = bool_setting(&capture.settings, "smart_target");
            let read = bool_setting(&capture.settings, "ai_context");
            let richer = read && bool_setting(&capture.settings, "richer_context");
            thread::spawn(move || {
                let target_result = if smart {
                    point
                        .ok_or_else(|| "Pointer location is unavailable".to_owned())
                        .and_then(|(x, y)| {
                            targeter.dispatch_with_cancel(
                                "resolve",
                                &json!({"x":x,"y":y}),
                                cancel.clone(),
                            )
                        })
                } else {
                    Ok(Value::Null)
                };
                let Ok(target) = target_result else {
                    return;
                };
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let ctx = if read {
                    targeter
                        .dispatch_with_cancel(
                            "writing_context",
                            &json!({"target":target,"richer":richer}),
                            cancel.clone(),
                        )
                        .unwrap_or_else(|_| json!({}))
                } else {
                    targeter
                        .dispatch_with_cancel("identity", &json!({}), cancel.clone())
                        .unwrap_or_else(|_| json!({}))
                };
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(mut slot) = target_slot.0.lock() {
                    *slot = Some((target.clone(), ctx.clone()));
                    target_slot.1.notify_all();
                }
                let _ = events.send(Event::Target(id, target, ctx));
            });
        }
    }
    fn stop(&mut self) -> Result<(), String> {
        self.start_targeting();
        let Some(id) = self.gate.stop() else {
            return Ok(());
        };
        let Some(capture) = self.capture.take() else {
            return Ok(());
        };
        let stop_window = crate::windows::foreground_hwnd();
        self.recording_feedback = None;
        self.event("recording", json!({"active":false,"level":0}));
        self.restore_mute();
        let (clip, sr) = self
            .recorder
            .as_mut()
            .ok_or("microphone unavailable")?
            .stop()?;
        let seconds = clip.len() as f64 / f64::from(sr);
        let peak = self.recorder.as_ref().map(|r| r.peak()).unwrap_or(0.0);
        if self.feedback_shown && bool_setting(&self.settings, "sounds") {
            audio::play("stop");
        }
        if seconds < 0.3 {
            return Ok(());
        }
        if peak < 0.004 {
            return Err("No sound from the microphone".into());
        }
        let stop_context=self.targeter.as_ref().and_then(|targeter|targeter.dispatch(if bool_setting(&capture.settings,"ai_context"){"writing_context"}else{"identity"},&json!({"richer":bool_setting(&capture.settings,"ai_context")&&bool_setting(&capture.settings,"richer_context")})).ok()).unwrap_or_else(||json!({}));
        let work = Work {
            id,
            generation: self.gate.model_generation(),
            queued: Instant::now(),
            audio: clip,
            sr,
            settings: capture.settings,
            target: capture.target,
            context: capture.context,
            app: capture.app,
            seconds,
            target_slot: capture.target_slot,
            target_complete: false,
            start_window: capture.start_window,
            stop_window,
            #[cfg(target_os = "macos")]
            words: self
                .store
                .dispatch(
                    "dictionary_for",
                    &json!({"scope":app_context::vocabulary_scope(&stop_context)}),
                )
                .ok()
                .and_then(|entries| {
                    let words = entries.as_array()?.iter();
                    Some(
                        words
                            .map(|entry| string(entry, "word").to_owned())
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            stop_context,
        };
        self.recognizer
            .as_ref()
            .ok_or("recognizer unavailable")?
            .try_send(RecognitionJob::Transcribe(Box::new(work)))
            .map_err(|_| "recognition queue is full")?;
        self.recognition_jobs += 1;
        self.event("working", json!(true));
        Ok(())
    }
    fn cancel(&mut self) {
        self.cancel_silent();
        self.event("message", json!("Cancelled"));
    }
    fn cancel_silent(&mut self) {
        if let Some(cancel) = self.capture_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.revoke_insertion();
        if let Some(id) = self.gate.cancel()
            && self.recognition_jobs > 0
        {
            self.discarded.insert(id);
        }
        self.capture = None;
        self.watch = None;
        self.arm = None;
        self.recording_feedback = None;
        self.pending_restore = None;
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.cancel();
        }
        self.restore_mute();
        self.cancel_pending();
        self.event("recording", json!({"active":false}));
    }
    fn pause(&mut self, paused: bool) {
        if paused {
            self.cancel();
            self.cancel_offer();
        } else if self.ui_heartbeat_seen {
            // An explicit Resume is itself a responsive UI command. Give its
            // next timer heartbeat the usual interval after a long pause.
            self.last_ui = Instant::now();
        }
        self.gate.set_paused(paused);
        let _ = self.hook_send(json!({"cmd":"enabled","value":self.ui_heartbeat_seen && !paused}));
        self.publish_state();
    }
    fn restore_mute(&self) {
        if let Some(muter) = &self.muter {
            let _ = muter.restore_now();
        }
    }
    fn cancel_pending(&mut self) {
        while let Some(p) = self.pending.pop_front() {
            self.review(
                &p.raw,
                &p.text,
                "New activity kept this dictation for review",
                &p.scope,
            );
        }
    }
    fn review(&self, raw: &str, text: &str, message: &str, scope: &str) {
        self.event("review",json!({"raw":raw,"source":raw,"text":text,"result":text,"message":message,"scope":scope}));
    }
    fn recognized(&mut self, work: Work, result: Result<String, String>, latency: f64) {
        self.recognition_jobs = self.recognition_jobs.saturating_sub(1);
        self.event("working", json!(false));
        if self.discarded.remove(&work.id) {
            return;
        }
        let raw = match result {
            Ok(raw) => raw,
            Err(e) => {
                self.error(e);
                let _ = self.load_model();
                return;
            }
        };
        if work.generation != self.gate.model_generation() {
            return;
        }
        if raw.trim().is_empty() {
            self.event("message", json!("Didn't catch that"));
            return;
        }
        let scope = app_context::vocabulary_scope(&work.context);
        let entries = self
            .store
            .dispatch("dictionary_for", &json!({"scope":scope}))
            .unwrap_or_else(|_| json!([]));
        let snippets = self
            .store
            .dispatch("snippets", &json!({}))
            .unwrap_or_else(|_| json!([]));
        let speech = speech::speech_seconds(&work.audio, work.sr);
        let result = match writing::process(
            &raw,
            &work.settings,
            &entries,
            &snippets,
            &work.context,
            Some(speech),
        ) {
            Ok(r) => r,
            Err(e) => {
                self.review(&raw, &raw, &e, &scope);
                return;
            }
        };
        let text = string(&result, "text").to_owned();
        if let Err(e)=self.store.dispatch("add_history",&json!({"raw":raw,"text":text,"duration":work.seconds,"latency":latency,"app":work.app,"speech":speech})){self.error(format!("History could not be saved; dictation remains available: {e}"));}
        self.event("history_changed", Value::Null);
        if work.target_complete
            && bool_setting(&work.settings, "auto_paste")
            && bool_setting(&self.settings, "auto_paste")
            && work.queued.elapsed() < Duration::from_secs(30)
            && self.gate.may_deliver(work.id, work.generation)
        {
            self.pending.push_back(Delivery {
                id: work.id,
                generation: work.generation,
                raw,
                text,
                target: work.target,
                scope,
                queued: Instant::now(),
                stop_window: work.stop_window,
                stop_context: work.stop_context,
            });
        } else {
            self.review(&raw, &text, "Dictation ready for review", &scope);
        }
    }
    fn revoke_insertion(&mut self) {
        if let Some((_, cancel)) = self.insertion.take() {
            cancel.store(true, Ordering::Release);
        }
    }
    fn finish_insertion(&mut self, cancel: &Arc<AtomicBool>) {
        if self
            .insertion
            .as_ref()
            .is_some_and(|(_, current)| Arc::ptr_eq(current, cancel))
        {
            self.insertion = None;
        }
    }
    fn launch_delivery(&mut self, delivery: Delivery) -> Result<(), String> {
        if !self.gate.may_deliver(delivery.id, delivery.generation)
            || !bool_setting(&self.settings, "auto_paste")
        {
            self.review(
                &delivery.raw,
                &delivery.text,
                "Destination changed; review before pasting",
                &delivery.scope,
            );
            return Ok(());
        }
        let targeter = self.targeter.clone().ok_or("targeting unavailable")?;
        let clipboard = self.clipboard.clone().ok_or("clipboard unavailable")?;
        let entries = self.store.dispatch("dictionary", &json!({}))?;
        let keep = entries
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                string(entry, "word")
                    .split_whitespace()
                    .next()
                    .map(str::to_owned)
            })
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        self.revoke_insertion();
        self.insertion = Some((delivery.id, cancel.clone()));
        let input = crate::delivery::Input {
            text: delivery.text.clone(),
            target: delivery.target.clone(),
            stop_window: delivery.stop_window,
            stop_context: delivery.stop_context.clone(),
            keep,
            trailing: bool_setting(&self.settings, "trailing_space"),
            match_context: bool_setting(&self.settings, "match_context"),
            cancel: cancel.clone(),
        };
        let events = self.events.clone();
        thread::spawn(move || {
            let result = crate::delivery::prepare(input, targeter, clipboard);
            let _ = events.send(Event::Prepared(Box::new(PreparedDelivery {
                delivery,
                cancel,
                result,
            })));
        });
        Ok(())
    }
    fn prepared(&mut self, prepared: PreparedDelivery) {
        let PreparedDelivery {
            delivery,
            cancel,
            result,
        } = prepared;
        if cancel.load(Ordering::Acquire)
            || !self.gate.may_deliver(delivery.id, delivery.generation)
            || !bool_setting(&self.settings, "auto_paste")
        {
            self.finish_insertion(&cancel);
            if delivery.id != self.gate.current_session() {
                self.review(
                    &delivery.raw,
                    &delivery.text,
                    "New activity kept this dictation for review",
                    &delivery.scope,
                );
            }
            return;
        }
        let candidate = match result {
            Ok(candidate) => candidate,
            Err(error) => {
                self.finish_insertion(&cancel);
                self.review(
                    &delivery.raw,
                    &delivery.text,
                    &format!("Could not confirm insertion: {error}"),
                    &delivery.scope,
                );
                return;
            }
        };
        if !self.gate.consume_delivery(delivery.id, delivery.generation) {
            self.finish_insertion(&cancel);
            return;
        }
        let Some(clipboard) = self.clipboard.clone() else {
            self.finish_insertion(&cancel);
            self.review(
                &delivery.raw,
                &delivery.text,
                "Clipboard is unavailable",
                &delivery.scope,
            );
            return;
        };
        let restore = bool_setting(&self.settings, "restore_clipboard");
        let events = self.events.clone();
        thread::spawn(move || {
            let result = clipboard.paste_guarded_cancelled(
                &candidate.text,
                restore,
                false,
                candidate.expected_hwnd,
                cancel.clone(),
            );
            let _ = events.send(Event::Committed(Box::new(CommittedDelivery {
                delivery,
                cancel,
                text: candidate.text,
                result,
            })));
        });
    }
    fn committed(&mut self, committed: CommittedDelivery) {
        let CommittedDelivery {
            delivery,
            cancel,
            text,
            result,
        } = committed;
        self.finish_insertion(&cancel);
        match result {
            Ok(receipt) => {
                if !cancel.load(Ordering::Acquire)
                    && delivery.id == self.gate.current_session()
                    && !self.gate.capturing()
                {
                    self.event("input_sent", receipt);
                    self.arm = Some(Arm {
                        id: delivery.id,
                        text,
                        original: delivery.raw,
                        scope: delivery.scope,
                        due: Instant::now() + Duration::from_millis(200),
                    });
                }
            }
            Err(error) => {
                if !cancel.load(Ordering::Acquire) {
                    self.review(
                        &delivery.raw,
                        &text,
                        &format!("Input was not confirmed; review before another attempt: {error}"),
                        &delivery.scope,
                    );
                }
            }
        }
    }
    fn restore_original(&mut self) -> Result<(), String> {
        if self.gate.capturing() {
            return Err("Finish recording before restoring text".into());
        }
        if self.restore_held || self.hook_held {
            return Err("Release the shortcut before restoring text".into());
        }
        let last = self
            .last_paste
            .as_ref()
            .ok_or("No recent dictation to restore")?;
        let valid = self
            .targeter
            .as_ref()
            .ok_or("targeting unavailable")?
            .dispatch(
                "select_recent",
                &json!({"snapshot":last.context,"text":last.text}),
            )?
            .as_bool()
            .unwrap_or(false);
        if valid {
            let receipt = self
                .clipboard
                .as_ref()
                .ok_or("clipboard unavailable")?
                .paste_guarded(
                    &last.original,
                    bool_setting(&self.settings, "restore_clipboard"),
                    false,
                    last.context["hwnd"].as_u64().unwrap_or(0),
                )?;
            self.arm = Some(Arm {
                id: self.gate.current_session(),
                text: last.original.clone(),
                original: last.text.clone(),
                scope: app_context::vocabulary_scope(&last.context),
                due: Instant::now() + Duration::from_millis(200),
            });
            self.event("input_sent", receipt);
        } else {
            self.review(
                &last.text,
                &last.original,
                "Original retained; the destination changed. Review before pasting.",
                &app_context::vocabulary_scope(&last.context),
            );
        }
        Ok(())
    }
    fn arm_watch(&mut self, arm: Arm) {
        if self.gate.capturing() {
            return;
        }
        let Some(targeter) = self.targeter.clone() else {
            return;
        };
        let events = self.events.clone();
        thread::spawn(move || {
            // Capture field contents before consulting a possibly slow caret provider.
            let learning = targeter.dispatch("correction_context", &json!({}));
            let snapshot = targeter.dispatch("writing_context", &json!({}));
            let snapshot = if let Ok(learning) = learning {
                let mut context = snapshot.unwrap_or_else(|_| json!({}));
                context["learning_context"] = learning;
                Ok(context)
            } else {
                snapshot
            };
            let _ = events.send(Event::Armed(arm, snapshot));
        });
    }
    fn accept_arm(&mut self, arm: Arm, snapshot: Result<Value, String>) {
        if arm.id != self.gate.current_session() || self.gate.paused() || self.gate.capturing() {
            return;
        }
        let Ok(mut ctx) = snapshot else {
            return;
        };
        if bool_setting(&ctx, "protected") {
            return;
        }
        if !arm.scope.is_empty() {
            ctx["site"] = json!(arm.scope);
        }
        // Restore keeps its original exact caret/text guard. Learning has a
        // separate field snapshot and tolerates browser whitespace formatting.
        if string(&ctx, "before").ends_with(&arm.text) {
            self.last_paste = Some(LastPaste {
                text: arm.text.clone(),
                original: arm.original,
                context: ctx.clone(),
            });
        }
        if !bool_setting(&self.settings, "learn_corrections") {
            return;
        }
        let Some(mut snapshot) = ctx.get("learning_context").cloned() else {
            return;
        };
        if bool_setting(&snapshot, "protected") || !bool_setting(&snapshot, "text_available") {
            return;
        }
        let Some(region) =
            learning::CorrectionRegion::new(string(&snapshot, "field_text"), &arm.text)
        else {
            return;
        };
        if !arm.scope.is_empty() {
            snapshot["site"] = json!(arm.scope);
        }
        let Some(epoch) = self.watch_epoch.checked_add(1) else {
            return;
        };
        self.watch_epoch = epoch;
        self.watch = Some(Watch {
            snapshot,
            region,
            started: Instant::now(),
            edited: String::new(),
            changed: Instant::now(),
        });
    }
    fn request_watch(&mut self) {
        if self.watch.is_none() || self.watch_request.is_some() {
            return;
        }
        let Some(targeter) = self.targeter.clone() else {
            return;
        };
        let events = self.events.clone();
        let epoch = self.watch_epoch;
        let target = self.watch.as_ref().unwrap().snapshot.clone();
        self.watch_request = Some(epoch);
        thread::spawn(move || {
            let snapshot = targeter.dispatch("correction_context", &json!({"target":target}));
            let _ = events.send(Event::Watched(epoch, snapshot));
        });
    }
    fn check_watch(&mut self, epoch: u64, snapshot: Result<Value, String>) {
        if self.watch_request == Some(epoch) {
            self.watch_request = None;
        }
        if epoch != self.watch_epoch {
            return;
        }
        let Some(mut watch) = self.watch.take() else {
            return;
        };
        if watch.started.elapsed() > Duration::from_secs(45)
            || !bool_setting(&self.settings, "learn_corrections")
        {
            return;
        }
        let Ok(ctx) = snapshot else {
            self.watch = Some(watch);
            return;
        };
        if bool_setting(&ctx, "protected")
            || ctx["hwnd"] != watch.snapshot["hwnd"]
            || ctx["focus_id"] != watch.snapshot["focus_id"]
        {
            return;
        }
        if !bool_setting(&ctx, "text_available") {
            self.watch = Some(watch);
            return;
        }
        let Some(edited) = watch.region.edited(string(&ctx, "field_text")) else {
            return;
        };
        if let Some((old, new)) = watch.region.pair(&edited) {
            if edited != watch.edited {
                watch.edited = edited;
                watch.changed = Instant::now();
            } else if watch.changed.elapsed() >= Duration::from_millis(1200) {
                let _ = self.propose(&old, &new, &app_context::vocabulary_scope(&watch.snapshot));
                return;
            }
        } else {
            watch.edited.clear();
        }
        self.watch = Some(watch);
    }
    fn propose(&mut self, old: &str, new: &str, scope: &str) -> Result<(), String> {
        if !bool_setting(&self.settings, "learn_corrections") || self.gate.paused() {
            return Ok(());
        }
        if !self
            .store
            .dispatch(
                "correction_allowed",
                &json!({"scope":scope,"old":old,"new":new}),
            )?
            .as_bool()
            .unwrap_or(false)
        {
            return Ok(());
        }
        self.cancel_offer();
        self.offer_serial = self
            .offer_serial
            .checked_add(1)
            .ok_or("correction offer counter exhausted")?;
        let seconds = self.settings["learning_countdown"].as_f64().unwrap_or(10.0);
        let now = self.clock_origin.elapsed().as_millis() as u64;
        let mut countdown = learning::Countdown::new(seconds as u64, now);
        let _ = countdown.heartbeat(false, now);
        self.offer = Some(Offer {
            id: self.offer_serial,
            old: old.into(),
            new: new.into(),
            scope: scope.into(),
            countdown,
        });
        self.publish_offer();
        Ok(())
    }
    fn publish_offer(&self) {
        if let Some(o) = &self.offer {
            self.event("correction",json!({"id":o.id,"old":o.old,"new":o.new,"scope":o.scope,"remaining":o.countdown.remaining_ms() as f64/1000.0,"total":self.settings["learning_countdown"]}));
        }
    }
    fn offer_heartbeat(&mut self, args: &Value) {
        let Some(offer) = self.offer.as_mut() else {
            return;
        };
        if args["id"].as_u64() != Some(offer.id) {
            return;
        }
        let now = self.clock_origin.elapsed().as_millis() as u64;
        let visible = args["visible"].as_bool().unwrap_or(false);
        let expired =
            offer.countdown.heartbeat(visible, now) == Some(learning::CountdownOutcome::Accepted);
        let id = offer.id;
        self.publish_offer();
        if expired {
            let _ = self.finish_offer(&json!({"id":id}), "accept");
        }
    }
    fn finish_offer(&mut self, args: &Value, action: &str) -> Result<(), String> {
        let Some(offer) = self.offer.as_ref() else {
            return Ok(());
        };
        if args["id"].as_u64() != Some(offer.id) {
            return Ok(());
        }
        let mut offer = self.offer.take().unwrap();
        if action == "accept" {
            let _ = offer.countdown.accept();
        } else {
            let _ = offer.countdown.deny();
        }
        if action == "accept"
            && bool_setting(&self.settings, "learn_corrections")
            && !self.gate.paused()
        {
            self.store.dispatch(
                "remember_correction",
                &json!({"scope":offer.scope,"old":offer.old,"new":offer.new}),
            )?;
        } else if action == "deny" {
            self.store.dispatch(
                "deny_correction",
                &json!({"scope":offer.scope,"old":offer.old,"new":offer.new}),
            )?;
        }
        self.event("correction_closed", json!({"id":offer.id}));
        self.event("correction_cancel", json!({"id":offer.id}));
        Ok(())
    }
    fn cancel_offer(&mut self) {
        if let Some(mut o) = self.offer.take() {
            let _ = o.countdown.cancel();
            self.event("correction_closed", json!({"id":o.id}));
            self.event("correction_cancel", json!({"id":o.id}));
        }
    }
    pub fn receive(&mut self, event: Event) {
        match event {
            Event::Request(r) => self.request(r),
            Event::Disconnected => {
                self.cancel();
                self.cancel_offer();
                self.quitting = true;
            }
            Event::Hook(pid, v) => {
                if self.hooks.as_ref().map(Child::id) != Some(pid) {
                    return;
                }
                match string(&v, "ev") {
                    "start" => {
                        if string(&v, "action") == "restore" {
                            self.pending_restore = Some(Instant::now());
                        } else if let Err(e) = self.begin() {
                            self.error(e);
                        }
                    }
                    "stop" => {
                        if let Err(e) = self.stop() {
                            self.error(e);
                        }
                    }
                    "cancel" => {
                        if v["quiet"].as_bool().unwrap_or(false) {
                            self.cancel_silent();
                        } else {
                            self.cancel();
                        }
                    }
                    "lock" => {
                        self.locked = true;
                        self.start_targeting();
                        self.event("recording", json!({"active":true,"locked":true}));
                    }
                    "held" => {
                        let held = v["held"]
                            .as_bool()
                            .or_else(|| v["value"].as_bool())
                            .unwrap_or(false);
                        if string(&v, "action") == "restore" {
                            self.restore_held = held;
                        } else {
                            self.hook_held = held;
                        }
                        self.event("held", json!({"held":held}));
                    }
                    "capture" => self.event("hook_capture", v.clone()),
                    "restore" => {
                        self.pending_restore = Some(Instant::now());
                    }
                    "action" => {
                        if string(&v, "action") == "restore" {
                            self.pending_restore = Some(Instant::now());
                        }
                    }
                    "error" => self.error(string(&v, "error")),
                    "ready" | "healed" => {
                        if let Some(log) = &self.hook_log {
                            let _ = send(
                                log,
                                &json!({"event":v,"elapsed_ms":self.clock_origin.elapsed().as_millis()}),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Event::HookGone(pid) => {
                if self.hooks.as_ref().map(Child::id) != Some(pid) {
                    return;
                }
                self.cancel();
                self.hook_input = None;
                if let Some(mut child) = self.hooks.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                self.schedule_hook_restart();
                self.event("hook_lost", Value::Null);
                self.error("Input helper stopped; dictation cancelled");
            }
            Event::Model(generation, result) => {
                if generation == self.gate.model_generation() {
                    self.engine_status = match result {
                        Ok(s) => format!("Ready · {s}"),
                        Err(e) => format!("Model failed to load: {e}"),
                    };
                    self.event("engine", json!(self.engine_status));
                }
            }
            Event::Recognized(work, result, latency) => self.recognized(*work, result, latency),
            Event::Target(id, target, ctx) => {
                if let Some(c) = self.capture.as_mut()
                    && c.id == id
                {
                    c.target = target;
                    c.context = ctx;
                }
            }
            Event::AccuracyProgress(text) => self.event("accuracy_progress", json!(text)),
            Event::AccuracyDone(id, result) => {
                self.accuracy_busy = false;
                self.reply(id, result);
            }
            Event::Armed(arm, snapshot) => self.accept_arm(arm, snapshot),
            Event::Watched(epoch, snapshot) => self.check_watch(epoch, snapshot),
            Event::Prepared(prepared) => self.prepared(*prepared),
            Event::Committed(committed) => self.committed(*committed),
        }
    }
    pub fn tick(&mut self) {
        if self.rpc {
            return;
        }
        if crate::ipc::failed(&self.output) {
            self.cancel();
            self.cancel_offer();
            self.quitting = true;
            return;
        }
        if self.hook_input.as_ref().is_some_and(crate::ipc::failed)
            && let Some(pid) = self.hooks.as_ref().map(Child::id)
        {
            self.receive(Event::HookGone(pid));
        }
        // A macOS permission prompt can hold up this thread. The heartbeats then
        // wait behind it, so that time says nothing about the interface.
        #[cfg(target_os = "macos")]
        if std::mem::replace(&mut self.last_tick, Instant::now()).elapsed() > Duration::from_secs(1)
        {
            self.last_ui = Instant::now();
        }
        if self.ui_heartbeat_seen
            && self.last_ui.elapsed() > Duration::from_secs(3)
            && !self.gate.paused()
        {
            self.pause(true);
            self.error("Interface disconnected; dictation paused");
        }
        if self.gate.capturing()
            && self
                .recording_feedback
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(120))
            && !self.feedback_shown
        {
            self.feedback_shown = true;
            self.start_targeting();
            if bool_setting(&self.settings, "sounds") {
                audio::play("start");
            }
            if bool_setting(&self.settings, "mute_audio")
                && let Some(m) = &self.muter
                && let Err(e) = m.mute_others()
            {
                self.error(e);
            }
        }
        if self.gate.capturing() && self.last_level.elapsed() >= Duration::from_millis(40) {
            self.last_level = Instant::now();
            self.event("recording",json!({"active":true,"level":self.recorder.as_ref().map(|r|r.level()).unwrap_or(0.0),"locked":self.locked,"feedback":self.feedback_shown}));
        }
        if let Some(delivery) = self.pending.pop_front() {
            if (self.hook_held || crate::windows::modifiers_held())
                && delivery.queued.elapsed() < Duration::from_secs(3)
            {
                self.pending.push_front(delivery);
            } else if self.hook_held || crate::windows::modifiers_held() {
                self.review(
                    &delivery.raw,
                    &delivery.text,
                    "Shortcut is still held; review before pasting",
                    &delivery.scope,
                );
            } else {
                let original = delivery.clone();
                if let Err(e) = self.launch_delivery(delivery) {
                    self.review(
                        &original.raw,
                        &original.text,
                        &format!("Could not confirm insertion: {e}"),
                        &original.scope,
                    );
                }
            }
        }
        if self.arm.as_ref().is_some_and(|a| Instant::now() >= a.due) {
            let arm = self.arm.take().unwrap();
            self.arm_watch(arm);
        }
        if self.last_watch.elapsed() >= Duration::from_millis(700) {
            self.last_watch = Instant::now();
            self.request_watch();
        }
        if let Some(started) = self.pending_restore {
            if !self.restore_held && !self.hook_held && !crate::windows::modifiers_held() {
                self.pending_restore = None;
                if let Err(e) = self.restore_original() {
                    self.error(e);
                }
            } else if started.elapsed() > Duration::from_secs(3) {
                self.pending_restore = None;
                self.error("Release the shortcut before restoring text");
            }
        }
        if self.hook_restart.is_some_and(|t| Instant::now() >= t) {
            self.hook_restart = None;
            if let Err(e) = self.start_hook() {
                self.error(e);
                self.schedule_hook_restart();
            }
        }
        if self.load_pending {
            let result = self.recognizer.as_ref().map(|r| {
                r.try_send(RecognitionJob::Load(
                    self.gate.model_generation(),
                    self.settings.clone(),
                ))
            });
            if matches!(result, Some(Ok(()))) {
                self.load_pending = false;
            }
        }
    }
    pub fn shutdown(&mut self) {
        if self.shutdown_done {
            return;
        }
        self.shutdown_done = true;
        if let Some(cancel) = self.capture_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.revoke_insertion();
        self.quitting = true;
        self.cancel_offer();
        self.watch = None;
        if let Some(r) = self.recorder.as_mut() {
            r.cancel();
            r.close();
        }
        self.restore_mute();
        if let Some(accuracy) = self.accuracy.as_mut() {
            let _ = accuracy.dispatch("cancel_recording", &json!({}), &self.settings, &self.store);
        }
        let _ = self.hook_send(json!({"cmd":"quit"}));
        self.hook_input = None;
        if let Some(mut hook) = self.hooks.take() {
            let _ = hook.kill();
            let _ = hook.wait();
        }
        if let Some(recognizer) = self.recognizer.take() {
            let _ = recognizer.try_send(RecognitionJob::Shutdown);
        }
        if let Some(clipboard) = &self.clipboard {
            let _ = clipboard.restore_now();
        }
        crate::ipc::drain(&self.output, Duration::from_millis(250));
        if !self.rpc {
            let _ = crate::diagnostics::record(
                &self.profile,
                "runtime_stopped",
                json!({"pid":std::process::id()}),
            );
        }
    }
    fn schedule_hook_restart(&mut self) {
        let now = self.clock_origin.elapsed().as_millis() as u64;
        if let Some(delay) = self.hook_budget.crashed(now) {
            self.hook_restart = Some(Instant::now() + delay);
        } else {
            self.hook_restart = None;
            self.gate.set_paused(true);
            self.publish_state();
            self.error("Input helper keeps stopping; restart Herro");
        }
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn recognition_worker(
    project: PathBuf,
    python: PathBuf,
    events: SyncSender<Event>,
    rx: Receiver<RecognitionJob>,
    process_job: Option<Arc<Job>>,
) {
    let mut client: Option<AsrClient> = None;
    let mut loaded_generation = None;
    for job in rx {
        match job {
            RecognitionJob::Load(generation, settings) => {
                let result = if loaded_generation == Some(generation) {
                    client
                        .as_ref()
                        .map(|c| c.backend().to_owned())
                        .ok_or_else(|| "recognizer generation has no worker".to_owned())
                } else {
                    load_worker(&mut client, &project, &python, &process_job, &settings)
                };
                if result.is_err() {
                    client = None;
                    loaded_generation = None;
                } else {
                    loaded_generation = Some(generation);
                }
                let _ = events.send(Event::Model(generation, result));
            }
            RecognitionJob::Transcribe(mut work) => {
                let start = Instant::now();
                let readiness = if loaded_generation == Some(work.generation) {
                    Ok(())
                } else {
                    let result =
                        load_worker(&mut client, &project, &python, &process_job, &work.settings);
                    let success = result.is_ok();
                    let _ = events.send(Event::Model(work.generation, result));
                    if success {
                        loaded_generation = Some(work.generation);
                        Ok(())
                    } else {
                        client = None;
                        loaded_generation = None;
                        Err("Selected speech model could not load".to_owned())
                    }
                };
                let result = if work.queued.elapsed() > Duration::from_secs(30) {
                    Err("Skipped a dictation that waited too long".into())
                } else if speech::speech_seconds(&work.audio, work.sr) < 0.25 {
                    Ok(String::new())
                } else {
                    readiness.and_then(|()| {
                        client
                            .as_mut()
                            .ok_or_else(|| "Speech model is not loaded".into())
                            .and_then(|c| {
                                #[cfg(target_os = "macos")]
                                c.set_vocabulary(&work.words);
                                c.transcribe(&work.audio, work.sr)
                            })
                    })
                };
                if result.is_err() {
                    client = None;
                    loaded_generation = None;
                }
                complete_destination(&mut work);
                let _ = events.send(Event::Recognized(
                    work,
                    result,
                    start.elapsed().as_secs_f64(),
                ));
            }
            RecognitionJob::Shutdown => break,
        }
    }
    if let Some(mut client) = client {
        client.shutdown();
    }
}

fn load_worker(
    client: &mut Option<AsrClient>,
    project: &std::path::Path,
    python: &std::path::Path,
    job: &Option<Arc<Job>>,
    settings: &Value,
) -> Result<String, String> {
    if client.is_none() {
        let new = AsrClient::spawn_in_job(project, python, job.as_deref())?;
        *client = Some(new);
    }
    client.as_mut().ok_or("speech worker unavailable")?.load(
        string(settings, "device"),
        string(settings, "speech_model"),
        string(settings, "speech_language"),
    )
}
fn complete_destination(work: &mut Work) {
    let result = {
        let Ok(slot) = work.target_slot.0.lock() else {
            return;
        };
        let Ok((slot, _)) =
            work.target_slot
                .1
                .wait_timeout_while(slot, Duration::from_secs(2), |slot| slot.is_none())
        else {
            return;
        };
        slot.clone()
    };
    let Some((target, context)) = result else {
        return;
    };
    work.target = target;
    work.context = context;
    work.target_complete = true;
    let started_focus = if work.target["focus_id"].is_array() {
        &work.target["focus_id"]
    } else {
        &work.context["focus_id"]
    };
    let intentional = work.start_window != work.stop_window
        || (!started_focus.is_null() && *started_focus != work.stop_context["focus_id"]);
    if intentional && work.stop_context["hwnd"].as_u64() == Some(work.stop_window) {
        work.target = json!({"hwnd":work.stop_window,"keep_focus":true,"focus_id":work.stop_context["focus_id"],"app":work.stop_context["app"]});
        work.context = work.stop_context.clone();
    }
    if let Some(app) = work.target["app"].as_str().filter(|a| !a.is_empty()) {
        work.app = app.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery::same_identity;

    // A coordinator with isolated persistence and in-memory hook output. No
    // runtime adapters are started, so these tests cannot hook keys, open the
    // microphone, inspect another app, or write the real Herro profile.
    struct ReadinessFixture {
        app: Option<App>,
        root: PathBuf,
        temporary_parent: PathBuf,
        hook_bytes: Arc<std::sync::Mutex<Vec<u8>>>,
        _events: Receiver<Event>,
    }

    struct ReadinessWriter(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for ReadinessWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ReadinessFixture {
        fn new(rpc: bool) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let temporary_parent = std::fs::canonicalize(std::env::temp_dir()).unwrap();
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = temporary_parent.join(format!(
                "herro-ui-readiness-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            let output = crate::ipc::new_output(Box::new(std::io::sink()));
            let (events, receiver) = mpsc::sync_channel(256);
            let mut app = App::new(
                root.clone(),
                PathBuf::from("unused-readiness-project"),
                PathBuf::from("unused-readiness-python.exe"),
                output,
                events,
                rpc,
                None,
            )
            .unwrap();
            let hook_bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
            app.hook_input = Some(crate::ipc::new_output(Box::new(ReadinessWriter(
                hook_bytes.clone(),
            ))));
            Self {
                app: Some(app),
                root,
                temporary_parent,
                hook_bytes,
                _events: receiver,
            }
        }

        fn app(&self) -> &App {
            self.app.as_ref().unwrap()
        }

        fn app_mut(&mut self) -> &mut App {
            self.app.as_mut().unwrap()
        }

        fn hook_commands(&self) -> Vec<Value> {
            assert!(crate::ipc::drain(
                self.app().hook_input.as_ref().unwrap(),
                Duration::from_secs(1)
            ));
            self.hook_bytes
                .lock()
                .unwrap()
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect()
        }

        fn make_last_heartbeat_stale(&mut self) {
            self.app_mut().last_ui = Instant::now().checked_sub(Duration::from_secs(30)).unwrap();
        }
    }

    impl Drop for ReadinessFixture {
        fn drop(&mut self) {
            // Close SQLite and writer ownership before removing this fixture.
            drop(self.app.take());
            // The constructed, private path is a direct child of the resolved
            // temporary directory. Never recursively remove a computed path
            // outside that verified parent or without our unique prefix.
            if self.root.parent() == Some(self.temporary_parent.as_path())
                && self
                    .root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("herro-ui-readiness-"))
            {
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_permission_prompt_does_not_pause_dictation_but_a_frozen_interface_does() {
        let mut fixture = ReadinessFixture::new(false);
        let app = fixture.app_mut();
        app.dispatch("app.heartbeat", &json!({})).unwrap();
        let long_ago = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
        (app.last_ui, app.last_tick) = (long_ago, long_ago);
        app.tick();
        assert!(!app.gate.paused(), "the core itself was held up");
        app.last_ui = long_ago;
        app.tick();
        assert!(app.gate.paused(), "the interface stopped answering");
    }

    #[test]
    fn correction_watch_arms_for_browser_spaces_and_scoped_field_text() {
        for scope in ["ChatGPT", "claude", "Antigravity", "chrome"] {
            let mut fixture = ReadinessFixture::new(true);
            let app = fixture.app_mut();
            app.accept_arm(Arm { id:app.gate.current_session(), text:"Ask Ruber. ".into(), original:"Ask Ruber.".into(), scope:scope.into(), due:Instant::now() },
                Ok(json!({"before":"Other page text\nAsk Ruber.\u{a0}","hwnd":12,"focus_id":[99],"learning_context":{"hwnd":12,"focus_id":[7],"app":scope,"field_text":"Ask Ruber.\u{a0}","text_available":true}})));
            assert!(app.watch.is_some());
            let epoch = app.watch_epoch;
            let edited = json!({"hwnd":12,"focus_id":[7],"app":scope,"field_text":"Ask Rupert. ","text_available":true});
            app.check_watch(epoch, Ok(edited.clone()));
            app.watch.as_mut().unwrap().changed = Instant::now() - Duration::from_secs(2);
            app.check_watch(epoch, Ok(edited));
            let offer = app
                .offer
                .as_ref()
                .expect("correction should reach countdown");
            assert_eq!(
                (&*offer.old, &*offer.new, &*offer.scope),
                ("Ruber", "Rupert", scope)
            );
        }
    }
    #[test]
    fn correction_watch_retries_provider_failure_but_stops_at_another_field() {
        let mut fixture = ReadinessFixture::new(true);
        let app = fixture.app_mut();
        app.accept_arm(Arm { id:app.gate.current_session(),text:"Ask Ruber.".into(),original:"Ask Ruber.".into(),scope:"claude".into(),due:Instant::now() },
            Ok(json!({"before":"Ask Ruber.","hwnd":12,"focus_id":[7],"learning_context":{"hwnd":12,"focus_id":[7],"app":"claude","field_text":"Ask Ruber.","text_available":true}})));
        let epoch = app.watch_epoch;
        app.check_watch(epoch, Err("provider temporarily unavailable".into()));
        assert!(app.watch.is_some());
        app.check_watch(
            epoch,
            Ok(json!({"hwnd":12,"focus_id":[8],"field_text":"Ask Rupert.","text_available":true})),
        );
        assert!(app.watch.is_none());
        assert!(app.offer.is_none());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the owned local Chrome correction fixture in foreground"]
    fn owned_browser_correction_reaches_countdown_through_native_reader() {
        use windows::Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UI::{
                Accessibility::*,
                WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW},
            },
        };
        use windows::core::BSTR;
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe {
                    CoUninitialize();
                }
            }
        }
        struct RestoreField(IUIAutomationValuePattern, String);
        impl RestoreField {
            fn set(&self, text: &str) {
                let value = BSTR::from(text);
                // SAFETY: the guard owns the attested synthetic fixture field.
                unsafe {
                    self.0.SetValue(&value).unwrap();
                }
            }
        }
        impl Drop for RestoreField {
            fn drop(&mut self) {
                self.set(&self.1);
            }
        }
        if let Ok(raw) = std::env::var("HERRO_CORRECTION_FIXTURE_HWND") {
            use windows::Win32::{
                Foundation::{HWND, POINT, RECT},
                UI::{
                    Input::KeyboardAndMouse::{
                        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, mouse_event,
                    },
                    WindowsAndMessaging::*,
                },
            };
            let owned = HWND(raw.parse::<usize>().unwrap() as *mut _);
            let mut caption = [0u16; 512];
            let length = unsafe { GetWindowTextW(owned, &mut caption) };
            assert!(
                String::from_utf16_lossy(&caption[..length.max(0) as usize])
                    .starts_with("Herro correction test")
            );
            // SAFETY: focus only the attested fixture; click only if hit testing
            // confirms the same owned window, and restore the pointer afterward.
            unsafe {
                let _ = ShowWindow(owned, SW_RESTORE);
                let _ = SetForegroundWindow(owned);
                if GetForegroundWindow() != owned {
                    SetWindowPos(
                        owned,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                    )
                    .unwrap();
                    let mut rect = RECT::default();
                    GetWindowRect(owned, &mut rect).unwrap();
                    let mut original = POINT::default();
                    GetPhysicalCursorPos(&mut original).unwrap();
                    let point = POINT {
                        x: rect.left + 400,
                        y: rect.top + 18,
                    };
                    SetPhysicalCursorPos(point.x, point.y).unwrap();
                    if GetAncestor(WindowFromPoint(point), GA_ROOT) == owned {
                        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
                        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
                    }
                    let _ = SetPhysicalCursorPos(original.x, original.y);
                    let _ = SetWindowPos(
                        owned,
                        Some(HWND_NOTOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE,
                    );
                }
            }
            thread::sleep(Duration::from_millis(150));
        }
        let mut title = [0u16; 512];
        // SAFETY: query only a borrowed foreground HWND into a valid buffer.
        let length = unsafe { GetWindowTextW(GetForegroundWindow(), &mut title) };
        assert!(
            String::from_utf16_lossy(&title[..length.max(0) as usize])
                .starts_with("Herro correction test"),
            "refusing to edit a non-fixture window"
        );
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        }
        let _apartment = Apartment;
        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap() };
        let element = unsafe { uia.GetFocusedElement().unwrap() };
        assert_eq!(
            unsafe { element.CurrentName().unwrap().to_string() },
            "Rich correction test"
        );
        let pattern = unsafe {
            element
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .unwrap()
        };
        let original = unsafe { pattern.CurrentValue().unwrap().to_string() };
        let field = RestoreField(pattern, original);
        field.set("Ask Ruber.\u{a0}");
        let targeter = Targeter::new().unwrap();
        let native = targeter.dispatch("correction_context", &json!({})).unwrap();
        assert_eq!(native["field_text"], "Ask Ruber.\u{a0}");
        let mut fixture = ReadinessFixture::new(true);
        let app = fixture.app_mut();
        app.targeter = Some(Arc::new(targeter));
        app.accept_arm(
            Arm {
                id: app.gate.current_session(),
                text: "Ask Ruber. ".into(),
                original: "Ask Ruber.".into(),
                scope: "chrome".into(),
                due: Instant::now(),
            },
            Ok(json!({"learning_context":native})),
        );
        assert!(app.watch.is_some());
        field.set("Ask Rupert. ");
        let until = Instant::now() + Duration::from_secs(12);
        while fixture.app().offer.is_none() && Instant::now() < until {
            fixture.app_mut().request_watch();
            if let Ok(event) = fixture._events.recv_timeout(Duration::from_millis(100)) {
                fixture.app_mut().receive(event);
            }
        }
        let offer = fixture
            .app()
            .offer
            .as_ref()
            .expect("native edit did not reach countdown");
        assert_eq!(
            (&*offer.old, &*offer.new, &*offer.scope),
            ("Ruber", "Rupert", "chrome")
        );
        fixture.app_mut().cancel_offer();
        assert_eq!(
            fixture
                .app()
                .store
                .dispatch("learned_terms", &json!({}))
                .unwrap(),
            json!([])
        );
    }

    #[test]
    fn slow_interface_startup_does_not_trip_an_unarmed_watchdog() {
        let mut fixture = ReadinessFixture::new(false);
        fixture.make_last_heartbeat_stale();
        assert!(!fixture.app().ui_heartbeat_seen);
        fixture.app_mut().tick();
        assert!(!fixture.app().gate.paused());
        assert!(!fixture.app().quitting);
        assert!(fixture.hook_commands().is_empty());
        assert!(fixture.app_mut().begin().unwrap_err().contains("starting"));
        assert!(!fixture.app().gate.capturing());
    }

    #[test]
    fn first_ready_heartbeat_enables_hooks_then_missing_heartbeats_cancel_capture() {
        let mut fixture = ReadinessFixture::new(false);
        fixture.make_last_heartbeat_stale();
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({"visible":false}))
            .unwrap();
        assert!(fixture.app().ui_heartbeat_seen);
        fixture.app_mut().tick();
        assert!(!fixture.app().gate.paused());
        assert_eq!(
            fixture.hook_commands(),
            vec![json!({"cmd":"enabled","value":true})]
        );

        // Exercise cancellation without a real microphone or native adapters.
        let session = fixture.app_mut().gate.begin().unwrap();
        fixture.make_last_heartbeat_stale();
        fixture.app_mut().tick();
        assert!(fixture.app().gate.paused());
        assert!(!fixture.app().gate.capturing());
        assert!(!fixture.app().gate.may_deliver(session, 0));
        assert_eq!(
            fixture.hook_commands().last(),
            Some(&json!({"cmd":"enabled","value":false}))
        );
    }

    #[test]
    fn explicit_user_pause_before_readiness_is_not_undone_by_the_first_heartbeat() {
        let mut fixture = ReadinessFixture::new(false);
        fixture.app_mut().pause(true);
        fixture
            .app_mut()
            .dispatch("ui.heartbeat", &json!({"visible":true}))
            .unwrap();
        assert!(fixture.app().ui_heartbeat_seen);
        assert!(fixture.app().gate.paused());
        assert!(
            fixture
                .hook_commands()
                .iter()
                .all(|command| { command["cmd"] != "enabled" || command["value"] == json!(false) })
        );
    }

    #[test]
    fn resuming_before_readiness_keeps_hook_suppression_disabled_until_heartbeat() {
        let mut fixture = ReadinessFixture::new(false);
        fixture.app_mut().pause(true);
        fixture.app_mut().pause(false);
        assert!(!fixture.app().gate.paused());
        assert!(!fixture.app().ui_heartbeat_seen);
        assert!(
            fixture
                .hook_commands()
                .iter()
                .all(|command| { command["cmd"] != "enabled" || command["value"] == json!(false) })
        );
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({"visible":false}))
            .unwrap();
        assert_eq!(
            fixture.hook_commands().last(),
            Some(&json!({"cmd":"enabled","value":true}))
        );
    }

    #[test]
    fn later_heartbeats_do_not_silently_resume_a_user_paused_app() {
        let mut fixture = ReadinessFixture::new(false);
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({}))
            .unwrap();
        fixture.app_mut().pause(true);
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({}))
            .unwrap();
        fixture.app_mut().tick();
        assert!(fixture.app().gate.paused());
        let commands = fixture.hook_commands();
        assert_eq!(
            commands
                .iter()
                .filter(|command| command["cmd"] == "enabled" && command["value"] == json!(true))
                .count(),
            1
        );
        assert_eq!(
            commands.last(),
            Some(&json!({"cmd":"enabled","value":false}))
        );
    }

    #[test]
    fn fresh_heartbeat_refreshes_the_armed_watchdog_without_reenabling_hooks() {
        let mut fixture = ReadinessFixture::new(false);
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({}))
            .unwrap();
        fixture.make_last_heartbeat_stale();
        fixture
            .app_mut()
            .dispatch("ui.heartbeat", &json!({}))
            .unwrap();
        fixture.app_mut().tick();
        assert!(!fixture.app().gate.paused());
        assert_eq!(fixture.hook_commands().len(), 1);
    }

    #[test]
    fn explicit_resume_after_a_stale_heartbeat_is_not_immediately_paused_again() {
        let mut fixture = ReadinessFixture::new(false);
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({}))
            .unwrap();
        fixture.make_last_heartbeat_stale();
        fixture.app_mut().tick();
        assert!(fixture.app().gate.paused());

        // A user's Resume click itself demonstrates a responsive Qt event
        // loop; it can arrive just before the next periodic heartbeat.
        assert_eq!(
            fixture
                .app_mut()
                .dispatch("app.pause", &json!({"paused":false}))
                .unwrap(),
            json!(false)
        );
        fixture.app_mut().tick();
        assert!(!fixture.app().gate.paused());
        assert_eq!(
            fixture.hook_commands().last(),
            Some(&json!({"cmd":"enabled","value":true}))
        );

        // Resume renews the timeout once; it does not disable the watchdog.
        fixture.make_last_heartbeat_stale();
        fixture.app_mut().tick();
        assert!(fixture.app().gate.paused());
        assert_eq!(
            fixture.hook_commands().last(),
            Some(&json!({"cmd":"enabled","value":false}))
        );
    }

    #[test]
    fn disconnected_interface_quits_even_before_the_first_ready_heartbeat() {
        let mut fixture = ReadinessFixture::new(false);
        assert!(!fixture.app().ui_heartbeat_seen);
        fixture.app_mut().receive(Event::Disconnected);
        assert!(fixture.app().quitting);
        assert!(!fixture.app().gate.capturing());
    }

    #[test]
    fn rpc_mode_does_not_acquire_a_desktop_heartbeat_timeout() {
        let mut fixture = ReadinessFixture::new(true);
        fixture.app_mut().hook_input = None;
        fixture
            .app_mut()
            .dispatch("app.heartbeat", &json!({}))
            .unwrap();
        fixture.make_last_heartbeat_stale();
        fixture.app_mut().tick();
        assert!(!fixture.app().gate.paused());
        assert!(!fixture.app().quitting);
        assert!(fixture.app_mut().begin().unwrap_err().contains("RPC mode"));
    }

    #[test]
    fn audio_json_rejects_bad_samples() {
        assert!(floats(&json!([0.1, "bad"])).is_err());
        assert_eq!(floats(&json!([0, 1])).unwrap(), vec![0.0, 1.0]);
    }
    #[test]
    fn insertion_identity_rejects_changed_field_window_or_protection() {
        let expected = json!({"hwnd":12,"focus_id":[4,5]});
        assert!(same_identity(
            &expected,
            &json!({"hwnd":12,"focus_id":[4,5]})
        ));
        assert!(!same_identity(
            &expected,
            &json!({"hwnd":13,"focus_id":[4,5]})
        ));
        assert!(!same_identity(
            &expected,
            &json!({"hwnd":12,"focus_id":[4,6]})
        ));
        assert!(!same_identity(
            &expected,
            &json!({"hwnd":12,"focus_id":[4,5],"protected":true})
        ));
        assert!(!same_identity(&json!({}), &json!({})));
    }
}
