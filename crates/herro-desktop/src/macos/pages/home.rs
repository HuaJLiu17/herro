//! Home: how to dictate, a few numbers, and the history.
use crate::windows::keys;
use crate::windows::kit::{self, Flow, Kind, Look, Text, fill, fit, wide};
use crate::windows::ui::{Interface, Kept, act};
use objc2::rc::{Retained, Weak};
use objc2_app_kit::{NSScrollView, NSTextField};
use objc2_foundation::{NSDate, NSString, NSTimeZone};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// `store.rs` counts the minutes saved against this typing speed.
const TYPING_WPM: u32 = 80;
const NUMBERS: [(&str, &str); 4] = [
    ("words", "words dictated"),
    ("wpm", "average wpm"),
    ("sessions", "dictations"),
    ("saved_min", "minutes saved*"),
];

pub struct Home {
    pub view: Retained<NSScrollView>,
    hint: Retained<NSTextField>,
    numbers: Vec<Retained<NSTextField>>,
    pub search: Retained<kit::Input>,
    pub rows: kit::List,
    empty: Retained<NSTextField>,
    pub older: Retained<kit::Button>,
}

const WEEKDAYS: [&str; 7] = [
    "THURSDAY",
    "FRIDAY",
    "SATURDAY",
    "SUNDAY",
    "MONDAY",
    "TUESDAY",
    "WEDNESDAY",
];
const MONTHS: [&str; 12] = [
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
    "DECEMBER",
];

/// Month and day of a day counted from January 1, 1970.
fn month_and_day(days: i64) -> (usize, i64) {
    // Howard Hinnant's calendar arithmetic, with years that start in March.
    let day_of_era = (days + 719_468).rem_euclid(146_097);
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    (((month + 2) % 12) as usize, day)
}

/// The heading for a day. Both times are local seconds since 1970.
fn day_name(created: f64, now: f64) -> String {
    let day = |seconds: f64| (seconds / 86_400.0).floor() as i64;
    let (created, today) = (day(created), day(now));
    match today - created {
        0 => "TODAY".into(),
        1 => "YESTERDAY".into(),
        _ => {
            let (month, date) = month_and_day(created);
            let weekday = WEEKDAYS[created.rem_euclid(7) as usize];
            format!("{weekday}, {} {date}", MONTHS[month])
        }
    }
}

/// A local time such as "1:05 PM".
fn clock(local: f64) -> String {
    let minutes = (local.rem_euclid(86_400.0) / 60.0) as u32;
    let (hour, minute) = (minutes / 60, minutes % 60);
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// Universal time to local time, with the summer time of that day.
fn local(seconds: f64) -> f64 {
    let date = NSDate::dateWithTimeIntervalSince1970(seconds);
    seconds + NSTimeZone::localTimeZone().secondsFromGMTForDate(&date) as f64
}

/// 12345 as "12,345".
fn grouped(number: i64) -> String {
    let digits = number.to_string();
    let mut result = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

fn facts(entry: &Value) -> String {
    let number = |key: &str| entry[key].as_f64();
    let spoken = match number("speech") {
        Some(speech) => format!("{speech:.1}s speech"),
        None => format!("{:.1}s audio", number("duration").unwrap_or(0.0)),
    };
    let wait = number("latency").unwrap_or(0.0);
    // A line may break after a dot, never before it.
    let mut facts = format!("{spoken}\u{a0}\u{a0}·  {wait:.2}s to text");
    if let Some(app) = entry["app"].as_str().filter(|app| !app.is_empty()) {
        facts.push_str(&format!("\u{a0}\u{a0}·  {app}"));
    }
    facts
}

fn row(value: &Value) -> Retained<kit::Stack> {
    if let Some(day) = value.as_str() {
        let day = kit::label(day, Text::Day);
        return kit::stack(
            Flow::Column,
            Look::Plain,
            0.0,
            (16.0, 16.0, 6.0),
            vec![fit(&day)],
        );
    }
    let text = value["text"].as_str().unwrap_or("").to_owned();
    let raw = value["raw"].as_str().unwrap_or("").to_owned();
    let id = value["id"].clone();
    let time = kit::label(
        &clock(local(value["created"].as_f64().unwrap_or(0.0))),
        Text::Meta,
    );
    let body = kit::label(&text, Text::Body);
    body.setSelectable(true);

    let copy = kit::button("Copy", Kind::Ghost, || {});
    let button = Weak::from_retained(&copy);
    let copied = text.clone();
    kit::on_action(
        &copy,
        act(move |ui| {
            ui.copy(&copied);
            if let Some(button) = button.load() {
                button.flash("Copied");
            }
        }),
    );
    let heard = raw.clone();
    let review = kit::button(
        "Review",
        Kind::Ghost,
        act(move |ui| {
            ui.review(&Kept {
                raw: heard.clone(),
                text: text.clone(),
                scope: "global".into(),
                ..Kept::default()
            });
        }),
    );
    let delete = kit::button(
        "Delete",
        Kind::Ghost,
        act(move |ui| ui.change("store.delete_history", json!({"item_id":id}))),
    );
    let line = vec![
        fill(&kit::label(&facts(value), Text::Meta)),
        fit(&copy),
        fit(&review),
        fit(&delete),
    ];
    let words = kit::column(6.0, vec![fit(&body), fit(&kit::row(0.0, line))]);
    let mut beside = vec![fit(&time)];
    if value["corrected"] == true {
        let chip = kit::label("corrected", Text::Chip);
        chip.setToolTip(Some(&NSString::from_str(&format!("Heard: {raw}"))));
        let chip = kit::stack(
            Flow::Row,
            Look::Chip,
            0.0,
            (2.0, 7.0, 2.0),
            vec![fit(&chip)],
        );
        beside.push(fit(&kit::wrap(0.0, vec![fit(&chip)])));
    }
    let content = kit::stack(
        Flow::RowTop,
        Look::Plain,
        16.0,
        (14.0, 16.0, 8.0),
        vec![wide(&kit::column(8.0, beside), 76.0), fill(&words)],
    );
    let rule = kit::stack(Flow::Row, Look::Rule, 0.0, (0.0, 0.0, 0.0), Vec::new());
    kit::column(0.0, vec![fit(&content), kit::tall(&rule, 1.0)])
}

impl Home {
    pub fn new() -> Self {
        let hint = kit::label("", Text::Body);
        let hint_card = kit::stack(
            Flow::Column,
            Look::Quiet,
            0.0,
            (12.0, 16.0, 12.0),
            vec![fit(&hint)],
        );
        let numbers: Vec<_> = NUMBERS
            .iter()
            .map(|_| kit::label("0", Text::Number))
            .collect();
        let blocks = numbers
            .iter()
            .zip(NUMBERS)
            .map(|(number, (_, name))| {
                fit(&kit::column(
                    2.0,
                    vec![fit(number), fit(&kit::label(name, Text::Caption))],
                ))
            })
            .collect();
        let grid = kit::stack(Flow::Grid, Look::Plain, 16.0, (0.0, 0.0, 0.0), blocks);
        let note = format!("*compared with typing at {TYPING_WPM} words per minute");
        let stats = kit::stack(
            Flow::Column,
            Look::Quiet,
            16.0,
            (22.0, 24.0, 22.0),
            vec![fit(&grid), fit(&kit::label(&note, Text::Meta))],
        );
        let (search, search_box) = kit::input("Search history");
        kit::on_edit(&search, act(|ui| ui.search_soon()));
        kit::on_action(&search, act(|ui| ui.search()));
        let head = kit::row(
            12.0,
            vec![
                fill(&kit::label("History", Text::Heading)),
                search_box.with_width(240.0),
            ],
        );
        let rows = kit::List::new(Look::List, 0.0);
        let empty = kit::label("", Text::Muted);
        let older = kit::button("Show older", Kind::Normal, act(|ui| ui.show_older()));
        let history = kit::column(
            14.0,
            vec![
                fit(&head),
                fit(&empty),
                fit(&rows.stack),
                fit(&kit::wrap(0.0, vec![fit(&older)])),
            ],
        );
        let sides = kit::stack(
            Flow::Sides,
            Look::Plain,
            24.0,
            (0.0, 0.0, 0.0),
            vec![fill(&history), wide(&stats, 250.0)],
        );
        let view = kit::page(
            22.0,
            vec![
                fit(&kit::label("Welcome back", Text::Title)),
                fit(&hint_card),
                fit(&sides),
            ],
        );
        Self {
            view,
            hint,
            numbers,
            search,
            rows,
            empty,
            older,
        }
    }

    pub fn query(&self) -> String {
        kit::value(&self.search).trim().to_owned()
    }

    pub fn render(&self, ui: &Interface) {
        let model = ui.model();
        let key = keys::label(model.settings["hotkey"].as_str().unwrap_or(""));
        let key = format!("[ {key} ]");
        kit::set_parts(
            &self.hint,
            &[
                ("Hold ", false),
                (&key, true),
                (
                    " anywhere and speak, then let go to paste. Double-tap ",
                    false,
                ),
                (&key, true),
                (" for hands-free, then press it again to finish. ", false),
                ("Esc", true),
                (" cancels.", false),
            ],
        );
        for (label, (name, _)) in self.numbers.iter().zip(NUMBERS) {
            kit::set_text(label, &grouped(model.stats[name].as_i64().unwrap_or(0)));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |time| local(time.as_secs_f64()));
        let mut values = Vec::with_capacity(model.history.len() + 8);
        let mut last = String::new();
        for entry in &model.history {
            let day = day_name(local(entry["created"].as_f64().unwrap_or(0.0)), now);
            if day != last {
                values.push(json!(day));
                last = day;
            }
            values.push(entry.clone());
        }
        self.rows.update(&values, row);
        kit::set_hidden(&self.rows.stack, values.is_empty());
        kit::set_hidden(&self.empty, !values.is_empty());
        kit::set_text(
            &self.empty,
            if model.query.is_empty() {
                "Your dictations will show up here."
            } else {
                "Nothing matches that search."
            },
        );
        kit::set_hidden(&self.older, !model.older);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f64 = 86_400.0;

    #[test]
    fn days_are_named_from_today_backwards() {
        // December 25, 2026 was a Friday, 20,812 days after January 1, 1970.
        let now = 20_812.0 * DAY + 50_000.0;
        assert_eq!(day_name(now, now), "TODAY");
        assert_eq!(day_name(20_812.0 * DAY, now), "TODAY");
        assert_eq!(day_name(20_812.0 * DAY - 1.0, now), "YESTERDAY");
        assert_eq!(day_name(now - 2.0 * DAY, now), "WEDNESDAY, DECEMBER 23");
        assert_eq!(day_name(now - 365.0 * DAY, now), "THURSDAY, DECEMBER 25");
        assert_eq!(month_and_day(0), (0, 1));
        // February 29, 2024 and the day after it.
        assert_eq!(month_and_day(19_782), (1, 29));
        assert_eq!(month_and_day(19_783), (2, 1));
    }

    #[test]
    fn times_and_numbers_read_like_a_person_wrote_them() {
        assert_eq!(clock(0.0), "12:00 AM");
        assert_eq!(clock(13.0 * 3600.0 + 5.0 * 60.0), "1:05 PM");
        assert_eq!(clock(12.0 * 3600.0), "12:00 PM");
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(123), "123");
        let entry = json!({"speech":null,"duration":3.04,"latency":0.25,"app":"Notes"});
        assert_eq!(
            facts(&entry),
            "3.0s audio\u{a0}\u{a0}·  0.25s to text\u{a0}\u{a0}·  Notes"
        );
        let entry = json!({"speech":2.0,"duration":3.0,"latency":0.2,"app":""});
        assert_eq!(facts(&entry), "2.0s speech\u{a0}\u{a0}·  0.20s to text");
    }
}
