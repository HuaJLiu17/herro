//! The correction countdown: a small card that never takes the focus.
//!
//! The core owns the countdown and decides. This card only tells it, ten
//! times a second, that the user can see the offer.
use super::kit::{self, Flow, Kind, Look, Text, Tint, fill, fit, tall};
use super::ui::{Interface, act, with_interface};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{Value, json};
use std::cell::Cell;

const WIDTH: f64 = 400.0;
const INSIDE: f64 = WIDTH - 40.0;

pub struct Toast {
    pub id: Value,
    pub panel: Retained<NSPanel>,
    left: Retained<NSTextField>,
    bar: Retained<kit::Stack>,
    chunk: Retained<kit::Stack>,
    pub yes: Retained<kit::Button>,
    pub no: Retained<kit::Button>,
    timer: Retained<NSTimer>,
    /// The user has seen the card, so its heartbeat runs.
    seen: Cell<bool>,
}

/// "Remember this?" in plain words, and where it will apply.
fn wording(data: &Value) -> (String, String) {
    let word = |key: &str| data[key].as_str().unwrap_or("").to_owned();
    let scope = match word("scope").as_str() {
        "" | "global" => "All apps.".to_owned(),
        scope => format!("Only in {scope}."),
    };
    (
        format!("Remember “{}” → “{}”?", word("old"), word("new")),
        format!("{scope} Stored on this Mac."),
    )
}

fn seconds_left(remaining: f64) -> String {
    let seconds = remaining.max(0.0).ceil() as u64;
    let unit = if seconds == 1 { "second" } else { "seconds" };
    format!("Auto-accept in {seconds} {unit}")
}

impl Toast {
    pub fn new(ui: &Interface, data: &Value) -> Self {
        let mtm = MainThreadMarker::new().expect("interface code runs on the main thread");
        let (title, detail) = wording(data);
        let title = kit::label(&title, Text::Strong);
        title.setTextColor(Some(&kit::color(Tint::NightInk)));
        let detail = kit::label(&detail, Text::Body);
        let left = kit::label("", Text::Body);
        for quiet in [&detail, &left] {
            quiet.setTextColor(Some(&kit::color(Tint::NightMuted)));
        }
        let chunk = kit::stack(Flow::Row, Look::Progress, 0.0, (0.0, 0.0, 0.0), Vec::new());
        let bar = kit::stack(Flow::Row, Look::Track, 0.0, (0.0, 0.0, 0.0), Vec::new());
        let yes = kit::button("Remember now", Kind::ToastYes, act(|ui| ui.answer(true)));
        let no = kit::button("Deny", Kind::ToastNo, act(|ui| ui.answer(false)));
        let buttons = kit::stack(
            Flow::Row,
            Look::Plain,
            8.0,
            (6.0, 0.0, 0.0),
            vec![fill(&yes), fill(&no)],
        );
        let body = kit::stack(
            Flow::Column,
            Look::Toast,
            12.0,
            (20.0, 20.0, 20.0),
            vec![
                fit(&title),
                fit(&detail),
                fit(&left),
                tall(&bar, 3.0),
                fit(&buttons),
            ],
        );
        let size = NSSize::new(WIDTH, body.height_for(WIDTH));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(corner(ui, size), size),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: this type keeps the panel, so closing must not free it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSStatusWindowLevel);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setHidesOnDeactivate(false);
        panel.setCanHide(false);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setTitle(&NSString::from_str("Herro correction learning"));
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setContentView(Some(&body));
        let beat = block2::RcBlock::new(|_: std::ptr::NonNull<NSTimer>| {
            with_interface(|ui| {
                if let Some(toast) = &*ui.toast().borrow() {
                    toast.beat(ui, toast.on_screen());
                }
            });
        });
        // SAFETY: the block only touches the interface, on this same thread.
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(0.1, true, &beat) };
        let this = Self {
            id: data["id"].clone(),
            panel,
            left,
            bar,
            chunk,
            yes,
            no,
            timer,
            seen: Cell::new(false),
        };
        this.count(data);
        if ui.on_screen() {
            // SAFETY: a constant that Foundation exports.
            unsafe {
                NSRunLoop::currentRunLoop().addTimer_forMode(&this.timer, NSRunLoopCommonModes);
            }
            ui.show_panel(&this.panel);
        }
        this
    }

    /// Show the time that the core says is left.
    pub fn count(&self, data: &Value) {
        let remaining = data["remaining"].as_f64().unwrap_or(0.0);
        let total = data["total"].as_f64().unwrap_or(10.0).max(1.0);
        kit::set_text(&self.left, &seconds_left(remaining));
        let width = (INSIDE * remaining / total).clamp(0.01, INSIDE);
        self.bar
            .set_items(vec![kit::sized(&self.chunk, width, 3.0)]);
    }

    fn on_screen(&self) -> bool {
        self.panel.isVisible()
            && self
                .panel
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
    }

    /// Nothing is sent before the card is really visible. After that a hidden
    /// card says so, and the core stops the countdown.
    pub fn beat(&self, ui: &Interface, visible: bool) {
        if visible {
            self.seen.set(true);
        }
        if self.seen.get() {
            ui.send(
                "learning.heartbeat",
                json!({"id":self.id,"visible":visible}),
            );
        }
    }

    /// One answer is enough. The buttons come back if it did not arrive.
    pub fn answered(&self, answered: bool) {
        self.yes.setEnabled(!answered);
        self.no.setEnabled(!answered);
    }
}

impl Drop for Toast {
    fn drop(&mut self) {
        self.timer.invalidate();
        self.panel.orderOut(None);
    }
}

/// The bottom right corner of the screen with the pointer.
fn corner(ui: &Interface, size: NSSize) -> NSPoint {
    ui.pointer_screen()
        .map_or(NSPoint::new(0.0, 0.0), |screen| {
            let area = screen.visibleFrame();
            NSPoint::new(
                area.origin.x + area.size.width - size.width - 24.0,
                area.origin.y + 24.0,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_what_and_where() {
        let (title, detail) = wording(&json!({"old":"harrow","new":"Herro","scope":"global"}));
        assert_eq!(title, "Remember “harrow” → “Herro”?");
        assert_eq!(detail, "All apps. Stored on this Mac.");
        let (_, detail) = wording(&json!({"old":"a","new":"b","scope":"mail"}));
        assert_eq!(detail, "Only in mail. Stored on this Mac.");
        assert_eq!(seconds_left(9.2), "Auto-accept in 10 seconds");
        assert_eq!(seconds_left(0.4), "Auto-accept in 1 second");
    }
}
