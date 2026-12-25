//! Small building blocks for Herro's window: colours, text, controls and one
//! simple layout.
//!
//! This is the only file that knows how AppKit reports a click or an edit.
//! Pages pass closures. Layout is done here instead of with constraints,
//! because a long history has to be measured quickly and only once.
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

const FIELD_HEIGHT: f64 = 36.0;

// ---------------------------------------------------------------- colours

/// The colours of `herro/theme.py`, light and then dark.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Bg,
    Side,
    Surface,
    Ink,
    Muted,
    Line,
    Accent,
    AccentInk,
    Hover,
    Danger,
    Secondary,
    Tertiary,
    Lavender,
    /// Text on lavender, which is the same in both themes.
    OnLavender,
    Added,
    Removed,
    /// The countdown card is black in both themes.
    Night,
    NightLine,
    NightInk,
    NightMuted,
}

const PALETTE: [(u32, u32); 20] = [
    (0xFCFCFB, 0x1A1A1A),
    (0xF5F4F0, 0x202020),
    (0xFFFFFF, 0x000000),
    (0x1A1A1A, 0xE9E8E1),
    (0x71716E, 0x9D9C98),
    (0xEEEBE3, 0x30302F),
    (0x1A1A1A, 0xFCFCFB),
    (0xFCFCFB, 0x1A1A1A),
    (0xEEEBE3, 0x30302F),
    (0xEE6A6A, 0xFF5757),
    (0xEEEBE3, 0x30302F),
    (0xF5F4F0, 0x202020),
    (0xF0D7FF, 0xF0D7FF),
    (0x1A1A1A, 0x1A1A1A),
    (0xE4F3EA, 0x173E35),
    (0xFBE5EE, 0x4A233A),
    (0x000000, 0x000000),
    (0x30302F, 0x30302F),
    (0xFCFCFB, 0xFCFCFB),
    (0xB3B2AD, 0xB3B2AD),
];

fn rgb(hex: u32) -> Retained<NSColor> {
    let part = |shift: u32| f64::from(hex >> shift & 0xFF) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(part(16), part(8), part(0), 1.0)
}

pub fn is_dark(appearance: &NSAppearance) -> bool {
    appearance.name().to_string().contains("Dark")
}

/// A colour that follows the theme by itself.
pub fn color(tint: Tint) -> Retained<NSColor> {
    thread_local! {
        static COLORS: RefCell<HashMap<usize, Retained<NSColor>>> = RefCell::default();
    }
    COLORS.with_borrow_mut(|colors| {
        colors
            .entry(tint as usize)
            .or_insert_with(|| {
                let (light, dark) = PALETTE[tint as usize];
                let pick = block2::RcBlock::new(move |appearance: NonNull<NSAppearance>| {
                    // SAFETY: AppKit lends a valid appearance for this call.
                    let dark_now = is_dark(unsafe { appearance.as_ref() });
                    let color = rgb(if dark_now { dark } else { light });
                    NonNull::new(Retained::autorelease_ptr(color)).expect("a colour")
                });
                // SAFETY: the block always returns a valid, autoreleased colour.
                unsafe { NSColor::colorWithName_dynamicProvider(None, &pick) }
            })
            .clone()
    })
}

// ------------------------------------------------------------------- text

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Text {
    Wordmark,
    Title,
    Heading,
    Body,
    Strong,
    Muted,
    Meta,
    Day,
    Number,
    Caption,
    Key,
    Chip,
}

impl Text {
    fn look(self) -> (&'static str, f64, Tint) {
        match self {
            Text::Wordmark | Text::Title => ("Figtree-SemiBold", 24.0, Tint::Ink),
            Text::Heading => ("Figtree-Medium", 18.0, Tint::Ink),
            Text::Body => ("Figtree-Regular", 15.0, Tint::Ink),
            Text::Strong => ("Figtree-SemiBold", 15.0, Tint::Ink),
            Text::Muted => ("Figtree-Regular", 15.0, Tint::Muted),
            Text::Meta => ("Figtree-Regular", 12.0, Tint::Muted),
            Text::Day => ("Figtree-Medium", 12.0, Tint::Muted),
            Text::Number => ("EBGaramond-Regular", 28.0, Tint::Ink),
            Text::Caption => ("Figtree-Regular", 16.0, Tint::Muted),
            Text::Key => ("Figtree-Medium", 12.0, Tint::Ink),
            Text::Chip => ("Figtree-Medium", 12.0, Tint::OnLavender),
        }
    }

    pub fn font(self) -> Retained<NSFont> {
        let (name, size, _) = self.look();
        font(name, size)
    }
}

/// The bundled font, or the system font when it is not there.
pub fn font(name: &str, size: f64) -> Retained<NSFont> {
    NSFont::fontWithName_size(&NSString::from_str(name), size).unwrap_or_else(|| {
        // SAFETY: constants that AppKit exports.
        let weight = unsafe {
            if name.ends_with("SemiBold") {
                NSFontWeightSemibold
            } else if name.ends_with("Medium") {
                NSFontWeightMedium
            } else {
                NSFontWeightRegular
            }
        };
        NSFont::systemFontOfSize_weight(size, weight)
    })
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("interface code runs on the main thread")
}

/// A label that wraps when its place is narrow.
pub fn label(text: &str, style: Text) -> Retained<NSTextField> {
    let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm());
    let (_, _, tint) = style.look();
    label.setFont(Some(&style.font()));
    label.setTextColor(Some(&color(tint)));
    label.setSelectable(false);
    label
}

/// Change a label only when its text is new, so a refresh costs nothing.
pub fn set_text(label: &NSTextField, text: &str) {
    if label.stringValue().to_string() != text {
        label.setStringValue(&NSString::from_str(text));
        changed(label);
    }
}

/// One line of text with some parts in bold.
pub fn set_parts(label: &NSTextField, parts: &[(&str, bool)]) {
    let whole: String = parts.iter().map(|(text, _)| *text).collect();
    if label.stringValue().to_string() == whole {
        return;
    }
    let result = NSMutableAttributedString::new();
    for (text, strong) in parts {
        let style = if *strong { Text::Strong } else { Text::Body };
        result.appendAttributedString(&attributed(text, style, None));
    }
    label.setAttributedStringValue(&result);
    changed(label);
}

pub fn attributed(text: &str, style: Text, tint: Option<Tint>) -> Retained<NSAttributedString> {
    let color = color(tint.unwrap_or(style.look().2));
    // SAFETY: both constants are exported by AppKit, and each value has the
    // type its key expects.
    unsafe {
        let keys = [NSFontAttributeName, NSForegroundColorAttributeName];
        let values: [&AnyObject; 2] = [&style.font(), &color];
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&NSDictionary::from_slices(&keys, &values)),
        )
    }
}

// ---------------------------------------------------------------- actions

thread_local! {
    static ACTIONS: Cell<usize> = const { Cell::new(0) };
}

/// How many closures are attached to controls. The checks use it to prove
/// that a list does not leak when it is rebuilt.
pub fn live_actions() -> usize {
    ACTIONS.get()
}

struct Work(Box<dyn Fn()>);

impl Drop for Work {
    fn drop(&mut self) {
        // The thread's storage may already be gone while the app exits.
        let _ = ACTIONS.try_with(|count| count.set(count.get() - 1));
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing rules.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Work]
    struct Action;

    impl Action {
        #[unsafe(method(run:))]
        fn run(&self, sender: Option<&AnyObject>) {
            // The work may remove the clicked control. AppKit still uses it
            // until this event ends, and so does the autorelease pool.
            if let Some(sender) = sender {
                let _ = Retained::autorelease_ptr(sender.retain());
            }
            self.work();
        }
    }

    unsafe impl NSObjectProtocol for Action {}

    unsafe impl NSControlTextEditingDelegate for Action {
        #[unsafe(method(controlTextDidChange:))]
        fn control_text_changed(&self, _note: &NSNotification) {
            self.work();
        }
    }

    unsafe impl NSTextFieldDelegate for Action {}

    unsafe impl NSTextDelegate for Action {
        #[unsafe(method(textDidChange:))]
        fn text_changed(&self, _note: &NSNotification) {
            self.work();
        }
    }

    unsafe impl NSTextViewDelegate for Action {}
);

impl Action {
    fn new(work: impl Fn() + 'static) -> Retained<Self> {
        ACTIONS.set(ACTIONS.get() + 1);
        let this = Self::alloc(mtm()).set_ivars(Work(Box::new(work)));
        // SAFETY: NSObject's init takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }

    fn work(&self) {
        // The closure may remove the control that owns this object.
        let _alive = self.retain();
        (self.ivars().0)();
    }
}

/// Tie an action to the life of its control. AppKit itself keeps only a weak
/// reference to targets and delegates.
fn keep(owner: &AnyObject, action: &Action, key: Sel) {
    // SAFETY: a selector is a unique, permanent address, so it works as a key.
    // The runtime retains the action and releases it with its owner.
    unsafe {
        objc2::ffi::objc_setAssociatedObject(
            std::ptr::from_ref(owner).cast_mut(),
            key.name().as_ptr().cast(),
            std::ptr::from_ref(action).cast_mut().cast(),
            objc2::ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
}

/// Run `work` when the control is clicked, chosen or submitted.
pub fn on_action(control: &NSControl, work: impl Fn() + 'static) {
    let action = Action::new(work);
    // SAFETY: `run:` takes the sender, and `keep` makes the action live as
    // long as the control.
    unsafe {
        control.setTarget(Some(&action));
        control.setAction(Some(sel!(run:)));
    }
    keep(control, &action, sel!(run:));
}

/// Run `work` each time the user edits the field.
pub fn on_edit(field: &NSTextField, work: impl Fn() + 'static) {
    let action = Action::new(work);
    // SAFETY: `keep` makes the delegate live as long as the field.
    unsafe { field.setDelegate(Some(ProtocolObject::from_ref(&*action))) };
    keep(field, &action, sel!(controlTextDidChange:));
}

pub fn on_area_edit(area: &Area, work: impl Fn() + 'static) {
    let action = Action::new(work);
    area.setDelegate(Some(ProtocolObject::from_ref(&*action)));
    keep(area, &action, sel!(textDidChange:));
}

// ----------------------------------------------------------------- layout

/// How a stack places its children.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Column,
    /// One line, centred vertically.
    Row,
    /// One line, aligned at the top.
    RowTop,
    /// Lines that wrap, like words.
    Wrap,
    /// One column, or two when there is room.
    Grid,
    /// The second child sits beside the first, or above it when narrow.
    Sides,
    /// Columns that are as tall as the stack.
    Panes,
    /// One child that takes everything.
    Fill,
}

/// What a stack looks like. Layers draw it, so a tall list needs no bitmap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    Window,
    Content,
    Sheet,
    Card,
    Quiet,
    List,
    Rule,
    Key,
    Chip,
    Field,
    Toast,
    Track,
    Progress,
}

impl Look {
    /// Fill, border and corner radius.
    fn parts(self) -> (Option<Tint>, Option<Tint>, f64) {
        match self {
            Look::Plain => (None, None, 0.0),
            Look::Window => (Some(Tint::Side), None, 0.0),
            Look::Content => (Some(Tint::Bg), Some(Tint::Line), 20.0),
            Look::Sheet => (Some(Tint::Bg), None, 0.0),
            Look::Card => (Some(Tint::Surface), Some(Tint::Line), 12.0),
            Look::Quiet => (Some(Tint::Tertiary), Some(Tint::Line), 12.0),
            Look::List => (Some(Tint::Bg), Some(Tint::Line), 16.0),
            Look::Rule => (Some(Tint::Line), None, 0.0),
            Look::Key => (Some(Tint::Surface), Some(Tint::Line), 4.0),
            Look::Chip => (Some(Tint::Lavender), None, 8.0),
            Look::Field => (Some(Tint::Surface), Some(Tint::Line), 8.0),
            Look::Toast => (Some(Tint::Night), Some(Tint::NightLine), 24.0),
            Look::Track => (Some(Tint::NightLine), None, 1.5),
            Look::Progress => (Some(Tint::NightInk), None, 1.5),
        }
    }
}

pub struct Item {
    view: Retained<NSView>,
    /// Zero means the natural size.
    width: f64,
    height: f64,
    grow: bool,
}

/// A child at its natural size.
pub fn fit(view: &NSView) -> Item {
    Item {
        view: view.retain(),
        width: 0.0,
        height: 0.0,
        grow: false,
    }
}

/// A child that takes the room that is left.
pub fn fill(view: &NSView) -> Item {
    Item {
        grow: true,
        ..fit(view)
    }
}

pub fn wide(view: &NSView, width: f64) -> Item {
    Item { width, ..fit(view) }
}

pub fn tall(view: &NSView, height: f64) -> Item {
    Item {
        height,
        ..fit(view)
    }
}

pub fn sized(view: &NSView, width: f64, height: f64) -> Item {
    Item {
        width,
        height,
        ..fit(view)
    }
}

impl Item {
    pub fn growing(self) -> Item {
        Item { grow: true, ..self }
    }

    pub fn with_width(self, width: f64) -> Item {
        Item { width, ..self }
    }

    fn natural_width(&self) -> f64 {
        if self.width > 0.0 {
            self.width
        } else {
            width_of(&self.view)
        }
    }

    fn height_at(&self, width: f64) -> f64 {
        if self.height > 0.0 {
            self.height
        } else {
            height_of(&self.view, width)
        }
    }
}

pub struct Shape {
    flow: Flow,
    look: Look,
    gap: f64,
    /// Space above, beside and below the children.
    pad: (f64, f64, f64),
    /// Children are never laid out wider than this.
    limit: f64,
    items: RefCell<Vec<Item>>,
    /// The last measured width and height.
    measured: Cell<Option<(f64, f64)>>,
}

define_class!(
    // SAFETY: NSView has no subclassing rules that this type breaks.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Shape]
    pub struct Stack;

    impl Stack {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let (fill, border, radius) = self.ivars().look.parts();
            let border = if self.ivars().look == Look::Field && has_focus(self) {
                Some(Tint::Ink)
            } else {
                border
            };
            let fill = fill.map(|tint| color(tint).CGColor());
            let width = if border.is_some() { 1.0_f64 } else { 0.0 };
            let border = border.map(|tint| color(tint).CGColor());
            // SAFETY: these are properties of every CALayer. It retains the
            // colours, and the numbers are CGFloats.
            unsafe {
                let _: () = msg_send![&layer, setBackgroundColor: fill.as_deref()];
                let _: () = msg_send![&layer, setBorderColor: border.as_deref()];
                let _: () = msg_send![&layer, setBorderWidth: width];
                let _: () = msg_send![&layer, setCornerRadius: radius];
            }
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: NSView's own method, with the size AppKit passed.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            // SAFETY: a plain read of the superview, on the main thread.
            if self.ivars().look == Look::Window || unsafe { self.superview() }.is_none() {
                self.setNeedsLayout(true);
            }
        }

        /// Only the root lays things out. It places the whole tree.
        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: NSView's own method, which takes nothing.
            let _: () = unsafe { msg_send![super(self), layout] };
            if is_root(self) {
                self.arrange();
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            // The space around a field's text belongs to the field.
            if self.ivars().look == Look::Field
                && let Some(item) = self.ivars().items.borrow().first()
                && let Some(window) = self.window()
            {
                let inner = item.view.downcast_ref::<NSScrollView>();
                let target = inner.and_then(|scroll| scroll.documentView());
                window.makeFirstResponder(Some(target.as_deref().unwrap_or(&item.view)));
                return;
            }
            // SAFETY: NSView's own method, with the event AppKit passed.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
        }
    }
);

/// Compare two subviews by their places in the map behind `order`.
unsafe extern "C-unwind" fn by_order(
    a: NonNull<NSView>,
    b: NonNull<NSView>,
    order: *mut c_void,
) -> NSComparisonResult {
    // SAFETY: `set_items` passes a map that outlives the sort.
    let order = unsafe { &*order.cast::<HashMap<*const NSView, usize>>() };
    let place = |view: NonNull<NSView>| order.get(&view.as_ptr().cast_const());
    place(a).cmp(&place(b)).into()
}

fn is_root(view: &NSView) -> bool {
    view.window()
        .and_then(|window| window.contentView())
        .is_some_and(|root| *root == *view)
}

/// Whether the keyboard is in this view, or in the editor of its text field.
pub fn has_focus(view: &NSView) -> bool {
    view.window()
        .and_then(|window| window.firstResponder())
        .is_some_and(|responder| {
            responder
                .downcast_ref::<NSView>()
                .is_some_and(|focused| focused.isDescendantOf(view))
        })
}

pub fn stack(
    flow: Flow,
    look: Look,
    gap: f64,
    pad: (f64, f64, f64),
    items: Vec<Item>,
) -> Retained<Stack> {
    limited(flow, look, gap, pad, f64::INFINITY, items)
}

fn limited(
    flow: Flow,
    look: Look,
    gap: f64,
    pad: (f64, f64, f64),
    limit: f64,
    items: Vec<Item>,
) -> Retained<Stack> {
    let this = Stack::alloc(mtm()).set_ivars(Shape {
        flow,
        look,
        gap,
        pad,
        limit,
        items: RefCell::default(),
        measured: Cell::new(None),
    });
    // SAFETY: NSView's designated initializer.
    let this: Retained<Stack> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
    this.setWantsLayer(true);
    this.set_items(items);
    this
}

pub fn column(gap: f64, items: Vec<Item>) -> Retained<Stack> {
    stack(Flow::Column, Look::Plain, gap, (0.0, 0.0, 0.0), items)
}

pub fn row(gap: f64, items: Vec<Item>) -> Retained<Stack> {
    stack(Flow::Row, Look::Plain, gap, (0.0, 0.0, 0.0), items)
}

pub fn wrap(gap: f64, items: Vec<Item>) -> Retained<Stack> {
    stack(Flow::Wrap, Look::Plain, gap, (0.0, 0.0, 0.0), items)
}

pub fn card(gap: f64, items: Vec<Item>) -> Retained<Stack> {
    stack(Flow::Column, Look::Card, gap, (16.0, 18.0, 16.0), items)
}

impl Stack {
    /// Replace the children. A view that stays is not taken out of the window,
    /// so it keeps the keyboard focus and any text typed into it.
    pub fn set_items(&self, items: Vec<Item>) {
        let old = self.ivars().items.replace(items);
        let items = self.ivars().items.borrow();
        for gone in &old {
            if !items.iter().any(|item| item.view == gone.view) {
                gone.view.removeFromSuperview();
            }
        }
        for item in items.iter() {
            // SAFETY: a plain read of the superview, on the main thread.
            let there = unsafe { item.view.superview() };
            if !there.is_some_and(|view| *view == **self) {
                self.addSubview(&item.view);
            }
        }
        // A screen reader follows the order of the subviews. Sorting, unlike
        // adding again, leaves the keyboard focus alone.
        let order: HashMap<*const NSView, usize> = items
            .iter()
            .enumerate()
            .map(|(place, item)| (&raw const *item.view, place))
            .collect();
        if !self
            .subviews()
            .iter()
            .map(|view| order.get(&(&raw const *view)))
            .is_sorted()
        {
            // SAFETY: `by_order` reads the map only during this call, and gets
            // the live subviews of this view.
            unsafe {
                self.sortSubviewsUsingFunction_context(by_order, (&raw const order) as *mut c_void);
            }
        }
        drop(items);
        changed(self);
    }

    pub fn height_for(&self, width: f64) -> f64 {
        if let Some((known, height)) = self.ivars().measured.get()
            && known == width
        {
            return height;
        }
        let (_, height) = self.frames(width, None);
        self.ivars().measured.set(Some((width, height)));
        height
    }

    fn natural_width(&self) -> f64 {
        let shape = self.ivars();
        let items = shape.items.borrow();
        let widths = items
            .iter()
            .filter(|item| !item.view.isHidden())
            .map(Item::natural_width);
        let inner = if shape.flow == Flow::Column {
            widths.fold(0.0, f64::max)
        } else {
            widths.map(|width| width + shape.gap).sum::<f64>() - shape.gap
        };
        inner.max(0.0) + shape.pad.1 * 2.0
    }

    /// Where every visible child goes, and the height they need together.
    fn frames(&self, width: f64, height: Option<f64>) -> (Vec<(usize, NSRect)>, f64) {
        let shape = self.ivars();
        let (top, side, bottom) = shape.pad;
        let gap = shape.gap;
        let items = shape.items.borrow();
        let shown: Vec<(usize, &Item)> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| !item.view.isHidden())
            .collect();
        let inner = (width - side * 2.0).min(shape.limit).max(1.0);
        let left = ((width - inner) / 2.0).max(side);
        let rect = |x: f64, y: f64, w: f64, h: f64| {
            NSRect::new(NSPoint::new(x, y), NSSize::new(w.max(0.0), h))
        };
        let mut frames = Vec::with_capacity(shown.len());
        let mut y = top;
        let column = |frames: &mut Vec<(usize, NSRect)>, y: &mut f64, spare: f64| {
            let growers = shown.iter().filter(|(_, item)| item.grow).count().max(1) as f64;
            for (place, (index, item)) in shown.iter().enumerate() {
                if place > 0 {
                    *y += gap;
                }
                let wide = if item.width > 0.0 {
                    item.width.min(inner)
                } else {
                    inner
                };
                let extra = if item.grow { spare / growers } else { 0.0 };
                let tall = item.height_at(wide) + extra;
                frames.push((*index, rect(left, *y, wide, tall)));
                *y += tall;
            }
        };
        match shape.flow {
            Flow::Column => {
                column(&mut frames, &mut y, 0.0);
                let spare = height.map_or(0.0, |height| height - y - bottom);
                if spare > 0.5 && shown.iter().any(|(_, item)| item.grow) {
                    frames.clear();
                    y = top;
                    column(&mut frames, &mut y, spare);
                }
            }
            Flow::Row | Flow::RowTop | Flow::Panes | Flow::Fill => {
                let gaps = gap * shown.len().saturating_sub(1) as f64;
                let fixed: f64 = shown
                    .iter()
                    .filter(|(_, item)| !item.grow)
                    .map(|(_, item)| item.natural_width())
                    .sum();
                let growers = shown.iter().filter(|(_, item)| item.grow).count().max(1) as f64;
                let share = ((inner - gaps - fixed) / growers).max(0.0);
                let mut x = left;
                let mut tallest = 0.0_f64;
                for (index, item) in &shown {
                    let wide = if item.grow {
                        share
                    } else {
                        item.natural_width().min((left + inner - x).max(0.0))
                    };
                    let tall = item.height_at(wide);
                    tallest = tallest.max(tall);
                    frames.push((*index, rect(x, y, wide, tall)));
                    x += wide + gap;
                }
                if shape.flow == Flow::Row {
                    tallest = tallest.max(height.map_or(0.0, |height| height - top - bottom));
                    for (_, frame) in &mut frames {
                        frame.origin.y += ((tallest - frame.size.height) / 2.0).floor();
                    }
                }
                if let (Flow::Panes | Flow::Fill, Some(height)) = (shape.flow, height) {
                    tallest = (height - top - bottom).max(0.0);
                    for (_, frame) in &mut frames {
                        frame.size.height = tallest;
                    }
                }
                y += tallest;
            }
            Flow::Wrap => {
                let (mut x, mut tallest, mut line) = (left, 0.0_f64, 0);
                let center = |line: &mut [(usize, NSRect)], tallest: f64| {
                    for (_, frame) in line {
                        frame.origin.y += ((tallest - frame.size.height) / 2.0).floor();
                    }
                };
                for (index, item) in &shown {
                    let wide = item.natural_width().min(inner);
                    if x > left && x + wide > left + inner + 0.5 {
                        center(&mut frames[line..], tallest);
                        y += tallest + gap;
                        (x, tallest, line) = (left, 0.0, frames.len());
                    }
                    let tall = item.height_at(wide);
                    frames.push((*index, rect(x, y, wide, tall)));
                    tallest = tallest.max(tall);
                    x += wide + gap;
                }
                center(&mut frames[line..], tallest);
                y += tallest;
            }
            Flow::Grid => {
                let columns = if inner < 400.0 { 1 } else { 2 };
                let wide = (inner - gap * (columns as f64 - 1.0)) / columns as f64;
                for (line, cells) in shown.chunks(columns).enumerate() {
                    if line > 0 {
                        y += gap;
                    }
                    let mut tallest = 0.0_f64;
                    for (cell, (index, item)) in cells.iter().enumerate() {
                        let tall = item.height_at(wide);
                        let x = left + cell as f64 * (wide + gap);
                        frames.push((*index, rect(x, y, wide, tall)));
                        tallest = tallest.max(tall);
                    }
                    y += tallest;
                }
            }
            Flow::Sides => {
                if let [(first, main), (second, beside)] = shown[..] {
                    if inner >= 680.0 {
                        let wide = inner - beside.width - gap;
                        let (a, b) = (main.height_at(wide), beside.height_at(beside.width));
                        frames.push((first, rect(left, y, wide, a)));
                        frames.push((second, rect(left + wide + gap, y, beside.width, b)));
                        y += a.max(b);
                    } else {
                        let b = height_of(&beside.view, inner);
                        frames.push((second, rect(left, y, inner, b)));
                        y += b + gap;
                        let a = main.height_at(inner);
                        frames.push((first, rect(left, y, inner, a)));
                        y += a;
                    }
                }
            }
        }
        (frames, y + bottom)
    }

    fn arrange(&self) {
        let size = self.bounds().size;
        let (frames, _) = self.frames(size.width, Some(size.height));
        let items = self.ivars().items.borrow();
        for (index, frame) in frames {
            place(&items[index].view, frame);
        }
    }
}

fn place(view: &NSView, frame: NSRect) {
    let old = view.frame();
    if old != frame {
        view.setFrame(frame);
    }
    if let Some(stack) = view.downcast_ref::<Stack>() {
        stack.arrange();
    } else if let Some(scroll) = view.downcast_ref::<NSScrollView>()
        && let Some(document) = scroll.documentView()
        && let Some(page) = document.downcast_ref::<Stack>()
    {
        let room = scroll.contentSize();
        let height = page.height_for(room.width).max(room.height);
        place(
            &document,
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(room.width, height)),
        );
    }
}

fn height_of(view: &NSView, width: f64) -> f64 {
    if let Some(stack) = view.downcast_ref::<Stack>() {
        stack.height_for(width)
    } else if let Some(button) = view.downcast_ref::<Button>() {
        button.height_for(width)
    } else if view.downcast_ref::<Popup>().is_some() {
        FIELD_HEIGHT
    } else if let Some(field) = view.downcast_ref::<NSTextField>() {
        let room = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, 1.0e6));
        field
            .cell()
            .map_or(0.0, |cell| cell.cellSizeForBounds(room).height.ceil())
    } else {
        view.intrinsicContentSize().height.max(0.0)
    }
}

fn width_of(view: &NSView) -> f64 {
    if let Some(stack) = view.downcast_ref::<Stack>() {
        stack.natural_width()
    } else if let Some(button) = view.downcast_ref::<Button>() {
        button.natural_width()
    } else if let Some(field) = view.downcast_ref::<NSTextField>() {
        field
            .cell()
            .map_or(0.0, |cell| cell.cellSize().width.ceil() + 1.0)
    } else {
        view.intrinsicContentSize().width.max(0.0)
    }
}

/// Something inside changed size, so measure its parents again.
pub fn changed(view: &NSView) {
    let mut next = Some(view.retain());
    while let Some(view) = next {
        if let Some(stack) = view.downcast_ref::<Stack>() {
            stack.ivars().measured.set(None);
        }
        if is_root(&view) {
            view.setNeedsLayout(true);
        }
        // SAFETY: a plain read of the superview, on the main thread.
        next = unsafe { view.superview() };
    }
}

pub fn set_hidden(view: &NSView, hidden: bool) {
    if view.isHidden() != hidden {
        view.setHidden(hidden);
        changed(view);
    }
}

/// A page that scrolls when it is taller than the window.
pub fn page(gap: f64, items: Vec<Item>) -> Retained<NSScrollView> {
    let body = limited(
        Flow::Column,
        Look::Plain,
        gap,
        (32.0, 40.0, 24.0),
        1046.0,
        items,
    );
    let scroll = NSScrollView::new(mtm());
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(&body));
    scroll
}

// ------------------------------------------------------------------ lists

/// Rows built from JSON values. A refresh reuses the row of every value that
/// did not change, so it is quick and never disturbs a row in use.
pub struct List {
    pub stack: Retained<Stack>,
    rows: RefCell<HashMap<String, Retained<Stack>>>,
}

impl List {
    pub fn new(look: Look, gap: f64) -> Self {
        Self::shaped(Flow::Column, look, gap)
    }

    /// Items side by side, such as the keys of a shortcut.
    pub fn flowing(gap: f64) -> Self {
        Self::shaped(Flow::Wrap, Look::Plain, gap)
    }

    fn shaped(flow: Flow, look: Look, gap: f64) -> Self {
        Self {
            stack: stack(flow, look, gap, (0.0, 0.0, 0.0), Vec::new()),
            rows: RefCell::default(),
        }
    }

    pub fn update(&self, values: &[Value], build: impl Fn(&Value) -> Retained<Stack>) {
        let mut old = self.rows.take();
        let mut rows = HashMap::with_capacity(values.len());
        let mut items = Vec::with_capacity(values.len());
        let mut same = old.len() == values.len();
        for (place, value) in values.iter().enumerate() {
            let key = value.to_string();
            let row = old.remove(&key).unwrap_or_else(|| {
                same = false;
                build(value)
            });
            same &= self
                .stack
                .ivars()
                .items
                .borrow()
                .get(place)
                .is_some_and(|item| *item.view == **row);
            items.push(fit(&row));
            rows.insert(key, row);
        }
        *self.rows.borrow_mut() = rows;
        if !same {
            let anchor = self.anchor();
            self.stack.set_items(items);
            if let Some((scroll, row, before)) = anchor {
                hold(&scroll, &row, before);
            }
        }
    }

    /// The first row the reader sees after scrolling, and where it is.
    fn anchor(&self) -> Option<(Retained<NSScrollView>, Retained<NSView>, f64)> {
        let scroll = self.stack.enclosingScrollView()?;
        let top = scroll.documentVisibleRect().origin.y;
        if top <= 0.0 {
            return None;
        }
        let page = scroll.documentView()?;
        let items = self.stack.ivars().items.borrow();
        items.iter().find_map(|item| {
            let frame = item
                .view
                .convertRect_toView(item.view.bounds(), Some(&page));
            (frame.origin.y + frame.size.height > top)
                .then(|| (scroll.clone(), item.view.clone(), frame.origin.y))
        })
    }
}

/// Keep `row` where the reader saw it, although rows came or went above it.
fn hold(scroll: &NSScrollView, row: &NSView, before: f64) {
    let Some(root) = scroll.window().and_then(|window| window.contentView()) else {
        return;
    };
    root.layoutSubtreeIfNeeded();
    let Some(page) = scroll.documentView() else {
        return;
    };
    if !row.isDescendantOf(&page) {
        return;
    }
    let after = row.convertRect_toView(row.bounds(), Some(&page)).origin.y;
    let clip = scroll.contentView();
    let y = clip.bounds().origin.y + after - before;
    clip.scrollToPoint(NSPoint::new(0.0, y.max(0.0)));
    scroll.reflectScrolledClipView(&clip);
}

// ---------------------------------------------------------------- buttons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Primary,
    Ghost,
    Danger,
    /// A sidebar entry or a list row that can be selected.
    Nav,
    /// Only an icon.
    Icon,
    Check,
    /// The two buttons of the correction countdown, on black in both themes.
    ToastYes,
    ToastNo,
}

pub struct Face {
    kind: Cell<Kind>,
    /// SVG path data on a 20 by 20 grid.
    icon: Cell<Option<&'static str>>,
    hover: Cell<bool>,
}

define_class!(
    // SAFETY: NSButton allows subclasses that draw themselves.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Face]
    pub struct Button;

    impl Button {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            self.paint();
        }

        #[unsafe(method(canBecomeKeyView))]
        fn can_become_key_view(&self) -> bool {
            self.isEnabled() && !self.isHiddenOrHasHiddenAncestor()
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.isEnabled() && !clicking(self.mtm())
        }

        /// The countdown must work on the first click, while the user stays
        /// in another app.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            matches!(self.ivars().kind.get(), Kind::ToastYes | Kind::ToastNo)
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: NSView's own method, which takes nothing.
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if self.trackingAreas().is_empty() {
                // SAFETY: the owner is this view, which outlives its own area.
                let area = unsafe {
                    NSTrackingArea::initWithRect_options_owner_userInfo(
                        NSTrackingArea::alloc(),
                        NSRect::ZERO,
                        NSTrackingAreaOptions::MouseEnteredAndExited
                            | NSTrackingAreaOptions::ActiveAlways
                            | NSTrackingAreaOptions::InVisibleRect,
                        Some(self),
                        None,
                    )
                };
                self.addTrackingArea(&area);
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hover.set(true);
            redraw(self);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(false);
            redraw(self);
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_bounds(&self) -> NSRect {
            self.bounds()
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring(&self) {
            rounded(self.bounds(), 8.0).fill();
        }

        #[unsafe(method(restoreTitle:))]
        fn restore_title(&self, title: &NSString) {
            self.setTitle(title);
        }
    }
);

/// A click must not take the keyboard away from a text field.
fn clicking(mtm: MainThreadMarker) -> bool {
    NSApplication::sharedApplication(mtm)
        .currentEvent()
        .is_some_and(|event| event.r#type() == NSEventType::LeftMouseDown)
}

fn rounded(rect: NSRect, radius: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, radius, radius)
}

fn inset(rect: NSRect, by: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.origin.x + by, rect.origin.y + by),
        NSSize::new(rect.size.width - by * 2.0, rect.size.height - by * 2.0),
    )
}

/// Draw one of the outline icons in the present ink colour.
fn draw_icon(path: &str, place: NSRect, dark: bool) {
    let (light_ink, dark_ink) = PALETTE[Tint::Ink as usize];
    let ink = if dark { dark_ink } else { light_ink };
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\" viewBox=\"0 0 20 20\" \
         fill=\"none\" stroke=\"#{ink:06X}\" stroke-width=\"1.5\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\">{path}</svg>"
    );
    let data = NSData::with_bytes(svg.as_bytes());
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        // SAFETY: no hints are passed, so nothing can have a wrong type.
        unsafe {
            image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                place,
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                1.0,
                true,
                None,
            );
        }
    }
}

pub fn button(title: &str, kind: Kind, work: impl Fn() + 'static) -> Retained<Button> {
    let this = Button::alloc(mtm()).set_ivars(Face {
        kind: Cell::new(kind),
        icon: Cell::new(None),
        hover: Cell::new(false),
    });
    // SAFETY: NSView's designated initializer, which NSButton shares.
    let this: Retained<Button> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
    this.setBordered(false);
    this.setButtonType(match kind {
        Kind::Check => NSButtonType::Switch,
        Kind::Nav => NSButtonType::PushOnPushOff,
        _ => NSButtonType::MomentaryPushIn,
    });
    this.setTitle(&NSString::from_str(title));
    on_action(&this, work);
    this
}

/// A button with an icon. `kind` is `Nav` or `Icon`.
pub fn icon_button(
    title: &str,
    kind: Kind,
    icon: &'static str,
    work: impl Fn() + 'static,
) -> Retained<Button> {
    let this = button(title, kind, work);
    this.ivars().icon.set(Some(icon));
    this
}

impl Button {
    fn style(&self) -> Text {
        match self.ivars().kind.get() {
            Kind::Ghost => Text::Key,
            Kind::Check => Text::Body,
            Kind::ToastYes | Kind::ToastNo => Text::Strong,
            _ => Text::Body,
        }
    }

    fn weighted_font(&self) -> Retained<NSFont> {
        match self.ivars().kind.get() {
            Kind::Check | Kind::Ghost | Kind::ToastYes | Kind::ToastNo => self.style().font(),
            _ => font("Figtree-Medium", 15.0),
        }
    }

    /// Space beside the title, and the room an icon or a box takes.
    fn sides(&self) -> (f64, f64) {
        match self.ivars().kind.get() {
            Kind::Ghost => (12.0, 0.0),
            Kind::Check => (0.0, 24.0),
            Kind::Nav if self.ivars().icon.get().is_some() => (8.0, 28.0),
            Kind::Nav => (12.0, 0.0),
            _ => (16.0, 0.0),
        }
    }

    fn text(&self, tint: Tint) -> Retained<NSMutableAttributedString> {
        let title = self.title();
        let text =
            NSMutableAttributedString::from_attributed_nsstring(&attributed("", Text::Body, None));
        text.appendAttributedString(&attributed(&title.to_string(), self.style(), Some(tint)));
        let all = NSRange::new(0, text.length());
        // SAFETY: the value is a font, the range is the whole text, and the
        // key is a constant that AppKit exports.
        unsafe { text.addAttribute_value_range(NSFontAttributeName, &self.weighted_font(), all) };
        text
    }

    fn natural_width(&self) -> f64 {
        if self.ivars().kind.get() == Kind::Icon {
            return 36.0;
        }
        let (side, lead) = self.sides();
        self.text(Tint::Ink).size().width.ceil() + side * 2.0 + lead + 1.0
    }

    fn title_size(&self, width: f64) -> NSSize {
        let room = NSSize::new(width, 1.0e6);
        let options = NSStringDrawingOptions::UsesLineFragmentOrigin;
        self.text(Tint::Ink)
            .boundingRectWithSize_options_context(room, options, None)
            .size
    }

    fn height_for(&self, width: f64) -> f64 {
        match self.ivars().kind.get() {
            Kind::Ghost => 32.0,
            Kind::Check => self.title_size(width - 24.0).height.ceil().max(20.0),
            _ => 36.0,
        }
    }

    pub fn set_kind(&self, kind: Kind) {
        self.ivars().kind.set(kind);
        redraw(self);
    }

    pub fn set_icon(&self, icon: &'static str, name: &str) {
        self.ivars().icon.set(Some(icon));
        self.set_spoken(name);
        self.setToolTip(Some(&NSString::from_str(name)));
        redraw(self);
    }

    /// The name a screen reader says, when the title alone is not enough.
    pub fn set_spoken(&self, name: &str) {
        self.setAccessibilityLabel(Some(&NSString::from_str(name)));
    }

    pub fn rename(&self, title: &str) {
        if self.title().to_string() != title {
            self.setTitle(&NSString::from_str(title));
            changed(self);
        }
    }

    pub fn is_on(&self) -> bool {
        self.state() == NSControlStateValueOn
    }

    pub fn set_on(&self, on: bool) {
        self.setState(if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }

    /// Say something for a moment, then show the old title again.
    pub fn flash(&self, title: &str) {
        let old = self.title();
        if old.to_string() == title {
            return;
        }
        self.setTitle(&NSString::from_str(title));
        // SAFETY: `restoreTitle:` takes a string, and AppKit retains both the
        // button and the string until it has run.
        unsafe {
            let _: () = msg_send![
                self,
                performSelector: sel!(restoreTitle:),
                withObject: &*old,
                afterDelay: 1.2f64
            ];
        }
    }

    fn paint(&self) {
        let bounds = self.bounds();
        let face = self.ivars();
        let kind = face.kind.get();
        let dark = is_dark(&self.effectiveAppearance());
        let (enabled, down) = (self.isEnabled(), self.isHighlighted());
        let hover = face.hover.get() && enabled;
        let (fill, border, ink) = match kind {
            Kind::Primary if enabled => (Some(Tint::Accent), None, Tint::AccentInk),
            Kind::Normal | Kind::Primary | Kind::Danger => {
                let fill = match (enabled, hover || down) {
                    (false, _) => Tint::Tertiary,
                    (true, true) => Tint::Hover,
                    (true, false) => Tint::Surface,
                };
                let ink = match (enabled, kind) {
                    (false, _) => Tint::Muted,
                    (true, Kind::Danger) => Tint::Danger,
                    _ => Tint::Ink,
                };
                (Some(fill), Some(Tint::Line), ink)
            }
            Kind::Ghost => (
                hover.then_some(Tint::Hover),
                None,
                match (enabled, hover) {
                    (false, _) => Tint::Line,
                    (true, true) => Tint::Ink,
                    (true, false) => Tint::Muted,
                },
            ),
            Kind::Nav => {
                let fill = if self.is_on() {
                    Some(Tint::Secondary)
                } else {
                    hover.then_some(Tint::Hover)
                };
                (fill, None, Tint::Ink)
            }
            Kind::Icon => (hover.then_some(Tint::Hover), None, Tint::Ink),
            Kind::Check => (None, None, if enabled { Tint::Ink } else { Tint::Muted }),
            Kind::ToastYes => (Some(Tint::NightInk), None, Tint::OnLavender),
            Kind::ToastNo => {
                let fill = if hover || down {
                    Tint::NightLine
                } else {
                    Tint::Night
                };
                (Some(fill), Some(Tint::NightLine), Tint::NightInk)
            }
        };
        if let Some(fill) = fill {
            color(fill).setFill();
            rounded(bounds, 8.0).fill();
        }
        if let Some(border) = border {
            color(border).setStroke();
            rounded(inset(bounds, 0.5), 7.5).stroke();
        }
        if kind == Kind::Check {
            self.paint_check(bounds);
        }
        let (side, lead) = self.sides();
        if let Some(icon) = face.icon.get() {
            let x = if kind == Kind::Icon {
                (bounds.size.width - 20.0) / 2.0
            } else {
                side
            };
            let y = (bounds.size.height - 20.0) / 2.0;
            draw_icon(
                icon,
                NSRect::new(NSPoint::new(x, y), NSSize::new(20.0, 20.0)),
                dark,
            );
        }
        if kind == Kind::Icon {
            return;
        }
        self.paint_title(ink, side, lead, !matches!(kind, Kind::Nav | Kind::Check));
    }

    fn paint_title(&self, ink: Tint, side: f64, lead: f64, centered: bool) {
        let bounds = self.bounds();
        let text = self.text(ink);
        let room = bounds.size.width - side * 2.0 - lead;
        let size = self.title_size(room);
        let x = if centered {
            (bounds.size.width - size.width) / 2.0
        } else {
            side + lead
        };
        let options = NSStringDrawingOptions::UsesLineFragmentOrigin
            | NSStringDrawingOptions::TruncatesLastVisibleLine;
        let y = ((bounds.size.height - size.height) / 2.0).max(0.0);
        text.drawWithRect_options_context(
            NSRect::new(
                NSPoint::new(x, y),
                NSSize::new(room, size.height.min(bounds.size.height)),
            ),
            options,
            None,
        );
    }

    fn paint_check(&self, bounds: NSRect) {
        // Beside the first line, also when the title wraps.
        let square = NSRect::new(
            NSPoint::new(0.0, ((bounds.size.height.min(22.0) - 16.0) / 2.0).max(0.0)),
            NSSize::new(16.0, 16.0),
        );
        if self.is_on() {
            color(Tint::Accent).setFill();
            rounded(square, 4.0).fill();
            let point = |x: f64, y: f64| NSPoint::new(x, square.origin.y + y);
            let tick = NSBezierPath::new();
            tick.moveToPoint(point(4.0, 8.2));
            tick.lineToPoint(point(6.8, 11.0));
            tick.lineToPoint(point(12.0, 5.4));
            tick.setLineWidth(2.0);
            tick.setLineCapStyle(NSLineCapStyle::Round);
            tick.setLineJoinStyle(NSLineJoinStyle::Round);
            color(Tint::AccentInk).setStroke();
            tick.stroke();
        } else {
            color(Tint::Surface).setFill();
            rounded(square, 4.0).fill();
            color(Tint::Muted).setStroke();
            rounded(inset(square, 0.5), 3.5).stroke();
        }
    }
}

// ----------------------------------------------------------------- fields

define_class!(
    // SAFETY: NSTextField has no subclassing rules that this type breaks.
    #[unsafe(super(NSTextField))]
    #[thread_kind = MainThreadOnly]
    pub struct Input;

    impl Input {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // SAFETY: the text field's own method, which returns a BOOL.
            let taken: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            redraw_box(self);
            taken
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_ended(&self, note: &NSNotification) {
            // SAFETY: the text field's own method, with AppKit's notification.
            let _: () = unsafe { msg_send![super(self), textDidEndEditing: note] };
            redraw_box(self);
        }
    }
);

fn redraw(view: &NSView) {
    view.setNeedsDisplay(true);
}

/// The box around a field shows where the keyboard is.
fn redraw_box(view: &NSView) {
    let mut next = Some(view.retain());
    while let Some(view) = next {
        if view
            .downcast_ref::<Stack>()
            .is_some_and(|stack| stack.ivars().look == Look::Field)
        {
            redraw(&view);
            return;
        }
        // SAFETY: a plain read of the superview, on the main thread.
        next = unsafe { view.superview() };
    }
}

/// A one-line text field. `hint` is its placeholder and its spoken name.
pub fn input(hint: &str) -> (Retained<Input>, Item) {
    let this = Input::alloc(mtm()).set_ivars(());
    // SAFETY: NSTextField's designated initializer.
    let this: Retained<Input> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
    this.setBezeled(false);
    this.setBordered(false);
    this.setDrawsBackground(false);
    this.setFocusRingType(NSFocusRingType::None);
    this.setFont(Some(&Text::Body.font()));
    this.setTextColor(Some(&color(Tint::Ink)));
    let shown = attributed(hint, Text::Muted, None);
    this.setPlaceholderAttributedString(Some(&shown));
    this.setAccessibilityLabel(Some(&NSString::from_str(hint)));
    if let Some(cell) = this.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
        // Only Return submits. Leaving the field does not.
        cell.setSendsActionOnEndEditing(false);
    }
    let frame = stack(
        Flow::Row,
        Look::Field,
        0.0,
        (0.0, 12.0, 0.0),
        vec![tall(&this, 18.0).growing()],
    );
    let item = tall(&frame, FIELD_HEIGHT);
    (this, item)
}

pub fn value(field: &NSTextField) -> String {
    field.stringValue().to_string()
}

pub fn set_value(field: &NSTextField, text: &str) {
    if value(field) != text {
        field.setStringValue(&NSString::from_str(text));
    }
}

pub fn focus(view: &NSView) {
    if let Some(window) = view.window() {
        window.makeFirstResponder(Some(view));
    }
}

define_class!(
    // SAFETY: NSTextView has no subclassing rules that this type breaks.
    #[unsafe(super(NSTextView))]
    #[thread_kind = MainThreadOnly]
    pub struct Area;

    impl Area {
        #[unsafe(method(insertTab:))]
        fn insert_tab(&self, _sender: Option<&AnyObject>) {
            // Tab moves on, so the keyboard can leave the text.
            if let Some(window) = self.window() {
                window.selectKeyViewFollowingView(self);
            }
        }

        #[unsafe(method(insertBacktab:))]
        fn insert_backtab(&self, _sender: Option<&AnyObject>) {
            if let Some(window) = self.window() {
                window.selectKeyViewPrecedingView(self);
            }
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // SAFETY: the text view's own method, which returns a BOOL.
            let taken: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            redraw_box(self);
            taken
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            // SAFETY: the text view's own method, which returns a BOOL.
            let left: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            redraw_box(self);
            left
        }
    }
);

/// A box for longer text, with its name above it.
pub fn area(name: &str, height: f64, editable: bool) -> (Retained<Area>, Retained<Stack>) {
    let this = Area::alloc(mtm()).set_ivars(());
    let start = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, height));
    // SAFETY: NSTextView's convenience initializer for a frame.
    let this: Retained<Area> = unsafe { msg_send![super(this), initWithFrame: start] };
    this.setRichText(false);
    this.setEditable(editable);
    this.setAllowsUndo(true);
    this.setDrawsBackground(false);
    this.setFont(Some(&Text::Body.font()));
    this.setTextColor(Some(&color(Tint::Ink)));
    this.setInsertionPointColor(Some(&color(Tint::Ink)));
    // Saved text must stay exactly as typed.
    this.setAutomaticQuoteSubstitutionEnabled(false);
    this.setAutomaticDashSubstitutionEnabled(false);
    this.setAutomaticTextReplacementEnabled(false);
    this.setAutomaticSpellingCorrectionEnabled(false);
    this.setVerticallyResizable(true);
    this.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    this.setTextContainerInset(NSSize::new(7.0, 8.0));
    this.setAccessibilityLabel(Some(&NSString::from_str(name)));
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), start);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(&this));
    let frame = stack(
        Flow::Column,
        Look::Field,
        0.0,
        (1.0, 1.0, 1.0),
        vec![tall(&scroll, height).growing()],
    );
    let whole = column(6.0, vec![fit(&label(name, Text::Meta)), fill(&frame)]);
    (this, whole)
}

pub fn area_text(area: &Area) -> String {
    area.string().to_string()
}

/// Replace the text the way typing does, so Undo in the Edit menu still works.
pub fn set_area_text(area: &Area, text: &str) {
    if area_text(area) == text {
        return;
    }
    let all = NSRange::new(0, area.string().length());
    let text = NSString::from_str(text);
    if area.shouldChangeTextInRange_replacementString(all, Some(&text)) {
        area.replaceCharactersInRange_withString(all, &text);
        area.didChangeText();
    }
}

// ----------------------------------------------------------------- popups

define_class!(
    // SAFETY: NSPopUpButton allows subclasses that draw themselves.
    #[unsafe(super(NSPopUpButton))]
    #[thread_kind = MainThreadOnly]
    pub struct Popup;

    impl Popup {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            color(Tint::Surface).setFill();
            rounded(bounds, 8.0).fill();
            color(Tint::Line).setStroke();
            rounded(inset(bounds, 0.5), 7.5).stroke();
            let title = self.titleOfSelectedItem().unwrap_or_default().to_string();
            let text = attributed(&title, Text::Body, None);
            let height = text.size().height;
            text.drawWithRect_options_context(
                NSRect::new(
                    NSPoint::new(12.0, (bounds.size.height - height) / 2.0),
                    NSSize::new(bounds.size.width - 40.0, height),
                ),
                NSStringDrawingOptions::UsesLineFragmentOrigin
                    | NSStringDrawingOptions::TruncatesLastVisibleLine,
                None,
            );
            let (x, y) = (bounds.size.width - 22.0, bounds.size.height / 2.0);
            let arrow = NSBezierPath::new();
            arrow.moveToPoint(NSPoint::new(x, y - 1.5));
            arrow.lineToPoint(NSPoint::new(x + 3.0, y + 1.5));
            arrow.lineToPoint(NSPoint::new(x + 6.0, y - 1.5));
            arrow.setLineWidth(1.6);
            arrow.setLineCapStyle(NSLineCapStyle::Round);
            color(Tint::Muted).setStroke();
            arrow.stroke();
        }

        #[unsafe(method(canBecomeKeyView))]
        fn can_become_key_view(&self) -> bool {
            self.isEnabled() && !self.isHiddenOrHasHiddenAncestor()
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.isEnabled() && !clicking(self.mtm())
        }

        #[unsafe(method(focusRingMaskBounds))]
        fn focus_ring_bounds(&self) -> NSRect {
            self.bounds()
        }

        #[unsafe(method(drawFocusRingMask))]
        fn draw_focus_ring(&self) {
            rounded(self.bounds(), 8.0).fill();
        }
    }
);

/// A menu of titles, each with the value it stands for.
pub fn popup(name: &str, choices: &[(&str, &str)], work: impl Fn() + 'static) -> Retained<Popup> {
    let this = Popup::alloc(mtm()).set_ivars(());
    // SAFETY: NSPopUpButton's designated initializer.
    let this: Retained<Popup> =
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO, pullsDown: false] };
    this.setBordered(false);
    this.setAccessibilityLabel(Some(&NSString::from_str(name)));
    this.set_choices(choices);
    on_action(&this, work);
    this
}

impl Popup {
    pub fn set_choices(&self, choices: &[(&str, &str)]) {
        let Some(menu) = self.menu() else { return };
        let same = menu.numberOfItems() as usize == choices.len()
            && choices.iter().enumerate().all(|(index, (title, value))| {
                self.itemAtIndex(index as isize).is_some_and(|item| {
                    item.title().to_string() == *title && item_value(&item) == *value
                })
            });
        if same {
            return;
        }
        let chosen = self.chosen();
        menu.removeAllItems();
        for (title, value) in choices {
            // Items go in one by one, because AppKit drops repeated titles.
            // SAFETY: the item has no action, so no target can be missing.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(self.mtm()),
                    &NSString::from_str(title),
                    None,
                    &NSString::new(),
                )
            };
            // SAFETY: the value is a string, and `item_value` reads a string.
            unsafe { item.setRepresentedObject(Some(&NSString::from_str(value))) };
            menu.addItem(&item);
        }
        self.choose(&chosen);
    }

    pub fn chosen(&self) -> String {
        self.selectedItem()
            .map(|item| item_value(&item))
            .unwrap_or_default()
    }

    pub fn choose(&self, value: &str) {
        for index in 0..self.numberOfItems() {
            if self
                .itemAtIndex(index)
                .is_some_and(|item| item_value(&item) == value)
            {
                self.selectItemAtIndex(index);
                redraw(self);
                return;
            }
        }
    }
}

fn item_value(item: &NSMenuItem) -> String {
    item.representedObject()
        .and_then(|value| {
            value
                .downcast_ref::<NSString>()
                .map(|text| text.to_string())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stands_out_from_what_is_behind_it() {
        let light = |rgb: u32| {
            let part = |shift: u32| {
                let part = f64::from(rgb >> shift & 0xFF) / 255.0;
                if part <= 0.04045 {
                    part / 12.92
                } else {
                    ((part + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let ratio = |a: u32, b: u32| {
            let (a, b) = (light(a), light(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (text, behind) in [
            (Tint::Ink, Tint::Bg),
            (Tint::Ink, Tint::Secondary),
            (Tint::Muted, Tint::Bg),
            (Tint::Muted, Tint::Side),
            (Tint::Muted, Tint::Surface),
            (Tint::Muted, Tint::Tertiary),
            (Tint::AccentInk, Tint::Accent),
            (Tint::OnLavender, Tint::Lavender),
            (Tint::NightInk, Tint::Night),
            (Tint::NightMuted, Tint::Night),
        ] {
            let (a, b) = (PALETTE[text as usize], PALETTE[behind as usize]);
            assert!(ratio(a.0, b.0) > 4.4, "light {:X} on {:X}", a.0, b.0);
            assert!(ratio(a.1, b.1) > 4.4, "dark {:X} on {:X}", a.1, b.1);
        }
    }
}
