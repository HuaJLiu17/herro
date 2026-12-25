//! Snippets: say a trigger, and Herro inserts saved text.
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit};
use crate::windows::ui::{Interface, act};
use objc2::rc::Retained;
use objc2_app_kit::{NSScrollView, NSTextField};
use serde_json::{Value, json};
use std::cell::Cell;

pub struct Snippets {
    pub view: Retained<NSScrollView>,
    pub trigger: Retained<kit::Input>,
    pub text: Retained<kit::Area>,
    pub save: Retained<kit::Button>,
    pub new: Retained<kit::Button>,
    pub note: Retained<NSTextField>,
    pub rows: kit::List,
    /// The snippet being edited, or none for a new one.
    editing: Cell<Option<i64>>,
}

fn row(snippet: &Value) -> Retained<kit::Stack> {
    let part = |key: &str| snippet[key].as_str().unwrap_or("").to_owned();
    let (trigger, text) = (part("trigger"), part("text"));
    let id = snippet["id"].as_i64();
    let title = kit::label(&trigger, Text::Heading);
    let body = kit::label(&text, Text::Muted);
    // A long snippet is a preview here. Edit shows all of it.
    body.setMaximumNumberOfLines(8);
    let name = trigger.clone();
    let edit = kit::button(
        "Edit",
        Kind::Ghost,
        act(move |ui| {
            let page = &ui.window().snippets;
            page.editing.set(id);
            kit::set_value(&page.trigger, &trigger);
            kit::set_area_text(&page.text, &text);
            kit::focus(&page.text);
        }),
    );
    let delete = kit::button(
        "Delete",
        Kind::Ghost,
        act(move |ui| {
            ui.window().confirm(
                ui.on_screen(),
                "Delete snippet",
                &format!("Delete “{name}”?"),
                "Delete",
                move |ui| {
                    let editing = &ui.window().snippets.editing;
                    if editing.get() == id {
                        // Saving again then makes a new snippet.
                        editing.set(None);
                    }
                    ui.change("store.delete_snippet", json!({"entry_id":id}));
                },
            );
        }),
    );
    kit::stack(
        Flow::Column,
        Look::Card,
        4.0,
        (8.0, 16.0, 14.0),
        vec![
            fit(&kit::row(4.0, vec![fill(&title), fit(&edit), fit(&delete)])),
            fit(&body),
        ],
    )
}

fn save(ui: &Interface) {
    let page = &ui.window().snippets;
    let trigger = kit::value(&page.trigger);
    let text = kit::area_text(&page.text);
    page.say("Saving snippet…");
    // A double click must not save it twice.
    page.save.setEnabled(false);
    let args = json!({"trigger":trigger,"text":text,"entry_id":page.editing.get()});
    ui.request("store.save_snippet", args, move |ui, result| {
        let page = &ui.window().snippets;
        page.save.setEnabled(true);
        match result {
            Ok(_) => {
                page.say("Snippet saved on this Mac.");
                // Keep what the user typed since.
                if kit::value(&page.trigger) == trigger && kit::area_text(&page.text) == text {
                    page.reset();
                }
                ui.refresh();
            }
            Err(error) if error.contains("UNIQUE") => page.say("That trigger already exists."),
            Err(error) => page.say(&error),
        }
    });
}

impl Snippets {
    pub fn new() -> Self {
        let (trigger, trigger_box) = kit::input("Trigger, such as my work signature");
        let (text, text_box) = kit::area("Text to insert", 120.0, true);
        let save = kit::button("Save snippet", Kind::Normal, act(save));
        let new = kit::button(
            "New",
            Kind::Ghost,
            act(|ui| {
                let page = &ui.window().snippets;
                page.reset();
                page.say("");
            }),
        );
        let note = kit::label("", Text::Muted);
        note.setHidden(true);
        let rows = kit::List::new(Look::Plain, 10.0);
        let about = kit::label(
            "Speak a distinctive trigger to insert an address, signature or other saved text. \
             Expansions keep their exact wording and line breaks.",
            Text::Muted,
        );
        let view = kit::page(
            12.0,
            vec![
                fit(&kit::label("Snippets", Text::Title)),
                fit(&about),
                trigger_box,
                fit(&text_box),
                fit(&kit::wrap(8.0, vec![fit(&save), fit(&new)])),
                fit(&note),
                fit(&rows.stack),
            ],
        );
        Self {
            view,
            trigger,
            text,
            save,
            new,
            note,
            rows,
            editing: Cell::new(None),
        }
    }

    fn say(&self, text: &str) {
        kit::set_text(&self.note, text);
        kit::set_hidden(&self.note, text.is_empty());
    }

    fn reset(&self) {
        self.editing.set(None);
        kit::set_value(&self.trigger, "");
        kit::set_area_text(&self.text, "");
    }

    pub fn render(&self, ui: &Interface) {
        self.rows.update(&ui.model().snippets, row);
    }
}
