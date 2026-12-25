//! Herro's window: the sidebar, the page beside it, and small dialogs.
use super::kit::{self, Flow, Kind, Look, Text, Tint, fill, fit, tall, wide};
use super::pages::{
    accuracy::Accuracy, dictionary::Dictionary, home::Home, scratchpad::Scratchpad,
    settings::Settings, snippets::Snippets, writing::Writing,
};
use super::ui::{Interface, act, one_line};
use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::json;
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Dictionary,
    Writing,
    Snippets,
    Scratchpad,
    Accuracy,
    Settings,
}

/// Every page in sidebar order, with its name and icon. The icons are the ones
/// in `herro/theme.py`.
pub const PAGES: [(Page, &str, &str); 7] = [
    (
        Page::Home,
        "Home",
        r#"<path d="m3 9 7-6 7 6v8H5V9m3 8v-5h4v5"/>"#,
    ),
    (
        Page::Dictionary,
        "Dictionary",
        r#"<path d="M10 5c-3-2-5-2-7-1v12c2-1 4-1 7 1m0-12c3-2 5-2 7-1v12c-2-1-4-1-7 1V5"/>"#,
    ),
    (
        Page::Writing,
        "Writing",
        r#"<path d="m4 13-1 4 4-1L17 6l-3-3L4 13Zm8-8 3 3M5 12l3 3"/>"#,
    ),
    (
        Page::Snippets,
        "Snippets",
        r#"<rect x="6" y="3" width="11" height="12" rx="2"/><path d="M13 17H5a2 2 0 0 1-2-2V7m6 0h5m-5 3h5"/>"#,
    ),
    (
        Page::Scratchpad,
        "Scratchpad",
        r#"<rect x="3" y="3" width="14" height="14" rx="2"/><path d="M6 7h8M6 10h8m-8 3h5"/>"#,
    ),
    (
        Page::Accuracy,
        "Accuracy",
        r#"<path d="M3 3v14h14M6 13l3-4 3 2 4-6"/>"#,
    ),
    (
        Page::Settings,
        "Settings",
        r#"<circle cx="10" cy="10" r="3"/><path d="m8 3 .5-1h3l.5 1 2 .8 1.2-.2 1.5 2.6-.7 1.1.2 2.2.8 1v3l-1 .5-.8 2-1.1.6-1.5-.3-2 .7h-3l-.5-1-2-.8-1.2.2L2.9 12l.7-1.1-.2-2.2-.8-1 1.5-2.6 1.1.1L8 3Z"/>"#,
    ),
];
const SUN: &str = r#"<circle cx="10" cy="10" r="3"/><path d="M10 1v2m0 14v2M1 10h2m14 0h2M3.6 3.6 5 5m10 10 1.4 1.4M3.6 16.4 5 15M15 5l1.4-1.4"/>"#;
const MOON: &str = r#"<path d="M16.5 12A7 7 0 0 1 8 3.5 7 7 0 1 0 16.5 12Z"/>"#;

pub struct Window {
    pub window: Retained<NSWindow>,
    stage: Retained<kit::Stack>,
    pub nav: Vec<Retained<kit::Button>>,
    pub theme: Retained<kit::Button>,
    status: Retained<NSTextField>,
    page: Cell<Page>,
    pub sheet: RefCell<Option<Retained<NSWindow>>>,
    pub home: Home,
    pub dictionary: Dictionary,
    pub writing: Writing,
    pub snippets: Snippets,
    pub scratchpad: Scratchpad,
    pub accuracy: Accuracy,
    pub settings: Settings,
}

fn size(width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height))
}

fn make_window(
    mtm: MainThreadMarker,
    frame: NSRect,
    style: NSWindowStyleMask,
) -> Retained<NSWindow> {
    // SAFETY: the designated initializer, on the main thread. The caller keeps
    // the window, so closing it must not free it.
    unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    }
}

/// The lavender square with three bars, as in `theme.icon_pixmap`.
pub fn logo(side: f64) -> Retained<NSImage> {
    let draw = block2::RcBlock::new(move |rect: NSRect| {
        let bar = |x: f64, y: f64, w: f64, h: f64, radius: f64| {
            let place = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(place, radius, radius).fill();
        };
        let side = rect.size.width;
        kit::color(Tint::Lavender).setFill();
        bar(0.0, 0.0, side, side, side * 0.26);
        kit::color(Tint::OnLavender).setFill();
        let (w, gap) = (side * 0.13, side * 0.085);
        let start = (side - (3.0 * w + 2.0 * gap)) / 2.0;
        for (index, part) in [0.26, 0.54, 0.38].iter().enumerate() {
            let h = side * part;
            let x = start + index as f64 * (w + gap);
            bar(x, (side - h) / 2.0, w, h, w / 2.0);
        }
        objc2::runtime::Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(side, side), false, &draw)
}

impl Window {
    pub fn new(ui: &Interface) -> Self {
        let mtm = MainThreadMarker::new().expect("interface code runs on the main thread");
        let nav: Vec<_> = PAGES
            .iter()
            .map(|(page, title, icon)| {
                let page = *page;
                kit::icon_button(title, Kind::Nav, icon, act(move |ui| ui.go(page)))
            })
            .collect();
        let theme = kit::icon_button(
            "",
            Kind::Icon,
            MOON,
            act(|ui| {
                let mode = if ui.window().is_dark() {
                    "light"
                } else {
                    "dark"
                };
                ui.update_settings(json!({"appearance":mode}), |_, _| {});
            }),
        );
        let status = kit::label("", Text::Meta);
        status.setMaximumNumberOfLines(6);
        let mark = NSImageView::imageViewWithImage(&logo(30.0), mtm);
        // The name beside it already says it.
        mark.setAccessibilityElement(false);
        let brand = kit::row(
            8.0,
            vec![
                kit::sized(&mark, 30.0, 30.0),
                fit(&kit::label("Herro", Text::Wordmark)),
            ],
        );
        let mut side = vec![fit(&brand), tall(&kit::column(0.0, Vec::new()), 6.0)];
        side.extend(nav[..6].iter().map(|button| fit(button)));
        side.push(tall(&kit::column(0.0, Vec::new()), 1.0).growing());
        side.push(fit(&kit::row(4.0, vec![fill(&nav[6]), fit(&theme)])));
        side.push(fit(&kit::stack(
            Flow::Column,
            Look::Plain,
            0.0,
            (10.0, 8.0, 8.0),
            vec![fit(&status)],
        )));
        let sidebar = kit::stack(Flow::Column, Look::Plain, 4.0, (6.0, 12.0, 4.0), side);
        let stage = kit::stack(Flow::Fill, Look::Content, 0.0, (1.0, 1.0, 1.0), Vec::new());
        let right = kit::stack(
            Flow::Fill,
            Look::Plain,
            0.0,
            (0.0, 0.0, 8.0),
            vec![fill(&stage)],
        );
        let margin = kit::column(0.0, Vec::new());
        let root = kit::stack(
            Flow::Panes,
            Look::Window,
            0.0,
            (0.0, 0.0, 0.0),
            vec![wide(&sidebar, 216.0), fill(&right), wide(&margin, 8.0)],
        );
        let window = make_window(
            mtm,
            size(1120.0, 780.0),
            NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable
                | NSWindowStyleMask::Resizable,
        );
        window.setTitle(&NSString::from_str("Herro"));
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setBackgroundColor(Some(&kit::color(Tint::Side)));
        window.setContentMinSize(NSSize::new(840.0, 520.0));
        window.setTabbingMode(NSWindowTabbingMode::Disallowed);
        window.setRestorable(false);
        // Hiding a full screen window would leave an empty black space.
        window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenNone);
        window.setAutorecalculatesKeyViewLoop(true);
        window.setContentView(Some(&root));
        window.setDelegate(Some(ProtocolObject::from_ref(ui)));
        window.center();
        Self {
            window,
            stage,
            nav,
            theme,
            status,
            page: Cell::new(Page::Home),
            sheet: RefCell::default(),
            home: Home::new(),
            dictionary: Dictionary::new(),
            writing: Writing::new(),
            snippets: Snippets::new(),
            scratchpad: Scratchpad::new(),
            accuracy: Accuracy::new(),
            settings: Settings::new(),
        }
    }

    pub fn page(&self) -> Page {
        self.page.get()
    }

    pub fn is_dark(&self) -> bool {
        kit::is_dark(&self.window.effectiveAppearance())
    }

    fn view(&self, page: Page) -> &NSView {
        match page {
            Page::Home => &self.home.view,
            Page::Dictionary => &self.dictionary.view,
            Page::Writing => &self.writing.view,
            Page::Snippets => &self.snippets.view,
            Page::Scratchpad => &self.scratchpad.view,
            Page::Accuracy => &self.accuracy.view,
            Page::Settings => &self.settings.view,
        }
    }

    pub fn show(&self, page: Page) {
        if page != self.page.get() {
            self.close_sheet();
            // End any edit first, so the field keeps what was typed.
            self.window.makeFirstResponder(None);
        }
        self.page.set(page);
        self.stage.set_items(vec![fill(self.view(page))]);
    }

    pub fn render(&self, ui: &Interface) {
        let page = self.page.get();
        for (button, (own, ..)) in self.nav.iter().zip(PAGES) {
            button.set_on(own == page);
        }
        if self.is_dark() {
            self.theme.set_icon(SUN, "Switch to light mode");
        } else {
            self.theme.set_icon(MOON, "Switch to dark mode");
        }
        let status = ui.model().status.clone();
        kit::set_text(&self.status, &format!("● {}", one_line(&status, 160)));
        self.status.setToolTip(Some(&NSString::from_str(&status)));
        match page {
            Page::Home => self.home.render(ui),
            Page::Dictionary => self.dictionary.render(ui),
            Page::Writing => self.writing.render(ui),
            Page::Snippets => self.snippets.render(ui),
            Page::Scratchpad => {}
            Page::Accuracy => self.accuracy.render(ui),
            Page::Settings => self.settings.render(ui),
        }
    }

    // --------------------------------------------------------------- dialogs

    /// Show a dialog attached to the window. It does not stop the main loop,
    /// so the heartbeat and the pill go on.
    pub fn open_sheet(&self, on_screen: bool, title: &str, width: f64, items: Vec<kit::Item>) {
        self.close_sheet();
        let mut all = vec![fit(&kit::label(title, Text::Heading))];
        all.extend(items);
        let body = kit::stack(Flow::Column, Look::Sheet, 14.0, (22.0, 24.0, 20.0), all);
        let frame = size(width, body.height_for(width));
        let sheet = make_window(self.window.mtm(), frame, NSWindowStyleMask::Titled);
        sheet.setTitle(&NSString::from_str(title));
        sheet.setAutorecalculatesKeyViewLoop(true);
        sheet.setContentView(Some(&body));
        if on_screen {
            self.window.beginSheet_completionHandler(&sheet, None);
        }
        *self.sheet.borrow_mut() = Some(sheet);
    }

    pub fn close_sheet(&self) {
        let sheet = self.sheet.take();
        if let Some(sheet) = sheet {
            if sheet.isVisible() {
                self.window.endSheet(&sheet);
            }
            sheet.orderOut(None);
            // Its own button may be what closes it, so it outlives the click.
            let _ = Retained::autorelease_ptr(sheet);
        }
    }

    /// Ask before something that cannot be undone.
    pub fn confirm(
        &self,
        on_screen: bool,
        title: &str,
        detail: &str,
        yes: &str,
        work: impl Fn(&Interface) + 'static,
    ) {
        let buttons = dialog_buttons(yes, Kind::Danger, move |ui| {
            ui.window().close_sheet();
            work(ui);
        });
        let detail = kit::label(detail, Text::Muted);
        self.open_sheet(on_screen, title, 420.0, vec![fit(&detail), fit(&buttons)]);
    }
}

/// Cancel and the action, on the right. Esc cancels.
pub fn dialog_buttons(
    yes: &str,
    kind: Kind,
    work: impl Fn(&Interface) + 'static,
) -> Retained<kit::Stack> {
    let cancel = kit::button("Cancel", Kind::Normal, act(|ui| ui.window().close_sheet()));
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let yes = kit::button(yes, kind, act(work));
    if kind == Kind::Primary {
        yes.setKeyEquivalent(&NSString::from_str("\r"));
    }
    let space = kit::column(0.0, Vec::new());
    kit::row(8.0, vec![fill(&space), fit(&cancel), fit(&yes)])
}

/// The title, action and key of one line in the menu bar.
type Line = (&'static str, Sel, &'static str);

/// The menu bar while the window is in front. The Edit menu is what makes
/// Cmd+V and the other editing keys work in Herro's own fields.
pub fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let bar = NSMenu::new(mtm);
    let menus: [(&str, &[Line]); 3] = [
        (
            "Herro",
            &[
                ("Hide Herro", sel!(hide:), "h"),
                ("Quit Herro", sel!(terminate:), "q"),
            ],
        ),
        (
            "Edit",
            &[
                ("Undo", sel!(undo:), "z"),
                ("Redo", sel!(redo:), "Z"),
                ("Cut", sel!(cut:), "x"),
                ("Copy", sel!(copy:), "c"),
                ("Paste", sel!(paste:), "v"),
                ("Select All", sel!(selectAll:), "a"),
            ],
        ),
        (
            "Window",
            &[
                ("Close", sel!(performClose:), "w"),
                ("Minimize", sel!(performMiniaturize:), "m"),
            ],
        ),
    ];
    for (title, items) in menus {
        let title = NSString::from_str(title);
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);
        for (name, action, key) in items {
            // SAFETY: with no target these go to the focused field, the window
            // or the application, which all implement them.
            unsafe {
                menu.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(name),
                    Some(*action),
                    &NSString::from_str(key),
                );
            }
        }
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&menu));
        bar.addItem(&holder);
    }
    bar
}
