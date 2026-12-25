//! Writing: how dictation is cleaned up, per app, and what Herro has learned.
use super::shortcut::Recorder;
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit, wide};
use crate::windows::ui::{Interface, Shortcut, act};
use objc2::rc::Retained;
use objc2_app_kit::{NSScrollView, NSTextField};
use serde_json::{Value, json};
use std::cell::RefCell;

const STYLES: [(&str, &str); 2] = [("Standard cleanup", "natural"), ("Verbatim", "verbatim")];
const CHECKS: [(&str, &str); 4] = [
    (
        "ai_context",
        "Read the active field for correction learning and app or site vocabulary",
    ),
    (
        "auto_paste",
        "Paste dictation automatically\nOtherwise review it in Scratchpad",
    ),
    (
        "richer_context",
        "Use active-window labels and website cues for richer context",
    ),
    (
        "learn_corrections",
        "Learn corrections with an auto-accept countdown and Deny button",
    ),
];

pub struct Writing {
    pub view: Retained<NSScrollView>,
    pub status: Retained<NSTextField>,
    pub checks: Vec<Retained<kit::Button>>,
    pub style: Retained<kit::Popup>,
    pub countdown: Retained<kit::Input>,
    pub save: Retained<kit::Button>,
    pub app: Retained<kit::Input>,
    pub app_style: Retained<kit::Popup>,
    pub save_app: Retained<kit::Button>,
    pub apps: kit::List,
    pub restore: Recorder,
    pub disable: Retained<kit::Button>,
    pub learned: kit::List,
    no_learned: Retained<NSTextField>,
    /// The saved preferences the form last showed. A control that differs from
    /// them holds an unsaved edit.
    shown: RefCell<Value>,
}

fn app_row(entry: &Value) -> Retained<kit::Stack> {
    let app = entry["app"].as_str().unwrap_or("").to_owned();
    let style = STYLES
        .iter()
        .find(|(_, value)| entry["style"] == *value)
        .map_or("", |(name, _)| name);
    let title = kit::label(&format!("{app}  ·  {style}"), Text::Body);
    let remove = kit::button(
        "Remove",
        Kind::Ghost,
        act(move |ui| change_app(ui, &app, None)),
    );
    kit::row(8.0, vec![fill(&title), fit(&remove)])
}

fn learned_row(term: &Value) -> Retained<kit::Stack> {
    let part = |index: usize| term[index].as_str().unwrap_or("");
    let scope = match part(1) {
        "global" => "All apps",
        scope => scope,
    };
    let text = format!("{scope}: {} → {}", part(3), part(2));
    let id = term[0].clone();
    let forget = kit::button(
        "Forget",
        Kind::Ghost,
        act(move |ui| ui.change("store.forget_term", json!({"term_id":id}))),
    );
    kit::row(
        8.0,
        vec![fill(&kit::label(&text, Text::Body)), fit(&forget)],
    )
}

/// Save or remove the cleanup mode of one app.
fn change_app(ui: &Interface, app: &str, style: Option<&str>) {
    let mut styles = ui.model().settings["app_styles"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    match style {
        Some(style) => styles.insert(app.to_owned(), json!(style)),
        None => styles.shift_remove(app),
    };
    let app = app.to_owned();
    ui.update_settings(json!({"app_styles":styles}), move |ui, result| {
        let field = &ui.window().writing.app;
        if result.is_ok() && casefolded(field) == app {
            kit::set_value(field, "");
        }
    });
}

fn casefolded(field: &NSTextField) -> String {
    herro_core::context::casefold(kit::value(field).trim())
}

fn save_app(ui: &Interface) {
    let page = &ui.window().writing;
    let app = casefolded(&page.app);
    if app.is_empty() {
        return kit::focus(&page.app);
    }
    change_app(ui, &app, Some(&page.app_style.chosen()));
}

fn save(ui: &Interface) {
    let page = &ui.window().writing;
    let Some(countdown) = page.seconds() else {
        page.say("The countdown takes a number from 5 to 60.");
        return kit::focus(&page.countdown);
    };
    let mut changes = page.edited();
    changes["learning_countdown"] = json!(countdown);
    page.say("Saving writing preferences…");
    ui.update_settings(changes, |ui, result| {
        ui.window().writing.say(match &result {
            Ok(()) => "Preferences saved.",
            Err(error) => error,
        });
    });
}

impl Writing {
    pub fn new() -> Self {
        let checks: Vec<_> = CHECKS
            .iter()
            .map(|(_, title)| kit::button(title, Kind::Check, || {}))
            .collect();
        let style = kit::popup("Cleanup mode", &STYLES, || {});
        let (countdown, countdown_box) = kit::input("Correction countdown in seconds");
        // Too narrow for its hint, and the words beside it say the same.
        countdown.setPlaceholderAttributedString(None);
        let line = |name: &str, item: kit::Item| {
            fit(&kit::row(
                16.0,
                vec![wide(&kit::label(name, Text::Body), 180.0), item],
            ))
        };
        let save_button = kit::button("Save writing preferences", Kind::Normal, act(save));
        let form = kit::card(
            12.0,
            vec![
                fit(&checks[0]),
                fit(&checks[1]),
                line("Cleanup mode", wide(&style, 240.0)),
                fit(&checks[2]),
                fit(&checks[3]),
                line(
                    "Correction countdown",
                    fit(&kit::row(
                        10.0,
                        vec![
                            countdown_box.with_width(64.0),
                            fit(&kit::label("seconds", Text::Body)),
                        ],
                    )),
                ),
                fit(&kit::wrap(0.0, vec![fit(&save_button)])),
            ],
        );
        let status = kit::label("", Text::Muted);
        status.setHidden(true);
        let (app, app_box) = kit::input("App or app|window text");
        kit::on_action(&app, act(save_app));
        let app_style = kit::popup("Cleanup mode for this app", &STYLES, || {});
        let save_app = kit::button("Save app mode", Kind::Normal, act(save_app));
        let apps = kit::List::new(Look::Plain, 2.0);
        let restore = Recorder::new(Shortcut::Restore);
        let disable = kit::button(
            "Disable shortcut",
            Kind::Ghost,
            act(|ui| ui.set_shortcut(Shortcut::Restore, "")),
        );
        let restore_card = kit::card(
            6.0,
            vec![
                fit(&restore.view),
                fit(&kit::wrap(0.0, vec![fit(&disable)])),
            ],
        );
        let learned = kit::List::new(Look::Plain, 2.0);
        let no_learned = kit::label("Nothing learned yet.", Text::Muted);
        let modes = "Use outlook, chrome|gmail, site:gmail, or category:email / work_chat / \
                     personal_chat / document.";
        let view = kit::page(
            14.0,
            vec![
                fit(&kit::label("Writing", Text::Title)),
                fit(&kit::label(
                    "Standard cleanup, snippets and correction learning stay on this Mac.",
                    Text::Muted,
                )),
                fit(&form),
                fit(&status),
                fit(&kit::label(
                    "Cleanup modes for different apps",
                    Text::Heading,
                )),
                fit(&kit::label(modes, Text::Muted)),
                fit(&kit::stack(
                    Flow::Row,
                    Look::Plain,
                    10.0,
                    (0.0, 0.0, 0.0),
                    vec![app_box.growing(), wide(&app_style, 180.0), fit(&save_app)],
                )),
                fit(&apps.stack),
                fit(&kit::label("Restore original shortcut", Text::Heading)),
                fit(&kit::label(
                    "Puts back the words exactly as you said them, right after a dictation.",
                    Text::Muted,
                )),
                fit(&restore_card),
                fit(&kit::label("Learned terms", Text::Heading)),
                fit(&no_learned),
                fit(&learned.stack),
            ],
        );
        Self {
            view,
            status,
            checks,
            style,
            countdown,
            save: save_button,
            app,
            app_style,
            save_app,
            apps,
            restore,
            disable,
            learned,
            no_learned,
            shown: RefCell::default(),
        }
    }

    fn say(&self, text: &str) {
        kit::set_text(&self.status, text);
        kit::set_hidden(&self.status, text.is_empty());
    }

    /// The countdown, if the field holds a number the core accepts.
    fn seconds(&self) -> Option<i64> {
        let seconds = kit::value(&self.countdown).trim().parse().ok()?;
        (5..=60).contains(&seconds).then_some(seconds)
    }

    /// What the form says now.
    fn edited(&self) -> Value {
        let mut form = json!({
            "writing_style": self.style.chosen(),
            "learning_countdown": self.seconds(),
        });
        for ((key, _), check) in CHECKS.iter().zip(&self.checks) {
            form[*key] = json!(check.is_on());
        }
        form
    }

    /// Show saved values, except where the user has an unsaved edit.
    fn show_saved(&self, settings: &Value) {
        let edited = self.edited();
        let mut shown = self.shown.borrow_mut();
        let first = shown.is_null();
        let mut fresh = |key: &str| {
            let new = first || (shown[key] == edited[key] && settings[key] != edited[key]);
            shown[key] = settings[key].clone();
            new
        };
        for ((key, _), check) in CHECKS.iter().zip(&self.checks) {
            if fresh(key) {
                check.set_on(settings[*key] == true);
            }
        }
        if fresh("writing_style") {
            self.style
                .choose(settings["writing_style"].as_str().unwrap_or("natural"));
        }
        if fresh("learning_countdown") {
            let seconds = settings["learning_countdown"].as_f64().unwrap_or(10.0);
            kit::set_value(&self.countdown, &format!("{seconds:.0}"));
        }
    }

    pub fn render(&self, ui: &Interface) {
        let model = ui.model();
        if !ui.is_saving() && model.settings.is_object() {
            self.show_saved(&model.settings);
        }
        let apps: Vec<Value> = model.settings["app_styles"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(app, style)| json!({"app":app,"style":style}))
            .collect();
        self.apps.update(&apps, app_row);
        kit::set_hidden(&self.apps.stack, apps.is_empty());
        self.restore.render(ui);
        let off = model.settings["quick_shortcuts"]["restore"]
            .as_str()
            .is_none_or(str::is_empty);
        kit::set_hidden(&self.disable, off);
        self.learned.update(&model.learned, learned_row);
        kit::set_hidden(&self.no_learned, !model.learned.is_empty());
    }
}
