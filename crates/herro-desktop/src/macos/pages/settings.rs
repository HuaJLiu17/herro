//! Settings. Every choice is saved at once, on its own.
use super::shortcut::Recorder;
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit, wide};
use crate::windows::ui::{Interface, PERMISSIONS, Shortcut, act, has_permission};
use objc2::rc::Retained;
use objc2_app_kit::{NSScrollView, NSTextField};
use serde_json::json;

const APPEARANCES: [(&str, &str); 3] = [("System", "system"), ("Light", "light"), ("Dark", "dark")];
const MODELS: [(&str, &str); 2] = [
    ("Apple's newer model (recommended)", "apple_speech"),
    (
        "Apple's older model (listens for dictionary names)",
        "apple_dictation",
    ),
];
const DEFAULT_MICROPHONE: (&str, &str) = ("This Mac's default", "");
pub const CHECKS: [(&str, &str); 9] = [
    ("remove_fillers", "Remove filler words (um, uh)"),
    ("trailing_space", "Add a space after each dictation"),
    (
        "keep_mic_warm",
        "Keep the microphone ready for a minute after each dictation (so the next one never clips \
         the first word)",
    ),
    (
        "smart_target",
        "If I'm not typing in a text field, use the one nearest my mouse pointer",
    ),
    (
        "match_context",
        "Match capitals, punctuation and spacing to the text around the cursor",
    ),
    ("mute_audio", "Mute music and other audio while I dictate"),
    ("restore_clipboard", "Restore my clipboard after pasting"),
    ("sounds", "Play start and stop sounds"),
    ("launch_at_login", "Start Herro when I sign in to this Mac"),
];

pub struct Settings {
    pub view: Retained<NSScrollView>,
    pub shortcut: Recorder,
    pub appearance: Retained<kit::Popup>,
    pub microphone: Retained<kit::Popup>,
    pub speech_model: Retained<kit::Popup>,
    pub checks: Vec<Retained<kit::Button>>,
    permissions: Vec<(Retained<NSTextField>, Retained<kit::Button>)>,
    engine: Retained<NSTextField>,
    pub clear: Retained<kit::Button>,
}

fn save_choice(ui: &Interface, key: &str, popup: &kit::Popup) {
    ui.update_settings(json!({key: popup.chosen()}), |_, _| {});
}

fn clear_history(ui: &Interface) {
    ui.window().confirm(
        ui.on_screen(),
        "Clear history",
        "Delete every saved dictation? This can't be undone.",
        "Clear history",
        |ui| ui.change("store.clear_history", json!({})),
    );
}

impl Settings {
    pub fn new() -> Self {
        let shortcut = Recorder::new(Shortcut::Dictation);
        let appearance = kit::popup(
            "Appearance",
            &APPEARANCES,
            act(|ui| save_choice(ui, "appearance", &ui.window().settings.appearance)),
        );
        let microphone = kit::popup(
            "Microphone",
            &[DEFAULT_MICROPHONE],
            act(|ui| save_choice(ui, "microphone", &ui.window().settings.microphone)),
        );
        let speech_model = kit::popup(
            "Speech model",
            &MODELS,
            act(|ui| save_choice(ui, "speech_model", &ui.window().settings.speech_model)),
        );
        let line = |name: &str, item: kit::Item| {
            let name = kit::label(name, Text::Body);
            let name = kit::stack(
                Flow::Column,
                Look::Plain,
                0.0,
                (8.0, 0.0, 0.0),
                vec![fit(&name)],
            );
            fit(&kit::stack(
                Flow::RowTop,
                Look::Plain,
                20.0,
                (0.0, 0.0, 0.0),
                vec![wide(&name, 140.0), item],
            ))
        };
        let choices = kit::card(
            12.0,
            vec![
                line("Dictation shortcut", fill(&shortcut.view)),
                line("Appearance", fill(&appearance)),
                line("Microphone", fill(&microphone)),
                line("Speech model", fill(&speech_model)),
            ],
        );

        let mut permissions = Vec::new();
        let mut rows = vec![
            fit(&kit::label("Permissions", Text::Heading)),
            fit(&kit::label(
                "macOS asks you to allow these before Herro can hear the shortcut and type for you.",
                Text::Muted,
            )),
        ];
        for (index, (name, _)) in PERMISSIONS.iter().enumerate() {
            let state = kit::label("", Text::Muted);
            let allow = kit::button("Allow…", Kind::Normal, act(move |ui| ui.allow(index)));
            allow.set_spoken(&format!("Allow {name}"));
            rows.push(fit(&kit::row(
                12.0,
                vec![
                    wide(&kit::label(name, Text::Body), 140.0),
                    fill(&state),
                    kit::tall(&allow, 36.0),
                ],
            )));
            permissions.push((state, allow));
        }

        let checks: Vec<_> = CHECKS
            .iter()
            .enumerate()
            .map(|(index, (key, title))| {
                kit::button(
                    title,
                    Kind::Check,
                    act(move |ui| {
                        let on = ui.window().settings.checks[index].is_on();
                        ui.update_settings(json!({*key: on}), |_, _| {});
                    }),
                )
            })
            .collect();

        let engine = kit::label("", Text::Muted);
        let folder = kit::button("Open data folder", Kind::Normal, act(|ui| ui.open_folder()));
        let clear = kit::button("Clear history…", Kind::Danger, act(clear_history));
        let model = kit::card(
            8.0,
            vec![
                fit(&kit::label("Model", Text::Heading)),
                fit(&kit::label(
                    "Speech recognition runs on this Mac with Apple's own model. Audio never \
                     leaves it.",
                    Text::Muted,
                )),
                fit(&engine),
                fit(&kit::wrap(8.0, vec![fit(&folder), fit(&clear)])),
            ],
        );
        let view = kit::page(
            14.0,
            vec![
                fit(&kit::label("Settings", Text::Title)),
                fit(&choices),
                fit(&kit::card(8.0, rows)),
                fit(&kit::card(
                    10.0,
                    checks.iter().map(|check| fit(check)).collect(),
                )),
                fit(&model),
            ],
        );
        Self {
            view,
            shortcut,
            appearance,
            microphone,
            speech_model,
            checks,
            permissions,
            engine,
            clear,
        }
    }

    pub fn show_permissions(&self) {
        for ((state, allow), (name, _)) in self.permissions.iter().zip(PERMISSIONS) {
            let allowed = has_permission(name);
            kit::set_text(
                state,
                if allowed {
                    "Allowed"
                } else {
                    "Not allowed yet"
                },
            );
            kit::set_hidden(allow, allowed);
        }
    }

    pub fn render(&self, ui: &Interface) {
        let model = ui.model();
        self.shortcut.render(ui);
        self.show_permissions();
        kit::set_text(&self.engine, &format!("Status: {}", model.engine));
        // A settings echo must not undo a choice that is still on its way.
        if ui.is_saving() || !model.settings.is_object() {
            return;
        }
        let setting = |key: &str| model.settings[key].as_str().unwrap_or("");
        let saved = setting("microphone");
        let missing = format!("{saved} (not connected)");
        let mut names = vec![DEFAULT_MICROPHONE];
        names.extend(model.microphones.iter().map(|name| (&**name, &**name)));
        if !names.iter().any(|(_, name)| *name == saved) {
            names.push((&missing, saved));
        }
        self.microphone.set_choices(&names);
        self.microphone.choose(saved);
        self.speech_model.choose(setting("speech_model"));
        self.appearance.choose(match setting("appearance") {
            "" => "system",
            mode => mode,
        });
        for ((key, _), check) in CHECKS.iter().zip(&self.checks) {
            check.set_on(model.settings[*key] == true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_a_real_setting() {
        let defaults = crate::settings::defaults();
        assert!(CHECKS.iter().all(|(key, _)| defaults[*key].is_boolean()));
        let offered: Vec<&str> = MODELS.iter().map(|(_, model)| *model).collect();
        assert_eq!(offered, crate::settings::SPEECH_MODELS);
    }
}
