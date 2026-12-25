//! The Mac interface: the menu bar item, the recording pill, and the messages
//! between Herro's window and its core.
//!
//! It runs on the main thread. The coordinator owns all state on its own
//! thread, and the two exchange the same JSON messages the Windows interface
//! uses. The pill never takes focus and lets clicks pass through. Only the
//! user's own act opens the window.
use super::pages::{accuracy, dictionary};
use super::toast::Toast;
use super::window::{Page, Window, logo, main_menu};
use super::{ffi, keys};
use crate::coordinator::{App, Event};
use crate::supervisor::{InstanceGuard, Job};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{Value, json};
use std::cell::{Cell, OnceCell, Ref, RefCell, RefMut};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use super::check::check;

const BARS: usize = 10;
const PILL_HEIGHT: f64 = 30.0;
const RECENT: usize = 10;
/// How many history rows Home shows at first, and adds each time.
pub const HISTORY_STEP: usize = 50;

/// Settings the menu can switch on and off.
const OPTIONS: &[(&str, &str)] = &[
    ("auto_paste", "Type the text for me"),
    ("remove_fillers", "Remove filler words"),
    ("learn_corrections", "Learn from my corrections"),
    ("sounds", "Play sounds"),
    ("mute_audio", "Mute the speakers while I talk"),
    ("keep_mic_warm", "Keep the microphone ready"),
    ("launch_at_login", "Start at login"),
];

/// macOS permissions, and the page in System Settings for each.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("Accessibility", "Privacy_Accessibility"),
    ("Input Monitoring", "Privacy_ListenEvent"),
];

pub fn has_permission(name: &str) -> bool {
    // SAFETY: plain permission queries. They never show a prompt.
    unsafe {
        if name == "Accessibility" {
            ffi::AXIsProcessTrusted() != 0
        } else {
            ffi::CGPreflightListenEventAccess() != 0
        }
    }
}

/// Shorten text for one menu line.
pub fn one_line(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        text
    } else {
        text.chars().take(limit - 1).collect::<String>() + "…"
    }
}

/// Speech is quiet in raw numbers, so the bars use a logarithmic scale.
fn bar_height(level: f64) -> f64 {
    ((level.max(1e-4).log10() + 2.5) / 1.7).clamp(0.0, 1.0)
}

#[derive(Clone, Default, PartialEq, Debug)]
pub enum Pill {
    #[default]
    Hidden,
    Listening {
        locked: bool,
    },
    Message(String),
}

#[derive(Default)]
pub struct PillState {
    pub pill: Pill,
    levels: [f64; BARS],
}

define_class!(
    // SAFETY: NSView has no subclassing rules that this type breaks.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<PillState>]
    pub struct PillView;

    impl PillView {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.paint();
        }
    }
);

impl PillView {
    fn paint(&self) {
        let state = self.ivars().borrow();
        let bounds = self.bounds();
        let (width, height) = (bounds.size.width, bounds.size.height);
        let rounded = |x: f64, y: f64, w: f64, h: f64, radius: f64| {
            let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius).fill();
        };
        NSColor::blackColor().setFill();
        rounded(0.0, 0.0, width, height, height / 2.0);
        NSColor::whiteColor().setFill();
        match &state.pill {
            Pill::Hidden => {}
            Pill::Listening { locked } => {
                let wave = BARS as f64 * 4.0 - 2.0;
                let start = if *locked { 13.0 } else { (width - wave) / 2.0 };
                for (index, level) in state.levels.iter().enumerate() {
                    let tall = 3.0 + level * 15.0;
                    let x = start + index as f64 * 4.0;
                    rounded(x, (height - tall) / 2.0, 2.0, tall, 1.0);
                }
                if *locked {
                    // A stop square says the recording runs until the next press.
                    rounded(width - 27.0, height / 2.0 - 4.0, 8.0, 8.0, 1.5);
                }
            }
            Pill::Message(text) => {
                let text = styled(text);
                let size = text.size();
                text.drawAtPoint(NSPoint::new(
                    ((width - size.width) / 2.0).max(14.0),
                    (height - size.height) / 2.0,
                ));
            }
        }
    }
}

fn styled(text: &str) -> Retained<NSAttributedString> {
    let font = NSFont::systemFontOfSize(13.0);
    let color = NSColor::whiteColor();
    // SAFETY: both constants are exported by AppKit, and each value has the
    // type its key expects.
    unsafe {
        let keys = [NSFontAttributeName, NSForegroundColorAttributeName];
        let values: [&AnyObject; 2] = [&font, &color];
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&NSDictionary::from_slices(&keys, &values)),
        )
    }
}

/// Who asked for a new shortcut. Only one can listen at a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shortcut {
    Menu,
    Dictation,
    Restore,
}

/// A dictation that was not typed anywhere.
#[derive(Clone, Default)]
pub struct Kept {
    pub raw: String,
    pub text: String,
    pub message: String,
    pub scope: String,
}

/// What the coordinator last reported. Pages read it and keep no copies.
#[derive(Default)]
pub struct Model {
    pub settings: Value,
    pub engine: String,
    /// The line at the bottom of the sidebar.
    pub status: String,
    pub profile: PathBuf,
    pub paused: bool,
    pub dictating: bool,
    /// Dictations the core is still turning into text.
    pub writing: usize,
    /// The newest dictations, for the menu.
    pub recent: Vec<Value>,
    /// Newest first.
    kept: Vec<Kept>,
    pub offer: Option<Value>,
    pub capture: Option<Shortcut>,
    /// The keys pressed so far.
    pub capture_keys: String,
    /// Why the last new shortcut did not work.
    pub capture_problem: Option<(Shortcut, String)>,
    /// Home shows the history that matches this text, up to this many rows.
    pub query: String,
    pub limit: usize,
    pub history: Vec<Value>,
    pub older: bool,
    pub stats: Value,
    pub words: Vec<Value>,
    /// "Sounds like" spellings that are also ordinary words.
    pub risky: Vec<String>,
    pub snippets: Vec<Value>,
    pub learned: Vec<Value>,
    pub microphones: Vec<String>,
    pub cases: Vec<Value>,
    pub sample_folder: String,
    pub sample_waiting: bool,
}

type Reply = Box<dyn FnOnce(&Interface, Result<Value, String>)>;

pub struct Ivars {
    requests: SyncSender<Event>,
    waiting: RefCell<HashMap<u64, Reply>>,
    last_id: Cell<u64>,
    /// Requests that must arrive, in the order they were made.
    outbox: RefCell<VecDeque<Value>>,
    /// Settings changes the core has not answered yet.
    saving: Cell<usize>,
    model: RefCell<Model>,
    /// The text behind each menu line that copies something.
    copies: RefCell<Vec<String>>,
    pub parts: OnceCell<Parts>,
    /// Counts messages, so an old timer cannot hide a newer one.
    shown: Cell<u64>,
    /// Counts searches, so only the last keystroke starts one.
    searches: Cell<u64>,
    window: OnceCell<Window>,
    open: Cell<bool>,
    toast: RefCell<Option<Toast>>,
    accuracy: accuracy::Work,
    /// The checks set this to false, so nothing appears in front of the user.
    on_screen: bool,
    board: Retained<NSPasteboard>,
    /// macOS asked Herro to quit and waits for the core to finish.
    leaving: Cell<bool>,
    /// The core has stopped, so nothing is left to wait for.
    core_gone: Cell<bool>,
}

pub struct Parts {
    status: Option<Retained<NSStatusItem>>,
    pub panel: Retained<NSPanel>,
    pub view: Retained<PillView>,
}

define_class!(
    // SAFETY: NSObject has no subclassing rules.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    pub struct Interface;

    unsafe impl NSObjectProtocol for Interface {}

    unsafe impl NSMenuDelegate for Interface {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.fill(menu);
        }
    }

    unsafe impl NSApplicationDelegate for Interface {
        /// Opening Herro again from Finder or the Dock sends this instead of
        /// starting a second copy.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            self.open_window(None);
            false
        }

        /// Cmd+Tab back to Herro shows the window that `show_panel` put away.
        #[unsafe(method(applicationDidBecomeActive:))]
        fn became_active(&self, _note: &NSNotification) {
            if self.is_open() {
                let window = &self.window().window;
                if !window.isVisible() && !window.isMiniaturized() {
                    window.makeKeyAndOrderFront(None);
                }
            }
        }

        /// The Dock, Cmd+Q and logging out end up here. The core first stops
        /// the microphone and turns the sound back on.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _app: &NSApplication) -> NSApplicationTerminateReply {
            if self.ivars().core_gone.get() {
                return NSApplicationTerminateReply::TerminateNow;
            }
            self.ivars().leaving.set(true);
            self.insist("app.quit", json!({}));
            NSApplicationTerminateReply::TerminateLater
        }
    }

    unsafe impl NSWindowDelegate for Interface {
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _window: &NSWindow) -> bool {
            self.close_window();
            false
        }
    }

    impl Interface {
        #[unsafe(method(beat:))]
        fn beat(&self, _timer: &NSTimer) {
            self.send("app.heartbeat", json!({}));
            // The user may have just allowed something in System Settings.
            if self.is_open() && self.window().page() == Page::Settings {
                self.window().settings.show_permissions();
            }
        }

        #[unsafe(method(copyText:))]
        fn copy_text(&self, item: &NSMenuItem) {
            let text = self.ivars().copies.borrow().get(item.tag() as usize).cloned();
            if let Some(text) = text {
                self.copy(&text);
                self.message("Copied");
            }
        }

        #[unsafe(method(openWindow:))]
        fn open_from_menu(&self, _item: &NSMenuItem) {
            self.open_window(None);
        }

        #[unsafe(method(reviewKept:))]
        fn review_kept(&self, _item: &NSMenuItem) {
            let kept = self.model().kept.first().cloned();
            if let Some(kept) = kept {
                self.review(&kept);
            }
        }

        #[unsafe(method(toggleOption:))]
        fn toggle_option(&self, item: &NSMenuItem) {
            if let Some((key, _)) = OPTIONS.get(item.tag() as usize) {
                let on = self.model().settings[*key] == true;
                self.update_settings(json!({*key: !on}), |_, _| {});
            }
        }

        #[unsafe(method(allowPermission:))]
        fn allow_permission(&self, item: &NSMenuItem) {
            self.allow(item.tag() as usize);
        }

        #[unsafe(method(changeShortcut:))]
        fn change_shortcut(&self, _item: &NSMenuItem) {
            if self.model().capture.is_some() {
                self.end_capture();
                self.show(Pill::Hidden);
            } else {
                self.start_capture(Shortcut::Menu);
            }
        }

        #[unsafe(method(addWord:))]
        fn add_word(&self, _item: &NSMenuItem) {
            self.ask_for_word();
        }

        #[unsafe(method(answerOffer:))]
        fn answer_offer(&self, item: &NSMenuItem) {
            self.answer(item.tag() == 1);
        }

        #[unsafe(method(pause:))]
        fn pause(&self, _item: &NSMenuItem) {
            let paused = self.model().paused;
            self.insist("app.pause", json!({"paused":!paused}));
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _item: &NSMenuItem) {
            // Stopping only the main loop would leave Herro half alive while
            // the "Add a word" dialog runs its own loop.
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

impl Interface {
    pub fn new(
        mtm: MainThreadMarker,
        requests: SyncSender<Event>,
        on_screen: bool,
        board: Retained<NSPasteboard>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            requests,
            waiting: RefCell::default(),
            last_id: Cell::new(0),
            outbox: RefCell::default(),
            saving: Cell::new(0),
            model: RefCell::new(Model {
                limit: HISTORY_STEP,
                ..Model::default()
            }),
            copies: RefCell::default(),
            parts: OnceCell::new(),
            shown: Cell::new(0),
            searches: Cell::new(0),
            window: OnceCell::new(),
            open: Cell::new(false),
            toast: RefCell::default(),
            accuracy: accuracy::Work::default(),
            on_screen,
            board,
            leaving: Cell::new(false),
            core_gone: Cell::new(false),
        });
        // SAFETY: NSObject's init takes no arguments and returns the object.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let status = on_screen.then(|| {
            let status =
                NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = status.button(mtm) {
                button.setImage(Some(&logo(18.0)));
                button.setAccessibilityLabel(Some(&NSString::from_str("Herro")));
            }
            let menu = NSMenu::new(mtm);
            menu.setAutoenablesItems(false);
            menu.setDelegate(Some(ProtocolObject::from_ref(&*this)));
            status.setMenu(Some(&menu));
            status
        });

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(73.0, PILL_HEIGHT));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: this type keeps the panel, so closing must not free it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSStatusWindowLevel);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setIgnoresMouseEvents(true);
        panel.setHidesOnDeactivate(false);
        // Closing the window hides the app. The pill must still appear.
        panel.setCanHide(false);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary,
        );
        let view = PillView::alloc(mtm).set_ivars(RefCell::default());
        // SAFETY: NSView's designated initializer.
        let view: Retained<PillView> = unsafe { msg_send![super(view), initWithFrame: frame] };
        panel.setContentView(Some(&view));
        let _ = this.ivars().parts.set(Parts {
            status,
            panel,
            view,
        });
        this
    }

    pub fn model(&self) -> Ref<'_, Model> {
        self.ivars().model.borrow()
    }

    pub fn model_mut(&self) -> RefMut<'_, Model> {
        self.ivars().model.borrow_mut()
    }

    pub fn toast(&self) -> &RefCell<Option<Toast>> {
        &self.ivars().toast
    }

    pub fn accuracy(&self) -> &accuracy::Work {
        &self.ivars().accuracy
    }

    pub fn board(&self) -> &NSPasteboard {
        &self.ivars().board
    }

    pub fn on_screen(&self) -> bool {
        self.ivars().on_screen
    }

    // -------------------------------------------------------------- requests

    /// Send a request nobody waits for.
    pub fn send(&self, op: &str, args: Value) {
        // Never wait here. A busy coordinator must not freeze the interface.
        let request = Event::Request(json!({"op":op,"args":args}));
        let _ = self.ivars().requests.try_send(request);
    }

    /// Send a request that must not be lost, such as one that ends a recording.
    /// They keep their order: a late "pause" must not undo a "resume".
    pub fn insist(&self, op: &str, args: Value) {
        let mut outbox = self.ivars().outbox.borrow_mut();
        outbox.push_back(json!({"op":op,"args":args}));
        drop(outbox);
        self.empty_outbox();
    }

    fn empty_outbox(&self) {
        let mut outbox = self.ivars().outbox.borrow_mut();
        while let Some(request) = outbox.pop_front() {
            if let Err(TrySendError::Full(Event::Request(request))) =
                self.ivars().requests.try_send(Event::Request(request))
            {
                outbox.push_front(request);
                return later(0.2, Self::empty_outbox);
            }
        }
    }

    /// Send a request and run `on_reply` with its answer, always later.
    pub fn request(
        &self,
        op: &str,
        args: Value,
        on_reply: impl FnOnce(&Interface, Result<Value, String>) + 'static,
    ) {
        let id = self.ivars().last_id.get() + 1;
        self.ivars().last_id.set(id);
        let waiting = &self.ivars().waiting;
        waiting.borrow_mut().insert(id, Box::new(on_reply));
        let request = Event::Request(json!({"id":id,"op":op,"args":args}));
        if self.ivars().requests.try_send(request).is_err() {
            DispatchQueue::main().exec_async(move || {
                with_interface(|ui| {
                    ui.receive(json!({"id":id,"ok":false,"error":"Herro is busy. Try again."}));
                });
            });
        }
    }

    /// Ask for data and show it. An error goes to the status line.
    fn load(&self, op: &str, args: Value, store: impl FnOnce(&mut Model, Value) + 'static) {
        self.request(op, args, move |ui, result| match result {
            Ok(value) => {
                store(&mut ui.model_mut(), value);
                ui.render();
            }
            Err(error) => ui.error(&error),
        });
    }

    /// Change something, then fetch what the open page shows.
    pub fn change(&self, op: &str, args: Value) {
        self.request(op, args, |ui, result| match result {
            Ok(_) => {
                ui.refresh();
                // The menu must not offer a dictation that was just deleted.
                ui.refresh_recent();
            }
            Err(error) => ui.error(&error),
        });
    }

    pub fn update_settings(
        &self,
        changes: Value,
        done: impl FnOnce(&Interface, Result<(), String>) + 'static,
    ) {
        let saving = &self.ivars().saving;
        saving.set(saving.get() + 1);
        self.request(
            "settings.update",
            json!({"changes":changes}),
            move |ui, result| {
                let saving = &ui.ivars().saving;
                saving.set(saving.get() - 1);
                let result = match result {
                    Ok(settings) => {
                        ui.model_mut().settings = settings;
                        Ok(())
                    }
                    Err(error) => {
                        ui.error(&error);
                        // The core can save a change and then fail to apply it.
                        ui.load("settings.get", json!({}), |model, settings| {
                            model.settings = settings;
                        });
                        Err(error)
                    }
                };
                done(ui, result);
                ui.apply_appearance();
                ui.render();
            },
        );
    }

    /// Controls keep what the user just chose until the core has answered.
    pub fn is_saving(&self) -> bool {
        self.ivars().saving.get() > 0
    }

    fn refresh_recent(&self) {
        self.load("store.history", json!({"limit":RECENT}), |model, rows| {
            model.recent = rows.as_array().cloned().unwrap_or_default();
        });
    }

    /// Ask the core for everything the open page shows.
    pub fn refresh(&self) {
        if !self.is_open() {
            return;
        }
        let list = |value: Value| value.as_array().cloned().unwrap_or_default();
        match self.window().page() {
            Page::Home => {
                self.load("store.stats", json!({}), |model, stats| model.stats = stats);
                self.load_history();
            }
            Page::Dictionary => self.request("store.dictionary", json!({}), move |ui, result| {
                let words = match result {
                    Ok(words) => list(words),
                    Err(error) => return ui.error(&error),
                };
                ui.check_words(&words);
                ui.model_mut().words = words;
                ui.render();
                dictionary::try_sentence(ui);
            }),
            Page::Snippets => self.load("store.snippets", json!({}), move |model, rows| {
                model.snippets = list(rows);
            }),
            Page::Writing => self.load("store.learned_terms", json!({}), move |model, rows| {
                model.learned = list(rows);
            }),
            Page::Accuracy => self.load("accuracy.list", json!({}), accuracy::store_state),
            Page::Settings => {
                self.load("audio.input_devices", json!({}), move |model, names| {
                    model.microphones = list(names)
                        .iter()
                        .filter_map(|name| name.as_str().map(str::to_owned))
                        .collect();
                });
            }
            Page::Scratchpad => {}
        }
        self.render();
    }

    /// One row more than Home shows tells whether there are older ones.
    fn load_history(&self) {
        let (query, limit) = {
            let model = self.model();
            (model.query.clone(), model.limit)
        };
        let args = json!({"query":query,"limit":limit + 1});
        self.load("store.history", args, move |model, rows| {
            if model.query == query && model.limit == limit {
                model.history = rows.as_array().cloned().unwrap_or_default();
                model.older = model.history.len() > limit;
                model.history.truncate(limit);
            }
        });
    }

    pub fn show_older(&self) {
        self.model_mut().limit += HISTORY_STEP;
        self.load_history();
    }

    /// Search a moment after the last keystroke.
    pub fn search_soon(&self) {
        let searches = &self.ivars().searches;
        searches.set(searches.get() + 1);
        let this = searches.get();
        later(0.2, move |ui| {
            if ui.ivars().searches.get() == this {
                ui.search();
            }
        });
    }

    pub fn search(&self) {
        let query = self.window().home.query();
        let mut model = self.model_mut();
        if model.query != query {
            model.query = query;
            model.limit = HISTORY_STEP;
            drop(model);
            self.load_history();
        }
    }

    /// Spellings that are ordinary words also change normal speech.
    fn check_words(&self, words: &[Value]) {
        let spellings: Vec<&Value> = words
            .iter()
            .filter_map(|word| word["sounds_like"].as_array())
            .flatten()
            .collect();
        if spellings.is_empty() {
            return;
        }
        let args = json!({"words":spellings});
        self.request("windows.ordinary_words", args, |ui, result| {
            // Only advice, so a failure here needs no message.
            if let Ok(found) = result {
                ui.model_mut().risky = found
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|word| word.as_str().map(str::to_lowercase))
                    .collect();
                ui.render();
            }
        });
    }

    // ---------------------------------------------------------------- window

    /// Built on first use, so Herro stays small while it only dictates.
    pub fn window(&self) -> &Window {
        self.ivars().window.get_or_init(|| Window::new(self))
    }

    pub fn is_open(&self) -> bool {
        self.ivars().open.get()
    }

    /// Bring what the model says to the screen.
    pub fn render(&self) {
        if self.is_open() {
            self.window().render(self);
        }
    }

    /// Only the user's own act may call this. It takes the focus.
    pub fn open_window(&self, page: Option<Page>) {
        self.ivars().open.set(true);
        self.apply_appearance();
        self.go(page.unwrap_or(self.window().page()));
        if self.on_screen() {
            let application = NSApplication::sharedApplication(self.mtm());
            // A Dock icon and a place in Cmd+Tab while the window is open.
            application.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            self.window().window.deminiaturize(None);
            self.window().window.makeKeyAndOrderFront(None);
            application.activate();
        }
    }

    /// Hide the window. Herro keeps running in the menu bar.
    pub fn close_window(&self) {
        self.leave_page();
        self.ivars().open.set(false);
        self.window().close_sheet();
        if self.on_screen() {
            let application = NSApplication::sharedApplication(self.mtm());
            self.window().window.orderOut(None);
            if application.isActive() {
                // Hiding gives the keyboard back to the app used before.
                application.hide(None);
            }
            application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }

    pub fn go(&self, page: Page) {
        if page != self.window().page() {
            self.leave_page();
        }
        self.window().show(page);
        self.refresh();
    }

    /// Nothing may keep listening after its page is gone.
    fn leave_page(&self) {
        self.end_capture();
        accuracy::leave(self);
    }

    /// Open the Scratchpad with a dictation, because the user asked to.
    pub fn review(&self, kept: &Kept) {
        self.window().scratchpad.present(kept);
        self.open_window(Some(Page::Scratchpad));
    }

    fn apply_appearance(&self) {
        // SAFETY: constants that AppKit exports.
        let name = match self.model().settings["appearance"].as_str() {
            Some("light") => Some(unsafe { NSAppearanceNameAqua }),
            Some("dark") => Some(unsafe { NSAppearanceNameDarkAqua }),
            _ => None,
        };
        let appearance = name.and_then(NSAppearance::appearanceNamed);
        NSApplication::sharedApplication(self.mtm()).setAppearance(appearance.as_deref());
    }

    pub fn copy(&self, text: &str) {
        let board = &self.ivars().board;
        board.clearContents();
        // SAFETY: a constant string that AppKit exports.
        board.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    }

    pub fn open_folder(&self) {
        let folder = NSString::from_str(&self.model().profile.to_string_lossy());
        if self.on_screen() {
            NSWorkspace::sharedWorkspace().openURL(&NSURL::fileURLWithPath(&folder));
        }
    }

    /// Ask macOS for a permission, on the user's click.
    pub fn allow(&self, index: usize) {
        let Some((name, page)) = PERMISSIONS.get(index) else {
            return;
        };
        if !self.on_screen() {
            return;
        }
        // Asking adds Herro to the list, so the user only flips a switch.
        // SAFETY: standard permission requests, made on the user's click.
        unsafe {
            if *name == "Accessibility" {
                ffi::CGRequestPostEventAccess();
            } else {
                ffi::CGRequestListenEventAccess();
            }
        }
        let address = format!("x-apple.systempreferences:com.apple.preference.security?{page}");
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(&address)) {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    // ------------------------------------------------------------- shortcuts

    pub fn start_capture(&self, who: Shortcut) {
        self.end_capture();
        {
            let mut model = self.model_mut();
            model.capture = Some(who);
            model.capture_keys = String::new();
            model.capture_problem = None;
        }
        self.request("hook.capture", json!({}), |ui, result| {
            if let Err(error) = result {
                ui.model_mut().capture = None;
                ui.error(&error);
            }
        });
        if who == Shortcut::Menu {
            self.show(Pill::Message("Press the new shortcut, then let go".into()));
        }
        self.render();
    }

    pub fn end_capture(&self) {
        let was = self.model_mut().capture.take();
        if was.is_some() {
            self.insist("hook.cancel_capture", json!({}));
            self.render();
        }
    }

    /// Keys belong to the new shortcut while Herro waits for one. Without this
    /// they would also press buttons or type in the window.
    pub fn swallow_key(&self, escape: bool) -> bool {
        if self.model().capture.is_none() {
            return false;
        }
        if escape {
            self.end_capture();
        }
        true
    }

    pub fn set_shortcut(&self, who: Shortcut, spec: &str) {
        self.end_capture();
        self.model_mut().capture_problem = None;
        let changes = if who == Shortcut::Restore {
            json!({"quick_shortcuts":{"restore":spec}})
        } else {
            json!({"hotkey":spec})
        };
        let spec = spec.to_owned();
        self.update_settings(changes, move |ui, result| {
            if let Err(error) = result {
                ui.model_mut().capture_problem = Some((who, error));
            } else if who == Shortcut::Menu {
                ui.message(&format!("Shortcut is now {}", keys::label(&spec)));
            }
        });
    }

    fn captured(&self, data: &Value) {
        let Some(who) = self.model().capture else {
            return;
        };
        if data["done"] != true {
            let keys: Vec<String> = data["keys"]
                .as_array()
                .into_iter()
                .flatten()
                .map(Value::to_string)
                .collect();
            let keys = keys::label(&keys.join("+"));
            if who == Shortcut::Menu {
                self.show(Pill::Message(keys.clone()));
            }
            self.model_mut().capture_keys = keys;
            return self.render();
        }
        self.end_capture();
        let args = json!({"keys":data["keys"]});
        self.request("hook.validate_capture", args, move |ui, result| {
            let result = result.unwrap_or_else(|error| json!({"error":error}));
            if let Some(spec) = result["spec"].as_str() {
                return ui.set_shortcut(who, spec);
            }
            let why = keys::mac_names(result["error"].as_str().unwrap_or(""));
            if who == Shortcut::Menu {
                // Esc has no error. It only means the user changed their mind.
                ui.message(if why.is_empty() {
                    "Shortcut not changed"
                } else {
                    &why
                });
            } else if !why.is_empty() {
                ui.model_mut().capture_problem = Some((who, why));
            }
            ui.render();
        });
    }

    // ----------------------------------------------------------- corrections

    /// The user's answer. The core closes the offer, not this side.
    pub fn answer(&self, accept: bool) {
        let Some(offer) = self.model().offer.clone() else {
            return;
        };
        if let Some(toast) = &*self.ivars().toast.borrow() {
            toast.answered(true);
        }
        let op = if accept {
            "learning.accept"
        } else {
            "learning.deny"
        };
        let id = offer["id"].clone();
        self.request(op, json!({"id":id}), move |ui, result| match result {
            Ok(_) => {
                ui.close_offer(&id);
                ui.refresh();
            }
            Err(error) => {
                if let Some(toast) = &*ui.ivars().toast.borrow() {
                    toast.answered(false);
                }
                ui.error(&error);
            }
        });
    }

    fn offered(&self, data: &Value) {
        self.model_mut().offer = Some(data.clone());
        let mut toast = self.ivars().toast.borrow_mut();
        match &*toast {
            Some(toast) if toast.id == data["id"] => toast.count(data),
            _ => *toast = Some(Toast::new(self, data)),
        }
    }

    fn close_offer(&self, id: &Value) {
        let current = self
            .model()
            .offer
            .as_ref()
            .is_some_and(|offer| offer["id"] == *id);
        if current {
            self.model_mut().offer = None;
            self.ivars().toast.take();
        }
    }

    /// The screen the user is working on.
    pub fn pointer_screen(&self) -> Option<Retained<NSScreen>> {
        let pointer = NSEvent::mouseLocation();
        let inside = |screen: &Retained<NSScreen>| {
            let frame = screen.frame();
            pointer.x >= frame.origin.x
                && pointer.x < frame.origin.x + frame.size.width
                && pointer.y >= frame.origin.y
                && pointer.y < frame.origin.y + frame.size.height
        };
        NSScreen::screens(self.mtm())
            .iter()
            .find(inside)
            .or_else(|| NSScreen::mainScreen(self.mtm()))
    }

    /// Put a panel on the screen without taking the focus.
    pub fn show_panel(&self, panel: &NSPanel) {
        if self.on_screen() {
            // Closing the window hides the app, and nothing shows until this.
            let application = NSApplication::sharedApplication(self.mtm());
            if application.isHidden() {
                // The user hid the window. Only the panel may come back.
                if let Some(window) = self.ivars().window.get() {
                    window.window.orderOut(None);
                }
                application.unhideWithoutActivation();
            }
            panel.orderFrontRegardless();
        }
    }

    /// Show the pill at the bottom of the screen that has the pointer.
    pub fn show(&self, pill: Pill) {
        let Some(parts) = self.ivars().parts.get() else {
            return;
        };
        self.ivars().shown.set(self.ivars().shown.get() + 1);
        let width = match &pill {
            Pill::Hidden => {
                parts.panel.orderOut(None);
                parts.view.ivars().borrow_mut().pill = pill;
                return;
            }
            Pill::Listening { locked: false } => 73.0,
            Pill::Listening { locked: true } => 103.0,
            Pill::Message(text) => (styled(text).size().width + 28.0).clamp(91.0, 700.0),
        };
        let changed = {
            let mut state = parts.view.ivars().borrow_mut();
            let changed = state.pill != pill;
            state.pill = pill;
            changed
        };
        if changed || !parts.panel.isVisible() {
            if let Some(screen) = self.pointer_screen() {
                let area = screen.visibleFrame();
                let origin = NSPoint::new(
                    area.origin.x + (area.size.width - width) / 2.0,
                    area.origin.y + 28.0,
                );
                parts
                    .panel
                    .setFrame_display(NSRect::new(origin, NSSize::new(width, PILL_HEIGHT)), true);
            }
            self.show_panel(&parts.panel);
        }
        parts.view.setNeedsDisplay(true);
    }

    /// Say something in the pill and in the window's status line.
    pub fn message(&self, text: &str) {
        self.model_mut().status = text.to_owned();
        self.render();
        self.show(Pill::Message(one_line(text, 90)));
        let shown = self.ivars().shown.get();
        let seconds = (text.chars().count() as f64 * 0.05).clamp(1.8, 6.0);
        later(seconds, move |interface| {
            if interface.ivars().shown.get() == shown {
                interface.show(Pill::Hidden);
            }
        });
    }

    pub fn error(&self, text: &str) {
        self.message(text);
    }

    pub fn receive(&self, message: Value) {
        if let Some(id) = message["id"].as_u64() {
            let reply = self.ivars().waiting.borrow_mut().remove(&id);
            if let Some(reply) = reply {
                let error = message["error"].as_str().unwrap_or("That did not work");
                reply(
                    self,
                    if message["ok"] == true {
                        Ok(message["result"].clone())
                    } else {
                        Err(error.to_owned())
                    },
                );
            }
            return;
        }
        let data = &message["data"];
        let text = data.as_str().unwrap_or("");
        match message["event"].as_str().unwrap_or("") {
            "state" => {
                {
                    let mut model = self.model_mut();
                    model.settings = data["settings"].clone();
                    model.engine = data["engine_status"].as_str().unwrap_or("").to_owned();
                    model.status = model.engine.clone();
                    model.paused = data["paused"] == true;
                    if let Some(profile) = data["profile"].as_str() {
                        model.profile = PathBuf::from(profile);
                    }
                }
                if let Some(button) = self.status_button() {
                    button.setAppearsDisabled(data["paused"] == true);
                }
                self.apply_appearance();
                self.render();
            }
            "engine" => {
                {
                    let mut model = self.model_mut();
                    model.engine = text.to_owned();
                    model.status = text.to_owned();
                }
                self.render();
                if text.starts_with("Model failed") {
                    self.message(text);
                }
            }
            "recording" => self.recording(data),
            "working" if data == true => {
                self.model_mut().writing += 1;
                self.show(Pill::Message("Writing…".into()));
            }
            "working" | "input_sent" => {
                if data == false {
                    let mut model = self.model_mut();
                    model.writing = model.writing.saturating_sub(1);
                }
                let writing = Pill::Message("Writing…".into());
                if self.pill() == writing {
                    self.show(Pill::Hidden);
                }
            }
            "message" => self.message(text),
            "error" => self.error(text),
            "review" => self.keep(data),
            "history_changed" => {
                self.refresh_recent();
                if self.is_open() && self.window().page() == Page::Home {
                    self.refresh();
                }
            }
            "correction" => self.offered(data),
            "correction_closed" => {
                self.close_offer(&data["id"]);
                if self.is_open() && self.window().page() == Page::Writing {
                    self.refresh();
                }
            }
            "hook_capture" => self.captured(data),
            // Its replacement does not know that a new shortcut was wanted.
            "hook_lost" => self.end_capture(),
            "accuracy_progress" => {
                if let Some(window) = self.ivars().window.get() {
                    window.accuracy.say(&accuracy::plain_names(text));
                }
            }
            "show" => self.open_window(None),
            _ => {}
        }
    }

    fn status_button(&self) -> Option<Retained<NSStatusBarButton>> {
        self.ivars()
            .parts
            .get()?
            .status
            .as_ref()?
            .button(self.mtm())
    }

    pub fn pill_view(&self) -> Retained<PillView> {
        self.ivars()
            .parts
            .get()
            .expect("built in `new`")
            .view
            .clone()
    }

    pub fn pill(&self) -> Pill {
        self.ivars()
            .parts
            .get()
            .map(|parts| parts.view.ivars().borrow().pill.clone())
            .unwrap_or_default()
    }

    /// A dictation could not be typed. Keep it, and do not take the focus.
    fn keep(&self, data: &Value) {
        let part = |key: &str| data[key].as_str().unwrap_or("").to_owned();
        let kept = Kept {
            raw: part("raw"),
            text: part("text"),
            message: part("message"),
            scope: data["scope"].as_str().unwrap_or("global").to_owned(),
        };
        let why = if kept.message.is_empty() {
            "Not typed"
        } else {
            &kept.message
        };
        let why = format!("{why}. It's in the Herro menu.");
        if !kept.text.is_empty() {
            // Never put a new dictation over words the user is typing.
            let scratchpad = &self.window().scratchpad;
            if !(self.is_open() && scratchpad.in_use()) {
                scratchpad.present(&kept);
            }
            let mut model = self.model_mut();
            model.kept.insert(0, kept);
            model.kept.truncate(5);
        }
        self.message(&why);
    }

    fn recording(&self, data: &Value) {
        self.model_mut().dictating = data["active"] == true;
        if data["active"] != true {
            if let Some(parts) = self.ivars().parts.get() {
                parts.view.ivars().borrow_mut().levels = [0.0; BARS];
                let listening = matches!(parts.view.ivars().borrow().pill, Pill::Listening { .. });
                if listening {
                    self.show(Pill::Hidden);
                }
            }
            return;
        }
        let locked = data["locked"] == true;
        // A quick tap is not a dictation, so nothing appears for it.
        if data["feedback"] != true && !locked {
            return;
        }
        if let Some(parts) = self.ivars().parts.get() {
            let mut state = parts.view.ivars().borrow_mut();
            let last = state.levels[BARS - 1];
            let goal = bar_height(data["level"].as_f64().unwrap_or(0.0));
            state.levels.rotate_left(1);
            state.levels[BARS - 1] = last + (goal - last) * if goal > last { 0.7 } else { 0.4 };
        }
        self.show(Pill::Listening { locked });
    }

    fn ask_for_word(&self) {
        let mtm = self.mtm();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("Add a word or name"));
        alert.setInformativeText(&NSString::from_str(
            "Herro will spell it this way. If Herro keeps writing something else, put that in the second box.",
        ));
        alert.addButtonWithTitle(&NSString::from_str("Add"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let boxes = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(240.0, 56.0)),
        );
        let text_box = |y: f64, hint: &str| {
            let frame = NSRect::new(NSPoint::new(0.0, y), NSSize::new(240.0, 24.0));
            let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), frame);
            field.setPlaceholderString(Some(&NSString::from_str(hint)));
            boxes.addSubview(&field);
            field
        };
        let field = text_box(32.0, "Right spelling");
        let wrong = text_box(0.0, "What Herro writes now (optional)");
        // SAFETY: both boxes live as long as the alert that shows them.
        unsafe { field.setNextKeyView(Some(&wrong)) };
        alert.setAccessoryView(Some(&boxes));
        alert.window().setInitialFirstResponder(Some(&field));
        NSApplication::sharedApplication(mtm).activate();
        if alert.runModal() == NSAlertFirstButtonReturn {
            let word = field.stringValue().to_string();
            let word = word.trim();
            if !word.is_empty() {
                let wrong = wrong.stringValue().to_string();
                self.add_to_dictionary(word, wrong.trim(), |ui, result| match result {
                    Ok(()) => ui.message("Added to your dictionary"),
                    Err(error) => ui.error(&error),
                });
            }
        }
    }

    /// Saving replaces an entry, so keep the corrections it already has.
    pub fn add_to_dictionary(
        &self,
        word: &str,
        wrong: &str,
        done: impl FnOnce(&Interface, Result<(), String>) + 'static,
    ) {
        let (word, wrong) = (word.to_owned(), wrong.to_owned());
        self.request("store.dictionary", json!({}), move |ui, result| {
            let words = match result {
                Ok(words) => words,
                Err(error) => return done(ui, Err(error)),
            };
            let old = words.as_array().into_iter().flatten().find(|entry| {
                entry["word"]
                    .as_str()
                    .is_some_and(|old| old.to_lowercase() == word.to_lowercase())
            });
            let mut corrections: Vec<&str> = old
                .and_then(|entry| entry["sounds_like"].as_array())
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            for wrong in wrong.split(',').map(str::trim) {
                if !wrong.is_empty() && !corrections.contains(&wrong) {
                    corrections.push(wrong);
                }
            }
            ui.request(
                "store.upsert_word",
                json!({"word":word,"sounds_like":corrections.join(", ")}),
                move |ui, result| {
                    done(ui, result.map(|_| ()));
                    ui.refresh();
                },
            );
        });
    }

    /// Build the menu each time it opens, so it always shows the present state.
    pub fn fill(&self, menu: &NSMenu) {
        menu.removeAllItems();
        let model = self.ivars().model.borrow();
        let mut copies = self.ivars().copies.borrow_mut();
        copies.clear();
        let mtm = self.mtm();
        let add = |menu: &NSMenu, title: &str, action: Option<objc2::runtime::Sel>, tag: isize| {
            // SAFETY: every action below is a method on this class that takes
            // the menu item, and this object outlives the menu.
            let item = unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    action,
                    &NSString::new(),
                );
                item.setTarget(Some(self));
                item
            };
            item.setTag(tag);
            item.setEnabled(action.is_some());
            menu.addItem(&item);
            item
        };
        let line = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
        let submenu = |title: &str| {
            let inner = NSMenu::new(mtm);
            inner.setAutoenablesItems(false);
            let item = add(menu, title, None, 0);
            item.setEnabled(true);
            item.setSubmenu(Some(&inner));
            inner
        };

        let shortcut = keys::label(model.settings["hotkey"].as_str().unwrap_or(""));
        let status = if model.paused {
            "Paused".to_owned()
        } else if model.engine.starts_with("Ready") {
            format!("Hold {shortcut} and talk")
        } else {
            one_line(&model.engine, 60)
        };
        add(menu, &status, None, 0);
        add(menu, "Open Herro", Some(sel!(openWindow:)), 0);
        for (index, (name, _)) in PERMISSIONS.iter().enumerate() {
            if !has_permission(name) {
                let title = format!("Allow {name}…");
                add(menu, &title, Some(sel!(allowPermission:)), index as isize);
            }
        }
        if let Some(offer) = &model.offer {
            let word = |key: &str| one_line(offer[key].as_str().unwrap_or(""), 30);
            let title = format!("Always write “{}” for “{}”", word("new"), word("old"));
            line(menu);
            add(menu, &title, Some(sel!(answerOffer:)), 1);
            add(menu, "Don't learn this", Some(sel!(answerOffer:)), 0);
        }
        if !model.kept.is_empty() {
            line(menu);
            add(menu, "Not typed. Click to copy.", None, 0);
            for kept in &model.kept {
                let tag = copies.len() as isize;
                add(menu, &one_line(&kept.text, 60), Some(sel!(copyText:)), tag);
                copies.push(kept.text.clone());
            }
            add(menu, "Review the newest one…", Some(sel!(reviewKept:)), 0);
        }
        line(menu);
        let recent = submenu("Copy a recent dictation");
        for entry in &model.recent {
            let text = entry["text"].as_str().unwrap_or("");
            let tag = copies.len() as isize;
            add(&recent, &one_line(text, 60), Some(sel!(copyText:)), tag);
            copies.push(text.to_owned());
        }
        if model.recent.is_empty() {
            add(&recent, "Nothing yet", None, 0);
        }
        add(menu, "Add a word…", Some(sel!(addWord:)), 0);
        let change = if model.capture.is_some() {
            "Keep the present shortcut"
        } else {
            "Change the shortcut…"
        };
        add(menu, change, Some(sel!(changeShortcut:)), 0);
        let options = submenu("Options");
        for (index, (key, title)) in OPTIONS.iter().enumerate() {
            let item = add(&options, title, Some(sel!(toggleOption:)), index as isize);
            item.setState(if model.settings[*key] == true {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
        line(menu);
        let pause = if model.paused { "Resume" } else { "Pause" };
        add(menu, pause, Some(sel!(pause:)), 0);
        add(menu, "Quit Herro", Some(sel!(quit:)), 0);
    }
}

thread_local! {
    /// The one interface. It exists only on the main thread.
    static INTERFACE: OnceCell<Retained<Interface>> = const { OnceCell::new() };
}

pub fn with_interface(work: impl FnOnce(&Interface)) {
    INTERFACE.with(|cell| {
        if let Some(interface) = cell.get() {
            work(interface);
        }
    });
}

/// Make a control's closure that works on the one interface. Closures hold no
/// views, so no view can keep itself alive.
pub fn act(work: impl Fn(&Interface) + 'static) -> impl Fn() + 'static {
    move || with_interface(&work)
}

pub fn install(interface: &Retained<Interface>) {
    INTERFACE.with(|cell| {
        let _ = cell.set(interface.clone());
    });
}

pub fn later(seconds: f64, work: impl FnOnce(&Interface) + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs_f64(seconds));
        DispatchQueue::main().exec_async(move || with_interface(work));
    });
}

/// Hands the coordinator's messages to the main thread.
struct ToInterface {
    partial: Vec<u8>,
}

impl std::io::Write for ToInterface {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.partial.extend_from_slice(bytes);
        while let Some(end) = self.partial.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            if let Ok(message) = serde_json::from_slice::<Value>(&line) {
                DispatchQueue::main()
                    .exec_async(move || with_interface(|interface| interface.receive(message)));
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Run Herro until the user quits. Must be called on the main thread.
pub fn run(
    profile: PathBuf,
    project: PathBuf,
    background: bool,
    instance: Option<InstanceGuard>,
    job: Option<Arc<Job>>,
) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the interface must start on the main thread")?;
    let application = NSApplication::sharedApplication(mtm);
    // A menu bar app: no Dock icon, and it never comes to the front by itself.
    application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let (requests, events) = mpsc::sync_channel(256);
    let board = NSPasteboard::generalPasteboard();
    let interface = Interface::new(mtm, requests.clone(), true, board);
    install(&interface);
    application.setDelegate(Some(ProtocolObject::from_ref(&*interface)));
    application.setMainMenu(Some(&main_menu(mtm)));
    watch_keys();
    let failure = Arc::new(Mutex::new(None));
    let reported = failure.clone();
    let coordinator = std::thread::Builder::new()
        .name("herro-coordinator".into())
        .spawn(move || {
            let output = crate::ipc::new_output(Box::new(ToInterface {
                partial: Vec::new(),
            }));
            let result = (|| {
                let unused = PathBuf::new();
                let mut app = App::new(profile, project, unused, output, requests, false, job)?;
                app.start_runtime()?;
                while !app.quitting {
                    match events.recv_timeout(Duration::from_millis(20)) {
                        Ok(event) => app.receive(event),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    app.tick();
                    if instance
                        .as_ref()
                        .is_some_and(InstanceGuard::take_show_request)
                    {
                        let _ = app.dispatch("app.show", &json!({}));
                    }
                }
                app.shutdown();
                Ok(())
            })();
            if let Err(error) = result {
                *reported.lock().unwrap_or_else(|e| e.into_inner()) = Some(error);
            }
            DispatchQueue::main().exec_async(|| {
                if let Some(mtm) = MainThreadMarker::new() {
                    let application = NSApplication::sharedApplication(mtm);
                    let mut leaving = false;
                    with_interface(|ui| {
                        ui.ivars().core_gone.set(true);
                        leaving = ui.ivars().leaving.get();
                    });
                    if leaving {
                        // Does not return. The core has already shut down.
                        application.replyToApplicationShouldTerminate(true);
                    }
                    application.stop(None);
                    // `stop` takes effect after one more event, so send one.
                    let wake = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                        NSEventType::ApplicationDefined,
                        NSPoint::new(0.0, 0.0),
                        NSEventModifierFlags::empty(),
                        0.0,
                        0,
                        None,
                        0,
                        0,
                        0,
                    );
                    if let Some(wake) = wake {
                        application.postEvent_atStart(&wake, true);
                    }
                }
            });
        })
        .map_err(|error| format!("start the coordinator: {error}"))?;

    // Without this macOS may slow the timer below while Herro sits in the
    // background, and the core would pause dictation. The Mac can still sleep.
    let _awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Listening for the dictation shortcut"),
    );
    // The coordinator pauses dictation if these stop, so a frozen interface
    // can never leave a recording running unseen. Common modes keep the beat
    // going while the menu is open.
    // SAFETY: `beat:` takes the timer, and the interface outlives the timer.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            0.8,
            &interface,
            sel!(beat:),
            None,
            true,
        );
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
    interface.send("app.heartbeat", json!({}));
    interface.refresh_recent();
    if !background {
        let missing = PERMISSIONS.iter().any(|(name, _)| !has_permission(name));
        interface.open_window(Some(if missing { Page::Settings } else { Page::Home }));
    }
    application.run();
    let _ = coordinator.join();
    match failure.lock().unwrap_or_else(|e| e.into_inner()).take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Keep the keys of a new shortcut away from the window.
fn watch_keys() {
    let handler = block2::RcBlock::new(|event: NonNull<NSEvent>| {
        // SAFETY: AppKit lends a valid key event for this call.
        let escape = unsafe { event.as_ref() }.keyCode() == 53;
        let mut swallow = false;
        with_interface(|ui| swallow = ui.swallow_key(escape));
        if swallow {
            std::ptr::null_mut()
        } else {
            event.as_ptr()
        }
    });
    // SAFETY: the block returns the event it was given, or null to drop it.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    };
    // It stays until Herro quits.
    std::mem::forget(monitor);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_lines_are_short_and_bars_follow_the_voice() {
        assert_eq!(one_line("a\n b", 10), "a b");
        assert_eq!(one_line("abcdefghij", 5), "abcd…");
        assert_eq!(bar_height(0.0), 0.0);
        assert!(bar_height(0.02) > bar_height(0.005));
        assert!(bar_height(1.0) <= 1.0);
    }

    #[test]
    fn every_menu_option_is_a_real_setting() {
        let defaults = crate::settings::defaults();
        assert!(OPTIONS.iter().all(|(key, _)| defaults[*key].is_boolean()));
    }
}
