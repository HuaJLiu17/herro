//! Shows a shortcut and records a new one. Settings and Writing both use it.
use crate::windows::keys;
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit, wide};
use crate::windows::ui::{Interface, Shortcut, act};
use herro_core::hotkey::Hotkey;
use objc2::rc::Retained;
use objc2_app_kit::NSTextField;

/// Caps Lock is missing on purpose. A Mac reports it as a switch, not as a
/// key that is held, so the key helper leaves it out.
const PRESETS: [(&str, &[(&str, &str)]); 2] = [
    (
        "Keys:",
        &[
            ("Right Option", "165"),
            ("Right Control", "163"),
            ("Control + Command", "17+91"),
        ],
    ),
    ("Mouse:", &[("Back button", "5"), ("Forward button", "6")]),
];

pub struct Recorder {
    pub view: Retained<kit::Stack>,
    who: Shortcut,
    caps: kit::List,
    pub change: Retained<kit::Button>,
    pub presets: Vec<Retained<kit::Button>>,
    pub note: Retained<NSTextField>,
}

fn cap(value: &serde_json::Value) -> Retained<kit::Stack> {
    let text = value["text"].as_str().unwrap_or("");
    if value["key"] == true {
        let key = kit::label(text, Text::Key);
        return kit::stack(Flow::Row, Look::Key, 0.0, (4.0, 8.0, 4.0), vec![fit(&key)]);
    }
    kit::row(0.0, vec![fit(&kit::label(text, Text::Muted))])
}

/// What to show in place of the keys, and the advice below them.
fn advice(who: Shortcut, spec: &str) -> String {
    let warning = Hotkey::parse(spec).map_or(String::new(), |hotkey| hotkey.warning());
    if warning.is_empty() {
        let how = match who {
            Shortcut::Restore => "Press it once after a dictation.",
            _ => "Hold to talk, double-tap for hands-free.",
        };
        format!(
            "{how} Any key, combination or mouse side button works. Mouse buttons also reach the \
             app in front."
        )
    } else {
        keys::mac_names(&warning)
    }
}

impl Recorder {
    pub fn new(who: Shortcut) -> Self {
        let caps = kit::List::flowing(6.0);
        let change = kit::button(
            "Change",
            Kind::Normal,
            act(move |ui| {
                if ui.model().capture == Some(who) {
                    ui.end_capture();
                } else {
                    ui.start_capture(who);
                }
            }),
        );
        let mut presets = Vec::new();
        let lines: Vec<_> = PRESETS
            .iter()
            .map(|(title, options)| {
                let choices = options.iter().map(|(name, spec)| {
                    let button =
                        kit::button(name, Kind::Ghost, act(move |ui| ui.set_shortcut(who, spec)));
                    let item = fit(&button);
                    presets.push(button);
                    item
                });
                let choices = kit::wrap(2.0, choices.collect());
                let title = kit::label(title, Text::Meta);
                // Level with the first line of choices.
                let title = kit::stack(
                    Flow::Column,
                    Look::Plain,
                    0.0,
                    (9.0, 0.0, 0.0),
                    vec![fit(&title)],
                );
                kit::stack(
                    Flow::RowTop,
                    Look::Plain,
                    4.0,
                    (0.0, 0.0, 0.0),
                    vec![wide(&title, 44.0), fill(&choices)],
                )
            })
            .collect();
        let note = kit::label("", Text::Meta);
        let mut items = vec![fit(&kit::row(
            8.0,
            vec![fill(&caps.stack), wide(&change, 90.0)],
        ))];
        items.extend(lines.iter().map(|line| fit(line)));
        items.push(fit(&note));
        Self {
            view: kit::column(6.0, items),
            who,
            caps,
            change,
            presets,
            note,
        }
    }

    pub fn render(&self, ui: &Interface) {
        let model = ui.model();
        let spec = if self.who == Shortcut::Restore {
            &model.settings["quick_shortcuts"]["restore"]
        } else {
            &model.settings["hotkey"]
        };
        let spec = spec.as_str().unwrap_or("");
        let listening = model.capture == Some(self.who);
        let keys = match (listening, model.capture_keys.as_str()) {
            (true, "") => "Press your shortcut…".to_owned(),
            (true, keys) => keys.to_owned(),
            (false, _) if spec.is_empty() => "Disabled".to_owned(),
            (false, _) => keys::label(spec),
        };
        let words = (listening && model.capture_keys.is_empty()) || (!listening && spec.is_empty());
        let mut caps = Vec::new();
        for (place, name) in keys.split(" + ").enumerate() {
            if place > 0 {
                // The number keeps repeated plus signs apart.
                caps.push(serde_json::json!({"text":"+","place":place}));
            }
            caps.push(serde_json::json!({"text":name,"key":!words}));
        }
        self.caps.update(&caps, cap);
        self.change
            .rename(if listening { "Cancel" } else { "Change" });
        self.change.set_kind(if listening {
            Kind::Primary
        } else {
            Kind::Normal
        });
        let problem = match &model.capture_problem {
            Some((who, problem)) if *who == self.who => Some(problem),
            _ => None,
        };
        kit::set_text(
            &self.note,
            &match (listening, problem) {
                (true, _) => "Press the key, combination or mouse side button you want, then let \
                              go. Esc cancels."
                    .to_owned(),
                (_, Some(problem)) => format!("⚠ {problem}"),
                _ => advice(self.who, spec),
            },
        );
    }
}
