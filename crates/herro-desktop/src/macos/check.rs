//! `Herro --ui-check FOLDER`: use the whole interface without showing it.
//!
//! The real core answers, with a real store and settings file in the folder.
//! Only the parts that need the microphone, the keyboard or the desktop get a
//! made-up answer. No window is put on the screen, and copying goes to a
//! private pasteboard, so the check can run while somebody uses the Mac.
use super::kit::{self, Button, Input};
use super::pages::{accuracy::Phase, scratchpad, settings};
use super::ui::{HISTORY_STEP, Interface, Pill, Shortcut, install};
use super::window::{PAGES, Page, main_menu};
use crate::accuracy::Accuracy;
use crate::coordinator::{App, Event, Output};
use crate::store::Store;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Step = fn(&Bench);
type Answer = Result<Value, String>;

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The core and the interface on one thread, one message at a time.
struct Bench {
    ui: Retained<Interface>,
    app: RefCell<App>,
    accuracy: RefCell<Accuracy>,
    store: Store,
    sent: Receiver<Event>,
    output: Output,
    lines: Lines,
    /// Every request since the last `forget`.
    log: RefCell<Vec<Value>>,
    /// Answers for the next requests of an operation, before the usual one.
    planned: RefCell<HashMap<&'static str, Vec<Answer>>>,
    /// An operation whose answers are kept back.
    held: Cell<Option<&'static str>>,
    late: RefCell<Vec<Value>>,
    folder: PathBuf,
}

impl Bench {
    fn answer(&self, op: &str, args: &Value) -> Answer {
        let planned = self
            .planned
            .borrow_mut()
            .get_mut(op)
            .and_then(|answers| (!answers.is_empty()).then(|| answers.remove(0)));
        if let Some(planned) = planned {
            return planned;
        }
        match op {
            "audio.input_devices" => Ok(json!(["MacBook Pro Microphone", "Studio Display"])),
            "windows.ordinary_words" => Ok(json!(["cloud code"])),
            "hook.capture" | "hook.cancel_capture" => Ok(Value::Null),
            "accuracy.record_start" => Ok(json!({"recording":true,"pending":false})),
            "accuracy.record_stop" => Ok(json!({"recording":false,"pending":true})),
            "accuracy.compare" => Ok(json!({"summary":{"apple_speech":{
                "raw_mean_word_error_rate":0.125,"edited_mean_word_error_rate":0.05,
                "median_seconds":0.4}}})),
            _ => {
                if let Some(method) = op.strip_prefix("accuracy.") {
                    let settings = self.app.borrow_mut().dispatch("settings.get", &json!({}))?;
                    let mut accuracy = self.accuracy.borrow_mut();
                    return accuracy.dispatch(method, args, &settings, &self.store);
                }
                self.app.borrow_mut().dispatch(op, args)
            }
        }
    }

    /// Pass messages both ways until nothing is left to say.
    fn settle(&self) {
        loop {
            let mut quiet = true;
            while let Ok(event) = self.sent.try_recv() {
                quiet = false;
                let Event::Request(request) = event else {
                    continue;
                };
                self.log.borrow_mut().push(request.clone());
                let op = request["op"].as_str().unwrap();
                let answer = self.answer(op, &request["args"]);
                // The core's own events come before its answer.
                self.deliver();
                if let Some(id) = request["id"].as_u64() {
                    let reply = match answer {
                        Ok(result) => json!({"id":id,"ok":true,"result":result}),
                        Err(error) => json!({"id":id,"ok":false,"error":error}),
                    };
                    if self.held.get() == Some(op) {
                        self.late.borrow_mut().push(reply);
                    } else {
                        self.ui.receive(reply);
                    }
                }
            }
            quiet &= !self.deliver();
            if quiet {
                return;
            }
        }
    }

    fn deliver(&self) -> bool {
        assert!(crate::ipc::drain(&self.output, Duration::from_secs(5)));
        let bytes = std::mem::take(&mut *self.lines.0.lock().unwrap());
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            self.ui.receive(serde_json::from_slice(line).unwrap());
        }
        !bytes.is_empty()
    }

    fn event(&self, name: &str, data: Value) {
        self.ui.receive(json!({"event":name,"data":data}));
        self.settle();
    }

    /// Let timers and delayed work run.
    fn wait(&self, seconds: f64) {
        let end = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < end {
            turn();
            self.settle();
        }
    }

    /// Wait for something that a delay or the main loop still has to do.
    fn until(&self, what: &str, done: impl Fn(&Bench) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(started.elapsed().as_secs() < 8, "{what} did not come");
            self.wait(0.02);
        }
    }

    fn forget(&self) {
        self.log.borrow_mut().clear();
    }

    fn sent(&self, op: &str) -> Vec<Value> {
        let log = self.log.borrow();
        let found = log.iter().filter(|request| request["op"] == op);
        found.map(|request| request["args"].clone()).collect()
    }

    fn stored(&self, method: &str) -> Vec<Value> {
        let rows = self.store.dispatch(method, &json!({})).unwrap();
        rows.as_array().unwrap().clone()
    }

    fn setting(&self, key: &str) -> Value {
        self.app
            .borrow_mut()
            .dispatch("settings.get", &json!({}))
            .unwrap()[key]
            .clone()
    }

    fn click(&self, button: &Button) {
        assert!(button.isEnabled(), "{} is off", button.title());
        // SAFETY: no sender is needed.
        unsafe { button.performClick(None) };
        self.settle();
    }

    /// Click the visible button with this title in a list row or a dialog.
    fn click_in(&self, view: &NSView, title: &str) {
        let button = find(view, &|view| {
            view.downcast_ref::<Button>()
                .is_some_and(|button| button.title().to_string() == title)
        });
        let button = button.unwrap_or_else(|| panic!("no button {title}"));
        self.click(button.downcast_ref::<Button>().unwrap());
    }

    fn click_sheet(&self, title: &str) {
        let sheet = self.ui.window().sheet.borrow().clone().expect("a dialog");
        self.click_in(&sheet.contentView().unwrap(), title);
    }

    fn choose(&self, popup: &kit::Popup, value: &str) {
        popup.choose(value);
        assert_eq!(popup.chosen(), value);
        // SAFETY: the popup's own action and target, as AppKit sends them.
        unsafe { popup.sendAction_to(popup.action(), popup.target().as_deref()) };
        self.settle();
    }

    /// Type into a field through its real editor, as the keyboard does.
    fn type_in(&self, view: &NSView, text: &str) -> Retained<NSTextView> {
        let window = view.window().unwrap();
        assert!(window.makeFirstResponder(Some(view)));
        let editor = window.firstResponder().unwrap();
        let editor = editor.downcast::<NSTextView>().expect("a text editor");
        // SAFETY: a nil sender is allowed, and the text is a string.
        unsafe {
            editor.selectAll(None);
            editor.insertText_replacementRange(
                &NSString::from_str(text),
                NSRange::new(NSNotFound as usize, 0),
            );
        }
        self.settle();
        editor
    }

    fn press_return(&self, field: &Input) {
        let editor = field.currentEditor().expect("the field is being edited");
        let editor = editor.downcast::<NSTextView>().unwrap();
        // SAFETY: a standard command for a field editor.
        unsafe { NSTextInputClient::doCommandBySelector(&*editor, sel!(insertNewline:)) };
        self.settle();
    }

    fn go(&self, page: Page) {
        self.ui.go(page);
        self.settle();
    }

    fn draw(&self, view: &NSView, name: &str) {
        // Drawing into a bitmap draws a label and also the private view that
        // macOS keeps inside it, which makes all text look bold.
        // The first drawing creates those private views.
        for _ in 0..2 {
            paint(view);
            view.displayIfNeeded();
            turn();
        }
        let mut doubles = Vec::new();
        all(view, &mut doubles);
        doubles.retain(|view| {
            view.class()
                .name()
                .to_string_lossy()
                .contains("SimpleLabel")
        });
        for double in &doubles {
            double.setHidden(true);
        }
        let image = paint(view);
        for double in &doubles {
            double.setHidden(false);
        }
        // SAFETY: an empty options dictionary is always valid.
        let png = unsafe {
            image.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        };
        let path = self.folder.join(format!("{name}.png"));
        std::fs::write(&path, png.unwrap().to_vec()).unwrap();
    }

    fn page_view(&self) -> Retained<NSView> {
        self.ui.window().window.contentView().unwrap()
    }
}

fn paint(view: &NSView) -> Retained<NSBitmapImageRep> {
    view.layoutSubtreeIfNeeded();
    let bounds = view.bounds();
    let image = view.bitmapImageRepForCachingDisplayInRect(bounds).unwrap();
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &image);
    image
}

/// Let the main loop work for a moment.
fn turn() {
    // SAFETY: a constant that Foundation exports.
    run_loop(unsafe { NSDefaultRunLoopMode }, 0.01);
}

fn run_loop(mode: &NSRunLoopMode, seconds: f64) {
    let until = NSDate::dateWithTimeIntervalSinceNow(seconds);
    NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &until);
}

fn find(view: &NSView, wanted: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    view.subviews().iter().find_map(|child| {
        if child.isHidden() {
            None
        } else if wanted(&child) {
            Some(child)
        } else {
            find(&child, wanted)
        }
    })
}

/// Every visible view below this one.
fn all(view: &NSView, into: &mut Vec<Retained<NSView>>) {
    for child in view.subviews().iter() {
        if !child.isHidden() {
            into.push(child.clone());
            all(&child, into);
        }
    }
}

fn is_control(view: &NSView) -> bool {
    view.downcast_ref::<Button>().is_some()
        || view.downcast_ref::<kit::Popup>().is_some()
        || view.downcast_ref::<Input>().is_some()
        || view.downcast_ref::<kit::Area>().is_some()
}

/// A readable name for every control, all of them on the Tab key's path, and
/// nothing outside its box or on top of its neighbour.
fn inspect(root: &NSView, place: &str) {
    root.layoutSubtreeIfNeeded();
    let window = root.window().unwrap();
    window.recalculateKeyViewLoop();
    let mut path = Vec::new();
    let mut next = Some(root.retain());
    while let Some(view) = next {
        if path.contains(&view) {
            break;
        }
        // SAFETY: a plain read of the loop that the window just built.
        next = unsafe { view.nextValidKeyView() };
        path.push(view);
    }
    let mut views = Vec::new();
    all(root, &mut views);
    for view in &views {
        if is_control(view) {
            let name = view.accessibilityLabel().unwrap_or_default().to_string();
            let title = view
                .downcast_ref::<Button>()
                .map(|button| button.title().to_string());
            let name = if name.is_empty() {
                title.unwrap_or_default()
            } else {
                name
            };
            assert!(
                name.chars().any(char::is_alphabetic),
                "{place}: {view:?} has no name"
            );
            let off = view
                .downcast_ref::<NSControl>()
                .is_some_and(|control| !control.isEnabled());
            assert!(
                off || path.contains(view),
                "{place}: Tab does not reach {name}"
            );
        }
        if view.downcast_ref::<kit::Stack>().is_some() {
            let children: Vec<_> = view
                .subviews()
                .iter()
                .filter(|child| !child.isHidden())
                .collect();
            let size = view.bounds().size;
            for (index, child) in children.iter().enumerate() {
                let a = child.frame();
                assert!(
                    a.origin.x >= -0.5
                        && a.origin.x + a.size.width <= size.width + 0.5
                        && a.origin.y + a.size.height <= size.height + 0.5,
                    "{place}: {child:?} {a:?} sticks out of {size:?}"
                );
                for other in &children[index + 1..] {
                    let b = other.frame();
                    let over = |p: f64, q: f64, r: f64, s: f64| p + q > r + 0.5 && r + s > p + 0.5;
                    let hit = over(a.origin.x, a.size.width, b.origin.x, b.size.width)
                        && over(a.origin.y, a.size.height, b.origin.y, b.size.height);
                    assert!(!hit, "{place}: {child:?} {a:?} covers {other:?} {b:?}");
                }
            }
        }
    }
}

/// Made-up dictations over the last days, newest first.
fn seed(store: &Store, profile: &Path) {
    let lines = [
        (
            "um the Herro menu now shows the countdown",
            "The Herro menu now shows the countdown.",
            "Notes",
        ),
        (
            "lets meet at three on thursday and bring the drawings",
            "Let's meet at three on Thursday and bring the drawings.",
            "Mail",
        ),
        (
            "first point the window opens fast second point it stays out of the way third point it says what went wrong in plain words so nobody has to guess what happened to the text they just spoke",
            "First point, the window opens fast. Second point, it stays out of the way. Third point, it says what went wrong in plain words, so nobody has to guess what happened to the text they just spoke.",
            "Pages",
        ),
        ("thank you", "Thank you", "Messages"),
        ("the total is forty two", "The total is forty two.", ""),
    ];
    for index in 0..300 {
        let (raw, text, app) = lines[index % lines.len()];
        let raw = if index % 5 == 3 { text } else { raw };
        let speech = (index % 4 != 0).then_some(2.5 + index as f64 / 100.0);
        store
            .dispatch("add_history", &json!({"raw":raw,"text":text,"duration":4.2,"latency":0.31,"app":app,"speech":speech}))
            .unwrap();
    }
    let db = rusqlite::Connection::open(profile.join("herro.db")).unwrap();
    // The newest three stay on today, and the rest go back three hours each.
    db.execute(
        "UPDATE history SET created = created - (300 - id) * 10800",
        [],
    )
    .unwrap();
    for (word, sounds) in [
        ("Claude Code", "cloud code, claw code"),
        ("Figtree", ""),
        ("Hinnant", "hin ant"),
    ] {
        store
            .dispatch("upsert_word", &json!({"word":word,"sounds_like":sounds}))
            .unwrap();
    }
    for (trigger, text) in [
        (
            "my work signature",
            "Kind regards,\nAlex Example\nExample Studio",
        ),
        ("office address", "1 Example Street\nSpringfield"),
    ] {
        store
            .dispatch(
                "save_snippet",
                &json!({"trigger":trigger,"text":text,"entry_id":null}),
            )
            .unwrap();
    }
    store
        .dispatch(
            "remember_correction",
            &json!({"scope":"global","old":"harrow","new":"Herro"}),
        )
        .unwrap();
}

pub fn check(folder: &Path) {
    let mtm = MainThreadMarker::new().expect("runs on the main thread");
    // This process may never come to the front.
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    let profile = folder.join(format!("profile-{}", std::process::id()));
    std::fs::create_dir_all(&profile).unwrap();
    let store = Store::open(&profile.join("herro.db")).unwrap();
    seed(&store, &profile);

    let (requests, sent) = mpsc::sync_channel(256);
    let lines = Lines::default();
    let output = crate::ipc::new_output(Box::new(lines.clone()));
    let none = PathBuf::new();
    let app = App::new(
        profile.clone(),
        none.clone(),
        none.clone(),
        output.clone(),
        requests.clone(),
        true,
        None,
    )
    .unwrap();
    let ui = Interface::new(
        mtm,
        requests,
        false,
        NSPasteboard::pasteboardWithUniqueName(),
    );
    install(&ui);
    let bench = Bench {
        ui,
        app: RefCell::new(app),
        accuracy: RefCell::new(Accuracy::new(&profile, &none, &none).unwrap()),
        store,
        sent,
        output,
        lines,
        log: RefCell::default(),
        planned: RefCell::default(),
        held: Cell::new(None),
        late: RefCell::default(),
        folder: folder.to_owned(),
    };
    let steps: [(&str, Step); 14] = [
        ("menu and pill", menu_and_pill),
        ("opening Home", opening),
        ("history", history),
        ("dictionary", dictionary),
        ("snippets", snippets),
        ("writing", writing),
        ("settings", all_settings),
        ("typed text survives", typed_text_survives),
        ("scratchpad", scratch),
        ("correction countdown", corrections),
        ("shortcut capture", capture),
        ("accuracy", accuracy),
        ("dialogs keep the pill alive", run_modes),
        ("pictures", pictures),
    ];
    for (name, step) in steps {
        step(&bench);
        println!("ok  {name}");
    }
    // Nothing of this was ever put on the screen.
    for window in NSApplication::sharedApplication(mtm).windows().iter() {
        assert!(!window.isVisible(), "{} is visible", window.title());
    }
    drop(bench);
    std::fs::remove_dir_all(&profile).unwrap();
    println!("Pictures: {}", folder.display());
}

fn menu_and_pill(bench: &Bench) {
    let ui = &bench.ui;
    ui.send("app.heartbeat", json!({}));
    ui.insist("app.pause", json!({"paused":false}));
    bench.settle();
    bench.event("engine", json!("Ready · Apple Speech"));
    bench.event("history_changed", Value::Null);
    bench.event(
        "correction",
        json!({"id":4000,"old":"harrow","new":"Herro"}),
    );
    bench.event(
        "review",
        json!({"text":"Kept words","message":"Focus changed"}),
    );
    assert!(!ui.is_open(), "a kept dictation must not open the window");
    let menu = NSMenu::new(MainThreadMarker::new().unwrap());
    ui.fill(&menu);
    let shown: Vec<String> = menu
        .itemArray()
        .iter()
        .map(|item| item.title().to_string())
        .collect();
    assert_eq!(shown[0], "Hold Right Option and talk");
    for title in [
        "Open Herro",
        "Kept words",
        "Always write “Herro” for “harrow”",
        "Don't learn this",
        "Review the newest one…",
        "Pause",
    ] {
        assert!(
            shown.iter().any(|line| line == title),
            "{title} is not in {shown:#?}"
        );
    }
    bench.event("correction_closed", json!({"id":4000}));
    assert!(ui.toast().borrow().is_none());

    // The standard keys come from the menu bar.
    let mut keys = Vec::new();
    for holder in main_menu(MainThreadMarker::new().unwrap())
        .itemArray()
        .iter()
    {
        for item in holder.submenu().unwrap().itemArray().iter() {
            keys.push(item.keyEquivalent().to_string());
        }
    }
    for key in ["z", "Z", "x", "c", "v", "a", "w", "m", "q"] {
        assert!(keys.iter().any(|found| found == key), "no Cmd+{key}");
    }

    // Adding a word that exists must keep its earlier corrections.
    for (word, wrong) in [("Zyx", "zicks"), ("zyx", "sicks")] {
        ui.add_to_dictionary(word, wrong, |_, result| result.unwrap());
        bench.settle();
    }
    let words = bench.stored("dictionary");
    let saved = words.iter().find(|entry| entry["word"] == "zyx").unwrap();
    assert_eq!(saved["sounds_like"], json!(["zicks", "sicks"]));
    bench
        .store
        .dispatch("delete_word", &json!({"entry_id":saved["id"]}))
        .unwrap();

    let view = ui.pill_view();
    bench.draw(&view, "pill-message");
    for (locked, name) in [(false, "pill-listening"), (true, "pill-locked")] {
        for level in [0.01, 0.05, 0.1, 0.02, 0.15, 0.08, 0.004, 0.06, 0.1, 0.03] {
            bench.event(
                "recording",
                json!({"active":true,"feedback":true,"level":level,"locked":locked}),
            );
        }
        bench.draw(&view, name);
    }
    bench.event("recording", json!({"active":false}));
    assert_eq!(ui.pill(), Pill::Hidden);
}

fn opening(bench: &Bench) {
    let ui = &bench.ui;
    // The first opening also builds all the pages.
    let started = Instant::now();
    ui.open_window(Some(Page::Home));
    bench.settle();
    paint(&bench.page_view());
    let first = started.elapsed();
    assert_eq!(ui.model().history.len(), HISTORY_STEP);
    ui.close_window();
    bench.settle();
    let started = Instant::now();
    ui.open_window(Some(Page::Home));
    bench.settle();
    paint(&bench.page_view());
    let again = started.elapsed();
    println!("    Home with 300 stored rows: {first:?} the first time, {again:?} again");
    if !cfg!(debug_assertions) {
        assert!(first.as_millis() < 150 && again.as_millis() < 150);
    }
}

fn history(bench: &Bench) {
    let ui = &bench.ui;
    let home = &ui.window().home;
    let shown = |bench: &Bench| bench.ui.model().history.len();
    bench.click(&home.older);
    assert_eq!(shown(bench), HISTORY_STEP * 2);
    for _ in 0..4 {
        bench.click(&home.older);
    }
    assert_eq!(shown(bench), 300);
    assert!(home.older.isHidden(), "nothing is older");

    bench.type_in(&home.search, "Thursday");
    bench.until("the search", |bench| bench.ui.model().query == "Thursday");
    let found = ui.model().history.clone();
    assert!(
        !found.is_empty()
            && found
                .iter()
                .all(|row| row["text"].as_str().unwrap().contains("Thursday"))
    );
    bench.type_in(&home.search, "no such words");
    bench.press_return(&home.search);
    assert_eq!(shown(bench), 0);
    bench.type_in(&home.search, "");
    bench.press_return(&home.search);
    assert_eq!(shown(bench), HISTORY_STEP);

    let newest = ui.model().history[0]["id"].clone();
    bench.click_in(&home.rows.stack, "Copy");
    // SAFETY: a constant string that AppKit exports.
    let copied = ui
        .board()
        .stringForType(unsafe { NSPasteboardTypeString })
        .unwrap();
    assert_eq!(
        copied.to_string(),
        ui.model().history[0]["text"].as_str().unwrap()
    );
    bench.click_in(&home.rows.stack, "Delete");
    assert!(
        bench
            .stored("history")
            .iter()
            .all(|row| row["id"] != newest)
    );
    assert_eq!(ui.model().stats["sessions"], 299);
    let recent = ui.model().recent.clone();
    assert!(
        !recent.is_empty() && recent.iter().all(|row| row["id"] != newest),
        "the menu does not offer a deleted dictation"
    );

    // Rows that go away must take their controls with them.
    // AppKit frees views when the pool of the present event ends, so compare
    // the count after one round with the count after more of them.
    let round = |bench: &Bench| {
        objc2::rc::autoreleasepool(|_| {
            for query in ["Thursday", ""] {
                bench.type_in(&home.search, query);
                bench.press_return(&home.search);
            }
            bench.wait(0.1);
        });
        kit::live_actions()
    };
    round(bench);
    let before = round(bench);
    for _ in 0..4 {
        round(bench);
    }
    assert_eq!(round(bench), before, "old rows were not freed");

    bench.click_in(&home.rows.stack, "Review");
    assert_eq!(ui.window().page(), Page::Scratchpad);
    bench.go(Page::Home);
}

fn dictionary(bench: &Bench) {
    bench.go(Page::Dictionary);
    let page = &bench.ui.window().dictionary;
    let entry = |bench: &Bench, word: &str| {
        let words = bench.stored("dictionary");
        words.into_iter().find(|entry| entry["word"] == word)
    };
    bench.type_in(&page.word, "Aardvark Labs");
    bench.type_in(&page.aliases, "art fork labs");
    bench.click(&page.save);
    assert_eq!(
        entry(bench, "Aardvark Labs").unwrap()["sounds_like"],
        json!(["art fork labs"])
    );
    assert_eq!(
        kit::value(&page.word),
        "",
        "the form is ready for the next word"
    );
    // It is the first row, because the list is alphabetical.
    bench.click_in(&page.rows.stack, "Edit");
    assert_eq!(kit::value(&page.word), "Aardvark Labs");
    bench.type_in(&page.aliases, "art fork labs, hard work labs");
    bench.press_return(&page.aliases);
    assert_eq!(
        entry(bench, "Aardvark Labs").unwrap()["sounds_like"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // Typing a word that exists adds to its spellings. Only Edit replaces them.
    bench.type_in(&page.word, "Aardvark Labs");
    bench.type_in(&page.aliases, "odd fork labs, art fork labs");
    bench.click(&page.save);
    assert_eq!(
        entry(bench, "Aardvark Labs").unwrap()["sounds_like"],
        json!(["art fork labs", "hard work labs", "odd fork labs"])
    );
    bench.click_in(&page.rows.stack, "Edit");
    bench.type_in(&page.aliases, "art fork labs");
    bench.click(&page.save);
    assert_eq!(
        entry(bench, "Aardvark Labs").unwrap()["sounds_like"],
        json!(["art fork labs"])
    );
    bench.click_in(&page.rows.stack, "Remove");
    assert!(entry(bench, "Aardvark Labs").is_none());

    bench.type_in(&page.sentence, "um, I love cloud code");
    assert_eq!(kit::value(&page.result), "→ I love Claude Code");
    // A new word changes the result without another keystroke.
    bench.type_in(&page.sentence, "ask zorbo");
    assert_eq!(kit::value(&page.result), "→ Ask zorbo");
    bench.type_in(&page.word, "Zorbeau");
    bench.type_in(&page.aliases, "zorbo");
    bench.click(&page.save);
    assert_eq!(kit::value(&page.result), "→ Ask Zorbeau");
    let added = entry(bench, "Zorbeau").unwrap()["id"].clone();
    bench
        .ui
        .change("store.delete_word", json!({"entry_id":added}));
    bench.settle();

    // A failure is shown, and the typed words stay.
    bench
        .planned
        .borrow_mut()
        .insert("store.upsert_word", vec![Err("The disk is full".into())]);
    bench.type_in(&page.word, "Kept");
    bench.click(&page.save);
    assert!(find(&page.view, &|view| shows(view, "The disk is full")).is_some());
    assert_eq!(kit::value(&page.word), "Kept");
    bench.click(&page.save);
    let kept = entry(bench, "Kept").unwrap()["id"].clone();
    bench
        .ui
        .change("store.delete_word", json!({"entry_id":kept}));
    bench.settle();
    bench
        .planned
        .borrow_mut()
        .insert("store.delete_word", vec![Err("The disk is full".into())]);
    bench.click_in(&page.rows.stack, "Remove");
    assert_eq!(bench.ui.model().status, "The disk is full");
    assert_eq!(bench.ui.pill(), Pill::Message("The disk is full".into()));
}

fn shows(view: &NSView, text: &str) -> bool {
    view.downcast_ref::<NSTextField>()
        .is_some_and(|label| kit::value(label).contains(text))
}

fn snippets(bench: &Bench) {
    bench.go(Page::Snippets);
    let page = &bench.ui.window().snippets;
    let count = |bench: &Bench| bench.stored("snippets").len();
    bench.type_in(&page.trigger, "a thank you note");
    bench.type_in(&page.text, "Thank you,\nAlex");
    bench.held.set(Some("store.save_snippet"));
    bench.click(&page.save);
    assert!(!page.save.isEnabled(), "a double click saves once");
    bench.held.set(None);
    for reply in bench.late.take() {
        bench.ui.receive(reply);
    }
    bench.settle();
    assert!(page.save.isEnabled());
    assert_eq!(count(bench), 3);
    assert_eq!(bench.stored("snippets")[0]["text"], "Thank you,\nAlex");
    assert_eq!(kit::area_text(&page.text), "");
    bench.click_in(&page.rows.stack, "Edit");
    bench.type_in(&page.text, "Many thanks,\nAlex");
    bench.click(&page.save);
    assert_eq!(count(bench), 3, "editing makes no second snippet");
    assert_eq!(bench.stored("snippets")[0]["text"], "Many thanks,\nAlex");
    bench.type_in(&page.trigger, "a thank you note");
    bench.type_in(&page.text, "Again");
    bench.click(&page.save);
    assert_eq!(kit::value(&page.note), "That trigger already exists.");
    bench.click(&page.new);
    assert_eq!(kit::value(&page.note), "");
    bench.click_in(&page.rows.stack, "Delete");
    bench.click_sheet("Cancel");
    assert_eq!(count(bench), 3);
    bench.click_in(&page.rows.stack, "Delete");
    let sheet = bench.ui.window().sheet.borrow().clone().unwrap();
    inspect(&sheet.contentView().unwrap(), "delete dialog");
    bench.draw(&sheet.contentView().unwrap(), "dialog-delete-snippet");
    bench.click_sheet("Delete");
    assert_eq!(count(bench), 2);
    assert!(bench.ui.window().sheet.borrow().is_none());
}

fn writing(bench: &Bench) {
    bench.go(Page::Writing);
    let page = &bench.ui.window().writing;
    let keys = [
        "ai_context",
        "auto_paste",
        "richer_context",
        "learn_corrections",
    ];
    for (key, check) in keys.iter().zip(&page.checks) {
        let before = bench.setting(key);
        bench.click(check);
        // An echo of other settings must not undo a choice before Save.
        bench
            .app
            .borrow_mut()
            .dispatch("settings.update", &json!({"changes":{"sounds":false}}))
            .unwrap();
        bench.settle();
        assert_ne!(json!(check.is_on()), before);
        assert_eq!(bench.setting(key), before);
        bench.click(&page.save);
        assert_ne!(bench.setting(key), before, "{key}");
        bench.click(check);
        bench.click(&page.save);
        assert_eq!(bench.setting(key), before, "{key}");
    }
    page.style.choose("verbatim");
    bench.type_in(&page.countdown, "61");
    bench.click(&page.save);
    assert_eq!(
        kit::value(&page.status),
        "The countdown takes a number from 5 to 60."
    );
    bench.type_in(&page.countdown, "5");
    bench.click(&page.save);
    assert_eq!(bench.setting("learning_countdown"), 5);
    assert_eq!(bench.setting("writing_style"), "verbatim");
    page.style.choose("natural");
    bench.click(&page.save);

    bench.type_in(&page.app, "Outlook");
    page.app_style.choose("verbatim");
    bench.click(&page.save_app);
    assert_eq!(bench.setting("app_styles"), json!({"outlook":"verbatim"}));
    assert_eq!(kit::value(&page.app), "");
    bench.click_in(&page.apps.stack, "Remove");
    assert_eq!(bench.setting("app_styles"), json!({}));

    bench.click(&page.restore.presets[1]);
    assert_eq!(bench.setting("quick_shortcuts")["restore"], "163");
    bench.click(&page.disable);
    assert_eq!(bench.setting("quick_shortcuts")["restore"], "");

    assert_eq!(bench.stored("learned_terms").len(), 1);
    bench.click_in(&page.learned.stack, "Forget");
    assert!(bench.stored("learned_terms").is_empty());
}

fn all_settings(bench: &Bench) {
    bench.go(Page::Settings);
    let page = &bench.ui.window().settings;
    let language = bench.setting("speech_language");
    bench.forget();
    for (check, (key, _)) in page.checks.iter().zip(settings::CHECKS) {
        let before = bench.setting(key);
        bench.click(check);
        assert_ne!(bench.setting(key), before, "{key}");
        bench.click(check);
        assert_eq!(bench.setting(key), before, "{key}");
    }
    for (popup, key, values) in [
        (&page.appearance, "appearance", ["dark", "system"]),
        (&page.microphone, "microphone", ["Studio Display", ""]),
        (
            &page.speech_model,
            "speech_model",
            ["apple_dictation", "apple_speech"],
        ),
    ] {
        for value in values {
            bench.choose(popup, value);
            assert_eq!(bench.setting(key), value, "{key}");
        }
    }
    bench.click(&page.shortcut.presets[1]);
    assert_eq!(bench.setting("hotkey"), "163");
    bench.click(&page.shortcut.presets[0]);
    assert_eq!(bench.setting("hotkey"), "165");
    // Every control sends only itself, and the language never.
    for args in bench.sent("settings.update") {
        let changes = args["changes"].as_object().unwrap();
        assert!(changes.len() == 1 && !changes.contains_key("speech_language"));
    }
    assert_eq!(bench.setting("speech_language"), language);

    // A change the core refuses goes back to the saved value, with a reason.
    let sounds = &page.checks[7];
    let before = sounds.is_on();
    bench.planned.borrow_mut().insert(
        "settings.update",
        vec![Err("Settings are read-only".into())],
    );
    bench.click(sounds);
    assert_eq!(sounds.is_on(), before);
    assert_eq!(bench.ui.model().status, "Settings are read-only");

    // The button in the sidebar changes the same setting.
    bench.choose(&page.appearance, "light");
    bench.click(&bench.ui.window().theme);
    assert_eq!(bench.setting("appearance"), "dark");
    assert_eq!(page.appearance.chosen(), "dark");
    bench.choose(&page.appearance, "light");

    // Clearing asks first. It is only cancelled here, because later steps
    // still need the history.
    bench.click(&page.clear);
    bench.click_sheet("Cancel");
    assert_eq!(bench.stored("history").len(), 299);
}

fn typed_text_survives(bench: &Bench) {
    let ui = &bench.ui;
    let window = &ui.window().window;
    window.setContentSize(NSSize::new(840.0, 520.0));
    let refresh = |bench: &Bench| {
        bench
            .app
            .borrow_mut()
            .dispatch("settings.update", &json!({"changes":{"sounds":false}}))
            .unwrap();
        bench.event("engine", json!("Ready · Apple Speech"));
        bench.event("history_changed", Value::Null);
        bench.event("message", json!("Something else happened"));
        bench.event(
            "review",
            json!({"raw":"new","text":"New words","message":"Focus changed"}),
        );
        bench.ui.refresh();
        bench.settle();
        bench.page_view().layoutSubtreeIfNeeded();
    };
    let page = ui.window();
    let fields: [(Page, &NSView); 9] = [
        (Page::Home, &page.home.search),
        (Page::Dictionary, &page.dictionary.word),
        (Page::Dictionary, &page.dictionary.sentence),
        (Page::Writing, &page.writing.countdown),
        (Page::Writing, &page.writing.app),
        (Page::Snippets, &page.snippets.trigger),
        (Page::Snippets, &page.snippets.text),
        (Page::Scratchpad, &page.scratchpad.output),
        (Page::Accuracy, &page.accuracy.expected),
    ];
    for (own, field) in fields {
        bench.go(own);
        bench.page_view().layoutSubtreeIfNeeded();
        let editor = bench.type_in(field, "half a tho");
        editor.setSelectedRange(NSRange::new(2, 3));
        refresh(bench);
        assert_eq!(editor.string().to_string(), "half a tho", "{own:?}");
        assert_eq!(
            NSTextInputClient::selectedRange(&*editor),
            NSRange::new(2, 3),
            "{own:?}"
        );
        assert!(kit::has_focus(field), "{own:?} lost the keyboard");
        if own != Page::Scratchpad {
            bench.type_in(field, "");
        }
    }
    // The reader's place in a long page, also when a row arrives above it.
    bench.go(Page::Home);
    bench.wait(0.3);
    bench.type_in(&page.home.search, "");
    bench.press_return(&page.home.search);
    bench.page_view().layoutSubtreeIfNeeded();
    let scroll = &page.home.view;
    let clip = scroll.contentView();
    clip.scrollToPoint(NSPoint::new(0.0, 1500.0));
    refresh(bench);
    assert_eq!(clip.bounds().origin.y, 1500.0);
    let row = ui.model().history[20]["text"].as_str().unwrap().to_owned();
    let seen = |bench: &Bench| {
        let rows = &bench.ui.window().home.rows.stack;
        let mut views = Vec::new();
        all(rows, &mut views);
        let same: Vec<_> = views.iter().filter(|view| shows(view, &row)).collect();
        // Counted from the end, so a new first row changes nothing.
        same.iter()
            .map(|view| view.convertRect_toView(view.bounds(), None).origin.y)
            .collect::<Vec<_>>()
    };
    let before = seen(bench);
    bench
        .store
        .dispatch("add_history", &json!({"raw":"a","text":"A new line","duration":1.0,"latency":0.2,"app":"","speech":1.0}))
        .unwrap();
    refresh(bench);
    let after = seen(bench);
    let middle = before.len() / 2;
    assert!(
        (before[middle] - after[middle]).abs() < 1.0,
        "the page moved"
    );
    window.setContentSize(NSSize::new(1120.0, 780.0));
}

fn scratch(bench: &Bench) {
    bench.go(Page::Scratchpad);
    let page = &bench.ui.window().scratchpad;
    let text = |page: &scratchpad::Scratchpad| {
        (kit::area_text(&page.source), kit::area_text(&page.output))
    };
    let board = bench.ui.board();
    let put = |words: &str| {
        board.clearContents();
        // SAFETY: a constant string that AppKit exports.
        board.setString_forType(&NSString::from_str(words), unsafe {
            NSPasteboardTypeString
        });
    };
    let earlier = text(page);
    put(&"long ".repeat(3000));
    bench.click(&page.from_clipboard);
    assert_eq!(text(page).0.chars().count(), 12_000);
    let started = Instant::now();
    bench.type_in(&page.output, &"other ".repeat(2000));
    bench.click(&page.diff);
    println!(
        "    Changes between two 12,000 character texts: {:?}",
        started.elapsed()
    );
    bench.click_sheet("Done");
    bench.click(&page.undo);
    assert_eq!(text(page), earlier, "one step back");

    put("we use cloud code every day");
    bench.click(&page.from_clipboard);
    bench.type_in(&page.output, "We use Claude Code every single day.");
    bench.click(&page.diff);
    let sheet = bench.ui.window().sheet.borrow().clone().unwrap();
    let view = sheet.contentView().unwrap();
    inspect(&view, "changes dialog");
    bench.draw(&view, "dialog-changes");
    bench.click_sheet("Done");
    bench.click(&page.use_result);
    assert_eq!(text(page).0, "We use Claude Code every single day.");
    bench.click(&page.undo);
    assert_eq!(text(page).0, "we use cloud code every day");
    put("");
    bench.click(&page.copy);
    // SAFETY: a constant string that AppKit exports.
    let copied = board
        .stringForType(unsafe { NSPasteboardTypeString })
        .unwrap();
    assert_eq!(copied.to_string(), text(page).1);

    bench.click(&page.remember);
    let sheet = bench.ui.window().sheet.borrow().clone().unwrap();
    let view = sheet.contentView().unwrap();
    inspect(&view, "remember dialog");
    let mut inputs = Vec::new();
    all(&view, &mut inputs);
    inputs.retain(|view| view.downcast_ref::<Input>().is_some());
    bench.type_in(&inputs[0], "hin and");
    bench.type_in(&inputs[1], "Hinnant");
    bench.draw(&view, "dialog-remember");
    bench.click_sheet("Remember");
    let words = bench.stored("dictionary");
    let saved = words
        .iter()
        .find(|entry| entry["word"] == "Hinnant")
        .unwrap();
    assert_eq!(saved["sounds_like"], json!(["hin ant", "hin and"]));
}

fn corrections(bench: &Bench) {
    let ui = &bench.ui;
    let page = &ui.window().scratchpad;
    let offer = |bench: &Bench, wrong: &str, right: &str| {
        page.present(&super::ui::Kept {
            raw: format!("I met {wrong} today"),
            text: format!("I met {wrong} today"),
            scope: "global".into(),
            ..Default::default()
        });
        bench.type_in(&page.output, &format!("I met {right} today"));
        // The offer comes only after a pause in typing.
        assert!(bench.ui.toast().borrow().is_none());
        bench.until(right, |bench| bench.ui.toast().borrow().is_some());
    };
    let terms = |bench: &Bench| {
        let rows = bench.stored("learned_terms");
        rows.iter()
            .map(|row| row[2].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let beat = |bench: &Bench, visible: bool| {
        if let Some(toast) = &*bench.ui.toast().borrow() {
            toast.beat(&bench.ui, visible);
        }
        bench.settle();
    };
    let answer = |bench: &Bench, yes: bool| {
        let button = {
            let toast = bench.ui.toast().borrow();
            let toast = toast.as_ref().unwrap();
            if yes {
                toast.yes.clone()
            } else {
                toast.no.clone()
            }
        };
        bench.click(&button);
    };

    bench.forget();
    offer(bench, "Marya", "Maria");
    {
        let toast = ui.toast().borrow();
        let view = toast.as_ref().unwrap().panel.contentView().unwrap();
        inspect(&view, "countdown");
        bench.draw(&view, "countdown");
        let panel = &toast.as_ref().unwrap().panel;
        assert!(
            panel
                .styleMask()
                .contains(NSWindowStyleMask::NonactivatingPanel)
        );
        assert!(!panel.canBecomeMainWindow());
    }
    // A card nobody has seen says nothing, so its time does not run.
    beat(bench, false);
    assert!(bench.sent("learning.heartbeat").is_empty());
    beat(bench, true);
    beat(bench, false);
    let beats = bench.sent("learning.heartbeat");
    assert_eq!(beats[0]["visible"], true);
    assert_eq!(beats[1]["visible"], false);
    // A failure to save gives the buttons back.
    bench
        .planned
        .borrow_mut()
        .insert("learning.accept", vec![Err("The disk is full".into())]);
    answer(bench, true);
    assert!(ui.toast().borrow().as_ref().unwrap().yes.isEnabled());
    answer(bench, true);
    assert_eq!(terms(bench), ["Maria"]);
    assert!(ui.toast().borrow().is_none());

    offer(bench, "Jon", "John");
    answer(bench, false);
    assert_eq!(terms(bench), ["Maria"]);
    assert!(ui.toast().borrow().is_none());

    // Left alone, the core accepts when its own time is over.
    bench.forget();
    offer(bench, "Katherin", "Catherine");
    let started = Instant::now();
    while ui.toast().borrow().is_some() && started.elapsed().as_secs() < 8 {
        beat(bench, true);
        bench.wait(0.1);
    }
    println!(
        "    The core closed a 5 second countdown after {:?}",
        started.elapsed()
    );
    assert!(
        started.elapsed() > Duration::from_millis(4900)
            && started.elapsed() < Duration::from_secs(6)
    );
    assert_eq!(terms(bench).len(), 2);
    assert!(
        bench.sent("learning.accept").is_empty(),
        "the window never decides"
    );

    // Pausing cancels the offer, and the card goes away.
    offer(bench, "Stefen", "Stephen");
    ui.insist("app.pause", json!({"paused":true}));
    bench.settle();
    assert!(ui.toast().borrow().is_none());
    ui.insist("app.pause", json!({"paused":false}));
    bench.settle();
}

fn capture(bench: &Bench) {
    let ui = &bench.ui;
    let page = ui.window();
    let begin = |bench: &Bench| {
        bench.go(Page::Settings);
        bench.forget();
        bench.click(&page.settings.shortcut.change);
        assert_eq!(bench.ui.model().capture, Some(Shortcut::Dictation));
        assert_eq!(bench.sent("hook.capture").len(), 1);
    };
    let ended = |bench: &Bench, how: &str| {
        bench.settle();
        assert_eq!(bench.ui.model().capture, None, "{how}");
        assert_eq!(bench.sent("hook.cancel_capture").len(), 1, "{how}");
        assert!(!bench.ui.swallow_key(false), "keys work again after {how}");
    };
    begin(bench);
    bench.go(Page::Home);
    ended(bench, "a page change");
    begin(bench);
    ui.close_window();
    ended(bench, "closing the window");
    ui.open_window(None);
    begin(bench);
    assert!(ui.swallow_key(true));
    ended(bench, "Esc");
    begin(bench);
    bench.click(&page.settings.shortcut.change);
    ended(bench, "Cancel");
    begin(bench);
    ui.start_capture(Shortcut::Menu);
    bench.settle();
    assert_eq!(ui.model().capture, Some(Shortcut::Menu));
    assert_eq!(
        bench.sent("hook.cancel_capture").len(),
        1,
        "one capture at a time"
    );
    bench.forget();
    ui.end_capture();
    ended(bench, "the menu");
    begin(bench);
    bench.event("hook_lost", Value::Null);
    ended(bench, "the key helper stopped");

    begin(bench);
    bench.event("hook_capture", json!({"keys":[17],"done":false}));
    assert_eq!(ui.model().capture_keys, "Control");
    assert!(ui.swallow_key(false), "keys belong to the new shortcut");
    bench.event("hook_capture", json!({"keys":[17,91],"done":true}));
    assert_eq!(bench.setting("hotkey"), "91+17");
    assert_eq!(ui.model().capture, None);
    // A single letter cannot be a shortcut. The page says why.
    begin(bench);
    bench.event("hook_capture", json!({"keys":[65],"done":true}));
    assert_eq!(bench.setting("hotkey"), "91+17");
    assert!(kit::value(&page.settings.shortcut.note).starts_with('⚠'));
    bench.click(&page.settings.shortcut.presets[0]);
    assert_eq!(bench.setting("hotkey"), "165");
}

fn accuracy(bench: &Bench) {
    let ui = &bench.ui;
    let page = &ui.window().accuracy;
    let phase = |bench: &Bench| bench.ui.accuracy().phase.get();
    let pauses = |bench: &Bench| {
        let sent = bench.sent("app.pause");
        sent.iter()
            .map(|args| args["paused"] == true)
            .collect::<Vec<_>>()
    };
    let start = |bench: &Bench| {
        bench.go(Page::Accuracy);
        bench.forget();
        bench.click(&page.record);
    };
    // Pausing now would throw away what the user just said.
    bench.event("working", json!(true));
    for button in [&page.record, &page.compare] {
        start(bench);
        bench.click(button);
        assert_eq!(phase(bench), Phase::Idle);
        assert!(pauses(bench).is_empty());
    }
    bench.event("working", json!(false));

    // Back and record again, before the core has confirmed the resume.
    start(bench);
    assert!(ui.model().paused);
    ui.go(Page::Home);
    ui.go(Page::Accuracy);
    // SAFETY: no sender is needed.
    unsafe { page.record.performClick(None) };
    ui.go(Page::Home);
    bench.settle();
    assert_eq!(phase(bench), Phase::Idle);
    assert!(!ui.model().paused, "dictation goes on");

    // Every way out of a recording ends it and resumes dictation once.
    start(bench);
    assert_eq!(phase(bench), Phase::Recording);
    assert!(ui.model().paused);
    bench.go(Page::Home);
    assert_eq!(bench.sent("accuracy.cancel_recording").len(), 1);
    assert_eq!(pauses(bench), [true, false]);
    assert!(!ui.model().paused);

    start(bench);
    ui.close_window();
    bench.settle();
    assert_eq!(bench.sent("accuracy.cancel_recording").len(), 1);
    assert_eq!(pauses(bench), [true, false]);
    ui.open_window(None);

    bench
        .planned
        .borrow_mut()
        .insert("accuracy.record_start", vec![Err("No microphone".into())]);
    start(bench);
    assert_eq!(phase(bench), Phase::Idle);
    assert_eq!(kit::value(&page.status), "No microphone");
    assert_eq!(pauses(bench), [true, false]);

    start(bench);
    bench
        .planned
        .borrow_mut()
        .insert("accuracy.record_stop", vec![Err("Microphone gone".into())]);
    bench.click(&page.record);
    assert_eq!(phase(bench), Phase::Idle);
    assert_eq!(bench.sent("accuracy.cancel_recording").len(), 1);
    assert_eq!(pauses(bench), [true, false]);

    // The page is left before the core has answered.
    bench.held.set(Some("accuracy.record_start"));
    start(bench);
    assert_eq!(phase(bench), Phase::Starting);
    bench.go(Page::Home);
    assert_eq!(bench.sent("accuracy.cancel_recording").len(), 1);
    bench.held.set(None);
    for reply in bench.late.take() {
        ui.receive(reply);
    }
    bench.settle();
    assert_eq!(phase(bench), Phase::Idle, "a late answer starts nothing");
    assert_eq!(pauses(bench), [true, false]);

    // A user who had paused dictation finds it paused.
    ui.insist("app.pause", json!({"paused":true}));
    bench.settle();
    start(bench);
    bench.click(&page.record);
    assert_eq!(pauses(bench), [true]);
    assert!(ui.model().paused);
    ui.insist("app.pause", json!({"paused":false}));
    bench.settle();

    // A made-up sound file, through the real sample folder.
    let sound = bench.folder.join("sample.wav");
    let samples: Vec<f32> = (0..16_000).map(|n| (n as f32 / 20.0).sin() * 0.1).collect();
    crate::audio::write_wav(&sound, &samples, 16_000).unwrap();
    super::pages::accuracy::import(ui, &sound.to_string_lossy());
    bench.settle();
    std::fs::remove_file(&sound).unwrap();
    bench.type_in(&page.expected, "Let's meet at three on Thursday.");
    bench.type_in(&page.app, "outlook");
    bench.click(&page.save);
    assert_eq!(kit::value(&page.status), "Sample saved only on this Mac.");
    assert_eq!(ui.model().cases.len(), 1);
    bench.click_in(&page.samples.stack, "Let's meet at three on Thursday.");
    bench.type_in(&page.expected, "Let's meet at four on Thursday.");
    bench.click(&page.update);
    assert_eq!(
        ui.model().cases[0]["expected"],
        "Let's meet at four on Thursday."
    );

    // A comparison goes on when the page is left, and still resumes dictation.
    bench.held.set(Some("accuracy.compare"));
    bench.forget();
    bench.click(&page.older);
    bench.click(&page.compare);
    assert_eq!(
        bench.sent("accuracy.compare")[0]["models"],
        json!(["apple_speech", "apple_dictation"])
    );
    bench.go(Page::Home);
    assert!(bench.sent("accuracy.cancel_recording").is_empty());
    assert!(ui.model().paused);
    bench.held.set(None);
    for reply in bench.late.take() {
        ui.receive(reply);
    }
    bench.settle();
    assert_eq!(pauses(bench), [true, false]);
    bench.go(Page::Accuracy);
    assert!(kit::value(&page.status).starts_with("Newer model: raw errors 12.5%"));
}

/// Open menus, dialogs and file panels run the main loop in other modes. The
/// heartbeat, the countdown and the core's messages must go on in all of them.
fn run_modes(_bench: &Bench) {
    // SAFETY: constants that AppKit exports.
    for mode in unsafe { [NSModalPanelRunLoopMode, NSEventTrackingRunLoopMode] } {
        let ticks = Rc::new(Cell::new(0));
        let count = ticks.clone();
        let block =
            block2::RcBlock::new(move |_: std::ptr::NonNull<NSTimer>| count.set(count.get() + 1));
        // SAFETY: the timer runs its block on this same thread.
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(0.02, true, &block);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        let message = Arc::new(Mutex::new(false));
        let arrived = message.clone();
        DispatchQueue::main().exec_async(move || *arrived.lock().unwrap() = true);
        let end = Instant::now() + Duration::from_millis(300);
        while Instant::now() < end {
            run_loop(mode, 0.02);
        }
        timer.invalidate();
        assert!(ticks.get() > 3, "timers stop in {mode}");
        assert!(*message.lock().unwrap(), "messages stop in {mode}");
    }
}

fn pictures(bench: &Bench) {
    let ui = &bench.ui;
    // Something to look at on every page.
    bench.go(Page::Writing);
    bench.type_in(&ui.window().writing.app, "outlook");
    ui.window().writing.app_style.choose("verbatim");
    bench.click(&ui.window().writing.save_app);
    bench.type_in(&ui.window().writing.countdown, "10");
    bench.click(&ui.window().writing.save);
    let home = &ui.window().home.view.contentView();
    home.scrollToPoint(NSPoint::new(0.0, 0.0));
    ui.window().window.makeFirstResponder(None);
    ui.window().scratchpad.present(&super::ui::Kept {
        raw: "um so we use cloud code every day and it works".into(),
        text: "We use Claude Code every day, and it works.".into(),
        scope: "global".into(),
        ..Default::default()
    });
    bench.event("engine", json!("Ready · Apple Speech"));
    let mark = NSImageView::imageViewWithImage(&super::window::logo(18.0), ui.mtm());
    mark.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(18.0, 18.0)));
    bench.draw(&mark, "menu-bar-logo");
    for mode in ["light", "dark"] {
        ui.update_settings(json!({"appearance":mode}), |_, result| result.unwrap());
        bench.settle();
        assert_eq!(ui.window().is_dark(), mode == "dark");
        bench.event("engine", json!("Ready · Apple Speech"));
        for (width, height, size) in [(1120.0, 780.0, "large"), (840.0, 520.0, "small")] {
            ui.window()
                .window
                .setContentSize(NSSize::new(width, height));
            for (page, name, _) in PAGES {
                bench.go(page);
                let place = format!("{}-{mode}-{size}", name.to_lowercase());
                inspect(&bench.page_view(), &place);
                bench.draw(&bench.page_view(), &place);
                // The rest of a page that is longer than the window.
                if let Some(scroll) =
                    bench.page_view().subviews().iter().find_map(|view| {
                        find(&view, &|view| view.isKindOfClass(NSScrollView::class()))
                    })
                    && size == "large"
                    && page != Page::Scratchpad
                {
                    let scroll = scroll.downcast::<NSScrollView>().unwrap();
                    let body = scroll.documentView().unwrap();
                    if body.frame().size.height > scroll.contentSize().height + 1.0 {
                        body.scrollPoint(NSPoint::new(0.0, 1.0e6));
                        bench.draw(&bench.page_view(), &format!("{place}-end"));
                        body.scrollPoint(NSPoint::new(0.0, 0.0));
                    }
                }
            }
        }
    }
}
