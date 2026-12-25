//! Dictionary: names and jargon, and the spellings that become them.
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit, wide};
use crate::windows::ui::{Interface, act};
use objc2::rc::Retained;
use objc2_app_kit::{NSScrollView, NSTextField};
use objc2_foundation::NSString;
use serde_json::{Value, json};
use std::cell::RefCell;

pub struct Dictionary {
    pub view: Retained<NSScrollView>,
    pub word: Retained<kit::Input>,
    pub aliases: Retained<kit::Input>,
    pub save: Retained<kit::Button>,
    note: Retained<NSTextField>,
    pub sentence: Retained<kit::Input>,
    pub result: Retained<NSTextField>,
    count: Retained<NSTextField>,
    pub rows: kit::List,
    /// The word whose spellings Edit put in the form.
    editing: RefCell<Option<String>>,
}

fn spellings(entry: &Value) -> String {
    let words = entry["sounds_like"].as_array().into_iter().flatten();
    words
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn row(entry: &Value) -> Retained<kit::Stack> {
    let word = entry["word"].as_str().unwrap_or("").to_owned();
    let aliases = spellings(entry);
    let id = entry["id"].clone();
    let risky = entry["risky"].as_str().unwrap_or("");
    let shown = match (aliases.is_empty(), risky.is_empty()) {
        (true, _) => "No other spellings".to_owned(),
        (_, true) => aliases.clone(),
        _ => format!("{aliases}  ⚠"),
    };
    let shown = kit::label(&shown, Text::Muted);
    if !risky.is_empty() {
        shown.setToolTip(Some(&NSString::from_str(&format!(
            "“{risky}” is an ordinary word, so saying it in any sentence becomes “{word}”."
        ))));
    }
    let name = kit::label(&word, Text::Strong);
    let edit = kit::button(
        "Edit",
        Kind::Ghost,
        act(move |ui| {
            let page = &ui.window().dictionary;
            *page.editing.borrow_mut() = Some(word.clone());
            kit::set_value(&page.word, &word);
            kit::set_value(&page.aliases, &aliases);
            kit::focus(&page.aliases);
        }),
    );
    let remove = kit::button(
        "Remove",
        Kind::Ghost,
        act(move |ui| ui.change("store.delete_word", json!({"entry_id":id}))),
    );
    kit::stack(
        Flow::Row,
        Look::Card,
        8.0,
        (8.0, 12.0, 8.0),
        vec![wide(&name, 160.0), fill(&shown), fit(&edit), fit(&remove)],
    )
}

fn save(ui: &Interface) {
    let page = &ui.window().dictionary;
    let word = kit::value(&page.word).trim().to_owned();
    if word.is_empty() {
        return kit::focus(&page.word);
    }
    let aliases = kit::value(&page.aliases);
    // After Edit the form shows every spelling, so it replaces them. Otherwise
    // the word may exist already, and its earlier spellings must stay.
    let editing = page.editing.borrow().clone();
    let replace = editing.is_some_and(|old| old.to_lowercase() == word.to_lowercase());
    let (saved, spellings) = (word.clone(), aliases.clone());
    let done = move |ui: &Interface, result: Result<(), String>| {
        let page = &ui.window().dictionary;
        match result {
            Ok(_) => {
                kit::set_text(&page.note, "");
                // Keep what the user typed since.
                if kit::value(&page.word).trim() == word && kit::value(&page.aliases) == aliases {
                    page.editing.take();
                    kit::set_value(&page.word, "");
                    kit::set_value(&page.aliases, "");
                    kit::focus(&page.word);
                }
                ui.refresh();
            }
            Err(error) => kit::set_text(&page.note, &error),
        }
    };
    if replace {
        let args = json!({"word":saved,"sounds_like":spellings});
        ui.request("store.upsert_word", args, move |ui, result| {
            done(ui, result.map(|_| ()));
        });
    } else {
        ui.add_to_dictionary(&saved, &spellings, done);
    }
}

/// Show what Herro would write for the sentence.
pub fn try_sentence(ui: &Interface) {
    let page = &ui.window().dictionary;
    let text = kit::value(&page.sentence).trim().to_owned();
    kit::set_hidden(&page.result, text.is_empty());
    if text.is_empty() {
        return kit::set_text(&page.result, "");
    }
    let args = {
        let model = ui.model();
        json!({"text":text,"entries":model.words,
            "remove_fillers":model.settings["remove_fillers"]})
    };
    ui.request("text.clean", args, move |ui, result| {
        let page = &ui.window().dictionary;
        // A slow answer to earlier text must not replace a newer one.
        if kit::value(&page.sentence).trim() == text {
            match result {
                Ok(clean) => {
                    let clean = clean.as_str().unwrap_or("").to_owned();
                    kit::set_text(&page.result, &format!("→ {clean}"));
                }
                Err(error) => kit::set_text(&page.result, &error),
            }
        }
    });
}

impl Dictionary {
    pub fn new() -> Self {
        let (word, word_box) = kit::input("Word, e.g. Claude Code");
        let (aliases, aliases_box) = kit::input("Sounds like: cloud code, claw code");
        kit::on_action(&word, act(save));
        kit::on_action(&aliases, act(save));
        let button = kit::button("Save word", Kind::Primary, act(save));
        let note = kit::label("", Text::Muted);
        let form = kit::card(
            10.0,
            vec![
                fit(&kit::row(
                    10.0,
                    vec![word_box.with_width(200.0), aliases_box.growing()],
                )),
                fit(&kit::row(12.0, vec![fit(&button), fill(&note)])),
            ],
        );
        let (sentence, sentence_box) = kit::input("Type a sentence, e.g. “um, I love cloud code”");
        kit::on_edit(&sentence, act(try_sentence));
        let result = kit::label("", Text::Muted);
        result.setHidden(true);
        let tester = kit::card(
            10.0,
            vec![
                fit(&kit::label("Try it", Text::Heading)),
                sentence_box,
                fit(&result),
            ],
        );
        let count = kit::label("", Text::Heading);
        let rows = kit::List::new(Look::Plain, 6.0);
        let about = kit::label(
            "Teach Herro names and jargon. When Herro hears one of the “sounds like” spellings, it \
             writes your word instead. It also fixes the capitals of the word itself. A ⚠ marks a \
             spelling that is also an ordinary word, so it is replaced whenever you say it.",
            Text::Muted,
        );
        let view = kit::page(
            14.0,
            vec![
                fit(&kit::label("Dictionary", Text::Title)),
                fit(&about),
                fit(&form),
                fit(&tester),
                fit(&count),
                fit(&rows.stack),
            ],
        );
        Self {
            view,
            word,
            aliases,
            save: button,
            note,
            sentence,
            result,
            count,
            rows,
            editing: RefCell::default(),
        }
    }

    pub fn render(&self, ui: &Interface) {
        let model = ui.model();
        let values: Vec<Value> = model
            .words
            .iter()
            .map(|entry| {
                let mut entry = entry.clone();
                let found = entry["sounds_like"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|alias| {
                        let alias = alias.as_str()?;
                        model
                            .risky
                            .contains(&alias.to_lowercase())
                            .then(|| alias.to_owned())
                    });
                entry["risky"] = json!(found);
                entry
            })
            .collect();
        let unit = if values.len() == 1 { "word" } else { "words" };
        kit::set_text(&self.count, &format!("{} {unit}", values.len()));
        self.rows.update(&values, row);
    }
}
