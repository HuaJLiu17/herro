//! Accuracy: a private test set in the user's own voice.
//!
//! Dictation pauses while a sample records or a comparison runs. `Work` holds
//! that state in one place, so every way out also undoes the pause.
use crate::windows::kit::{self, Kind, Look, Text, fill, fit};
use crate::windows::ui::{Interface, Model, act, one_line};
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Phase {
    #[default]
    Idle,
    /// The core was asked to record and has not answered.
    Starting,
    Recording,
    Stopping,
    Comparing,
}

#[derive(Default)]
pub struct Work {
    pub phase: Cell<Phase>,
    /// Whether dictation was already paused when this page paused it.
    paused_before: Cell<Option<bool>>,
    /// Counts recordings, so a late answer cannot touch a newer one.
    turn: Cell<u64>,
}

pub struct Accuracy {
    pub view: Retained<NSScrollView>,
    pub record: Retained<kit::Button>,
    pub import: Retained<kit::Button>,
    pub expected: Retained<kit::Area>,
    pub reference: Retained<kit::Input>,
    pub context: Retained<kit::Input>,
    pub app: Retained<kit::Input>,
    pub save: Retained<kit::Button>,
    pub samples: kit::List,
    no_samples: Retained<NSTextField>,
    pub update: Retained<kit::Button>,
    pub older: Retained<kit::Button>,
    pub compare: Retained<kit::Button>,
    pub status: Retained<NSTextField>,
    /// The id of the chosen sample.
    pub chosen: RefCell<Option<String>>,
}

const MODELS: [(&str, &str); 2] = [
    ("apple_speech", "Newer model"),
    ("apple_dictation", "Older model"),
];

/// The core names models by their settings value.
pub fn plain_names(text: &str) -> String {
    MODELS
        .iter()
        .fold(text.to_owned(), |text, (key, name)| text.replace(key, name))
}

/// Keep the parts of the core's answer that it contains.
pub fn store_state(model: &mut Model, state: Value) {
    if let Some(cases) = state["cases"].as_array() {
        model.cases = cases.clone();
    }
    if let Some(waiting) = state["pending"].as_bool() {
        model.sample_waiting = waiting;
    }
    if let Some(folder) = state["folder"].as_str() {
        model.sample_folder = folder.to_owned();
    }
}

fn pause(ui: &Interface) {
    let work = ui.accuracy();
    if work.paused_before.get().is_none() {
        // The core reports this too, but a second click can come sooner.
        let before = std::mem::replace(&mut ui.model_mut().paused, true);
        work.paused_before.set(Some(before));
        ui.insist("app.pause", json!({"paused":true}));
    }
}

/// End the pause this page made, once, and only if it made one.
fn finish(ui: &Interface) {
    let work = ui.accuracy();
    work.phase.set(Phase::Idle);
    if work.paused_before.take() == Some(false) {
        ui.model_mut().paused = false;
        ui.insist("app.pause", json!({"paused":false}));
    }
}

/// The page or the window goes away. A comparison may go on, a recording not.
pub fn leave(ui: &Interface) {
    let phase = ui.accuracy().phase.get();
    if matches!(phase, Phase::Starting | Phase::Recording | Phase::Stopping) {
        ui.insist("accuracy.cancel_recording", json!({}));
        finish(ui);
        ui.window()
            .accuracy
            .say("Recording stopped, because you left this page.");
    }
}

/// True, with a message, while a dictation is recorded or written. Pausing
/// then would throw it away.
fn dictating(ui: &Interface) -> bool {
    let busy = {
        let model = ui.model();
        model.dictating || model.writing > 0
    };
    if busy {
        ui.window()
            .accuracy
            .say("Finish the current dictation first.");
    }
    busy
}

fn record(ui: &Interface) {
    let work = ui.accuracy();
    let page = &ui.window().accuracy;
    match work.phase.get() {
        Phase::Idle => {
            if dictating(ui) {
                return;
            }
            pause(ui);
            work.phase.set(Phase::Starting);
            work.turn.set(work.turn.get() + 1);
            let turn = work.turn.get();
            ui.request("accuracy.record_start", json!({}), move |ui, result| {
                let work = ui.accuracy();
                if work.turn.get() != turn || work.phase.get() != Phase::Starting {
                    return;
                }
                match result {
                    Ok(state) => {
                        store_state(&mut ui.model_mut(), state);
                        work.phase.set(Phase::Recording);
                        ui.window()
                            .accuracy
                            .say("Recording only this sample. Click Stop when you are done.");
                    }
                    Err(error) => {
                        finish(ui);
                        ui.window().accuracy.say(&error);
                    }
                }
                ui.render();
            });
            page.say("Starting the microphone…");
        }
        Phase::Recording => {
            work.phase.set(Phase::Stopping);
            let turn = work.turn.get();
            ui.request("accuracy.record_stop", json!({}), move |ui, result| {
                let work = ui.accuracy();
                if work.turn.get() != turn || work.phase.get() != Phase::Stopping {
                    return;
                }
                if result.is_err() {
                    // The core may still be recording, for example when it was
                    // too busy to hear this request.
                    ui.insist("accuracy.cancel_recording", json!({}));
                }
                finish(ui);
                match result {
                    Ok(state) => {
                        store_state(&mut ui.model_mut(), state);
                        ui.window().accuracy.say(
                            "The sample is in memory only. Enter the intended text and save it, \
                             or record again to replace it.",
                        );
                    }
                    Err(error) => ui.window().accuracy.say(&error),
                }
                ui.render();
            });
        }
        _ => {}
    }
    ui.render();
}

/// Send a request whose answer carries the new list of samples.
fn update_samples(ui: &Interface, op: &str, args: Value, done: &'static str) {
    ui.request(op, args, move |ui, result| {
        match result {
            Ok(state) => {
                store_state(&mut ui.model_mut(), state);
                ui.window().accuracy.say(done);
            }
            Err(error) => ui.window().accuracy.say(&error),
        }
        ui.render();
    });
}

fn choose_file(ui: &Interface) {
    if !ui.on_screen() {
        return;
    }
    let panel = NSOpenPanel::openPanel(ui.mtm());
    panel.setMessage(Some(&NSString::from_str("Choose a WAV recording")));
    // The modern form needs another crate just to name one file type.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str(
        "wav",
    )])));
    let chosen = panel.clone();
    let done = block2::RcBlock::new(move |answer: NSModalResponse| {
        let path = chosen.URL().and_then(|url| url.path());
        if let Some(path) = path.filter(|_| answer == NSModalResponseOK) {
            crate::windows::ui::with_interface(|ui| import(ui, &path.to_string()));
        }
    });
    panel.beginSheetModalForWindow_completionHandler(&ui.window().window, &done);
}

pub fn import(ui: &Interface, path: &str) {
    update_samples(
        ui,
        "accuracy.import",
        json!({"path":path}),
        "Audio loaded into memory. Enter the intended text and save it.",
    );
}

fn save(ui: &Interface) {
    let page = &ui.window().accuracy;
    let fields = page.fields();
    if !ui.model().sample_waiting || fields["expected"] == "" {
        return page.say("Record or import audio and enter its intended text first.");
    }
    update_samples(
        ui,
        "accuracy.save",
        fields,
        "Sample saved only on this Mac.",
    );
}

fn update(ui: &Interface) {
    let page = &ui.window().accuracy;
    let mut fields = page.fields();
    let Some(id) = page.chosen.borrow().clone() else {
        return page.say("Choose a sample below first.");
    };
    if fields["expected"] == "" {
        return page.say("Enter the intended text first.");
    }
    fields["id"] = json!(id);
    update_samples(
        ui,
        "accuracy.update",
        fields,
        "Expected text updated on this Mac.",
    );
}

fn summary(report: &Value, folder: &str) -> String {
    let mut lines: Vec<String> = report["summary"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(model, row)| {
            let part = |key: &str| row[key].as_f64().unwrap_or(0.0);
            format!(
                "{}: raw errors {:.1}%, edited errors {:.1}%, median {:.2}s",
                plain_names(model),
                part("raw_mean_word_error_rate") * 100.0,
                part("edited_mean_word_error_rate") * 100.0,
                part("median_seconds"),
            )
        })
        .collect();
    lines.push(format!("Report: {folder}/comparison.json"));
    lines.join("\n")
}

fn compare(ui: &Interface) {
    let page = &ui.window().accuracy;
    let work = ui.accuracy();
    if work.phase.get() != Phase::Idle || ui.model().cases.is_empty() {
        return page.say(
            "Save at least one sample, then compare. A personal benchmark needs varied recordings.",
        );
    }
    if dictating(ui) {
        return;
    }
    pause(ui);
    work.phase.set(Phase::Comparing);
    let mut models = vec!["apple_speech"];
    if page.older.is_on() {
        models.push("apple_dictation");
    }
    page.say("Comparing…");
    ui.request(
        "accuracy.compare",
        json!({"models":models}),
        |ui, result| {
            finish(ui);
            let text = match result {
                Ok(report) => summary(&report, &ui.model().sample_folder),
                Err(error) => error,
            };
            ui.window().accuracy.say(&text);
            ui.render();
        },
    );
    ui.render();
}

fn sample_row(sample: &Value) -> Retained<kit::Stack> {
    let id = sample["id"].as_str().unwrap_or("").to_owned();
    let title = one_line(sample["expected"].as_str().unwrap_or(""), 90);
    let own = id.clone();
    let button = kit::button(
        &title,
        Kind::Nav,
        act(move |ui| ui.window().accuracy.choose(ui, &own)),
    );
    button.set_on(sample["chosen"] == true);
    kit::column(0.0, vec![fit(&button)])
}

impl Accuracy {
    pub fn new() -> Self {
        let record = kit::button("Record sample", Kind::Normal, act(record));
        let import = kit::button("Import WAV…", Kind::Ghost, act(choose_file));
        let (expected, expected_box) =
            kit::area("What the final writing should say (required)", 84.0, true);
        let (reference, reference_box) =
            kit::input("Optional exact spoken words, including self-corrections");
        let (context, context_box) = kit::input("Optional nearby text or names for context");
        let (app, app_box) = kit::input("Optional app name, such as outlook or chrome");
        let save = kit::button("Save sample on this Mac", Kind::Normal, act(save));
        let samples = kit::List::new(Look::List, 0.0);
        let no_samples = kit::label("No samples yet.", Text::Muted);
        let update = kit::button("Update the chosen sample", Kind::Ghost, act(update));
        let older = kit::button("Also test Apple's older model", Kind::Check, || {});
        let compare = kit::button("Run comparison", Kind::Primary, act(compare));
        let status = kit::label(
            "Samples and reports stay in Herro's data folder on this Mac.",
            Text::Muted,
        );
        let about = kit::label(
            "Build a private test set using your voice, microphone, names and everyday sentences. \
             Aim for 20 to 30 varied clips. Nothing is uploaded or recorded in the background.",
            Text::Muted,
        );
        let view = kit::page(
            12.0,
            vec![
                fit(&kit::label("Accuracy", Text::Title)),
                fit(&about),
                fit(&kit::wrap(8.0, vec![fit(&record), fit(&import)])),
                fit(&status),
                fit(&expected_box),
                reference_box,
                context_box,
                app_box,
                fit(&kit::wrap(8.0, vec![fit(&save), fit(&update)])),
                fit(&kit::label("Samples", Text::Heading)),
                fit(&no_samples),
                fit(&samples.stack),
                fit(&kit::row(12.0, vec![fill(&older), fit(&compare)])),
            ],
        );
        Self {
            view,
            record,
            import,
            expected,
            reference,
            context,
            app,
            save,
            samples,
            no_samples,
            update,
            older,
            compare,
            status,
            chosen: RefCell::default(),
        }
    }

    pub fn say(&self, text: &str) {
        kit::set_text(&self.status, text);
    }

    fn fields(&self) -> Value {
        json!({
            "expected": kit::area_text(&self.expected).trim(),
            "reference": kit::value(&self.reference).trim(),
            "context": kit::value(&self.context),
            "app": kit::value(&self.app),
        })
    }

    fn choose(&self, ui: &Interface, id: &str) {
        let sample = ui
            .model()
            .cases
            .iter()
            .find(|case| case["id"] == id)
            .cloned();
        if let Some(sample) = sample {
            let part = |key: &str| sample[key].as_str().unwrap_or("").to_owned();
            *self.chosen.borrow_mut() = Some(id.to_owned());
            kit::set_area_text(&self.expected, &part("expected"));
            kit::set_value(&self.reference, &part("reference"));
            kit::set_value(&self.context, &part("context"));
            kit::set_value(&self.app, &part("app"));
        }
        ui.render();
    }

    pub fn render(&self, ui: &Interface) {
        let phase = ui.accuracy().phase.get();
        self.record.rename(match phase {
            Phase::Recording | Phase::Stopping => "Stop recording",
            _ => "Record sample",
        });
        self.record
            .setEnabled(matches!(phase, Phase::Idle | Phase::Recording));
        self.import.setEnabled(phase == Phase::Idle);
        self.compare.setEnabled(phase == Phase::Idle);
        let chosen = self.chosen.borrow().clone();
        let samples: Vec<Value> = ui
            .model()
            .cases
            .iter()
            .map(|case| {
                let on = chosen.is_some() && case["id"].as_str() == chosen.as_deref();
                json!({"id":case["id"],"expected":case["expected"],"chosen":on})
            })
            .collect();
        self.samples.update(&samples, sample_row);
        kit::set_hidden(&self.samples.stack, samples.is_empty());
        kit::set_hidden(&self.no_samples, !samples.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_name_the_models_in_plain_words() {
        assert_eq!(plain_names("Loading apple_speech…"), "Loading Newer model…");
        let report = json!({"summary":{"apple_speech":{"raw_mean_word_error_rate":0.125,
            "edited_mean_word_error_rate":0.05,"median_seconds":0.4}}});
        assert_eq!(
            summary(&report, "/data/accuracy"),
            "Newer model: raw errors 12.5%, edited errors 5.0%, median 0.40s\n\
             Report: /data/accuracy/comparison.json"
        );
    }
}
