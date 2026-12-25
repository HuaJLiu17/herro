//! Scratchpad: compare what was heard with the edited text, and fix it.
use super::diff::{Change, diff};
use crate::windows::kit::{self, Flow, Kind, Look, Text, Tint, fill, fit};
use crate::windows::ui::{Interface, Kept, act, later};
use crate::windows::window::dialog_buttons;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};

const LONGEST: usize = 12_000;

pub struct Scratchpad {
    pub view: Retained<NSScrollView>,
    pub source: Retained<kit::Area>,
    pub output: Retained<kit::Area>,
    pub status: Retained<NSTextField>,
    pub from_clipboard: Retained<kit::Button>,
    pub copy: Retained<kit::Button>,
    pub use_result: Retained<kit::Button>,
    pub undo: Retained<kit::Button>,
    pub diff: Retained<kit::Button>,
    pub remember: Retained<kit::Button>,
    earlier: RefCell<Vec<(String, String)>>,
    /// The edited text when Herro last looked for a correction in it.
    baseline: RefCell<String>,
    scope: RefCell<String>,
    /// Counts edits, so only a pause in typing starts a look.
    edits: Cell<u64>,
}

fn from_clipboard(ui: &Interface) {
    // SAFETY: a constant string that AppKit exports.
    let text = ui.board().stringForType(unsafe { NSPasteboardTypeString });
    let text: String = text
        .map(|text| text.to_string())
        .unwrap_or_default()
        .chars()
        .take(LONGEST)
        .collect();
    let page = &ui.window().scratchpad;
    if text.is_empty() {
        return page.say("The clipboard has no text.");
    }
    page.present(&Kept {
        raw: text.clone(),
        text,
        scope: "global".into(),
        ..Kept::default()
    });
}

/// Offer to remember a single corrected word, a moment after the last edit.
fn edited(ui: &Interface) {
    let edits = &ui.window().scratchpad.edits;
    edits.set(edits.get() + 1);
    let this = edits.get();
    later(1.2, move |ui| {
        if ui.window().scratchpad.edits.get() == this {
            look_for_correction(ui);
        }
    });
}

pub fn look_for_correction(ui: &Interface) {
    let page = &ui.window().scratchpad;
    let after = kit::area_text(&page.output);
    let before = page.baseline.replace(after.clone());
    if before.is_empty() || before == after {
        return;
    }
    let scope = page.scope.borrow().clone();
    let args = json!({"before":before,"after":after});
    ui.request("text.correction_pair", args, move |ui, result| {
        if kit::area_text(&ui.window().scratchpad.output) != after {
            return;
        }
        match result {
            Ok(Value::Array(pair)) if pair.len() == 2 => ui.change(
                "learning.propose",
                json!({"old":pair[0],"new":pair[1],"scope":scope}),
            ),
            Ok(_) => {}
            Err(error) => ui.error(&error),
        }
    });
}

fn show_diff(ui: &Interface) {
    let page = &ui.window().scratchpad;
    let parts = diff(&kit::area_text(&page.source), &kit::area_text(&page.output));
    let text = NSMutableAttributedString::new();
    for (kind, part) in &parts {
        let start = text.length();
        text.appendAttributedString(&kit::attributed(part, Text::Body, None));
        let range = NSRange::new(start, text.length() - start);
        let tint = match kind {
            Change::Same => continue,
            Change::Added => Tint::Added,
            Change::Removed => Tint::Removed,
        };
        // SAFETY: each value has the type its key expects, the range is inside
        // the text, and the keys are constants that AppKit exports.
        unsafe {
            text.addAttribute_value_range(NSBackgroundColorAttributeName, &kit::color(tint), range);
            if *kind == Change::Removed {
                let line = NSNumber::new_isize(NSUnderlineStyle::Single.0);
                text.addAttribute_value_range(NSStrikethroughStyleAttributeName, &line, range);
            }
        }
    }
    let (view, area) = kit::area("Changes", 300.0, false);
    // SAFETY: the storage belongs to this view, on the main thread.
    if let Some(storage) = unsafe { view.textStorage() } {
        storage.setAttributedString(&text);
    }
    let about = if parts.iter().all(|(kind, _)| *kind == Change::Same) {
        "The two texts are the same."
    } else {
        "Removed words are struck out. New words are marked in green."
    };
    let done = kit::button("Done", Kind::Primary, act(|ui| ui.window().close_sheet()));
    done.setKeyEquivalent(&NSString::from_str("\r"));
    let space = kit::column(0.0, Vec::new());
    ui.window().open_sheet(
        ui.on_screen(),
        "Changes",
        720.0,
        vec![
            fit(&kit::label(about, Text::Muted)),
            fit(&area),
            fit(&kit::row(8.0, vec![fill(&space), fit(&done)])),
        ],
    );
}

fn remember(ui: &Interface) {
    let (wrong, wrong_box) = kit::input("What was heard incorrectly?");
    let (right, right_box) = kit::input("Correct word or phrase");
    let buttons = dialog_buttons("Remember", Kind::Primary, move |ui| {
        let clean = |field: &NSTextField| kit::value(field).trim().to_owned();
        let (wrong, right) = (clean(&wrong), clean(&right));
        let page = &ui.window().scratchpad;
        ui.window().close_sheet();
        if wrong.is_empty() || right.is_empty() || wrong.to_lowercase() == right.to_lowercase() {
            return page.say("Nothing to remember. Enter two different spellings.");
        }
        if wrong.chars().count().max(right.chars().count()) > 120 {
            return page.say("Use a word or short phrase, up to 120 characters.");
        }
        page.say("Saving correction…");
        ui.add_to_dictionary(&right, &wrong, |ui, result| {
            ui.window().scratchpad.say(match &result {
                Ok(()) => "Correction added to your local dictionary.",
                Err(error) => error,
            });
        });
    });
    ui.window().open_sheet(
        ui.on_screen(),
        "Remember correction",
        440.0,
        vec![wrong_box, right_box, fit(&buttons)],
    );
}

impl Scratchpad {
    pub fn new() -> Self {
        let (source, source_box) = kit::area("Original text", 96.0, true);
        let (output, output_box) = kit::area("Edited text", 96.0, true);
        kit::on_area_edit(&output, act(edited));
        let clipboard = kit::button("From clipboard", Kind::Ghost, act(from_clipboard));
        let copy = kit::button(
            "Copy result",
            Kind::Normal,
            act(|ui| {
                let page = &ui.window().scratchpad;
                let text = kit::area_text(&page.output);
                if !text.is_empty() {
                    ui.copy(&text);
                    page.say("Result copied.");
                }
            }),
        );
        let use_result = kit::button(
            "Use as original",
            Kind::Ghost,
            act(|ui| {
                let page = &ui.window().scratchpad;
                page.remember_state();
                kit::set_area_text(&page.source, &kit::area_text(&page.output));
            }),
        );
        let undo = kit::button("Undo", Kind::Ghost, act(|ui| ui.window().scratchpad.undo()));
        let diff = kit::button("View changes", Kind::Ghost, act(show_diff));
        let remember = kit::button("Remember correction", Kind::Ghost, act(remember));
        let status = kit::label("All processing stays on this Mac.", Text::Muted);
        let buttons = kit::stack(
            Flow::Wrap,
            Look::Plain,
            6.0,
            (0.0, 0.0, 0.0),
            vec![
                fit(&copy),
                fit(&use_result),
                fit(&undo),
                fit(&diff),
                fit(&remember),
            ],
        );
        let head = kit::row(
            8.0,
            vec![
                fill(&kit::label("Scratchpad", Text::Title)),
                fit(&clipboard),
            ],
        );
        let view = kit::page(
            10.0,
            vec![
                fit(&head),
                fit(&kit::label(
                    "Review and edit dictation here. The original stays available.",
                    Text::Muted,
                )),
                fill(&source_box),
                fill(&output_box),
                fit(&buttons),
                fit(&status),
            ],
        );
        Self {
            view,
            source,
            output,
            status,
            from_clipboard: clipboard,
            copy,
            use_result,
            undo,
            diff,
            remember,
            earlier: RefCell::default(),
            baseline: RefCell::default(),
            scope: RefCell::new("global".into()),
            edits: Cell::new(0),
        }
    }

    fn say(&self, text: &str) {
        kit::set_text(&self.status, text);
    }

    /// The user is typing here, so nothing else may replace the text.
    pub fn in_use(&self) -> bool {
        kit::has_focus(&self.source) || kit::has_focus(&self.output)
    }

    fn remember_state(&self) {
        let mut earlier = self.earlier.borrow_mut();
        earlier.push((kit::area_text(&self.source), kit::area_text(&self.output)));
        if earlier.len() > 50 {
            earlier.remove(0);
        }
    }

    fn set(&self, source: &str, output: &str) {
        *self.baseline.borrow_mut() = output.to_owned();
        kit::set_area_text(&self.source, source);
        kit::set_area_text(&self.output, output);
    }

    /// Show a dictation. Undo brings back what was here before.
    pub fn present(&self, kept: &Kept) {
        self.remember_state();
        *self.scope.borrow_mut() = kept.scope.clone();
        self.set(&kept.raw, &kept.text);
        self.say(if kept.message.is_empty() {
            "Original and edited text are ready for review."
        } else {
            &kept.message
        });
    }

    fn undo(&self) {
        let earlier = self.earlier.borrow_mut().pop();
        if let Some((source, output)) = earlier {
            self.set(&source, &output);
            self.say("Went back one step.");
        }
    }
}
