//! The island: a click-through panel over the notch, drawn with a handful of
//! Core Animation layers.
//!
//! A black shape slides out from behind the left edge of the notch carrying
//! the agent's logo. Nothing moves while the agent works; when it finishes, a
//! green checkmark pops onto the logo's bottom-right corner.
//!
//! With several sessions going, a second shape slides out on the right with a
//! number for each. A number turns into a checkmark as its session finishes,
//! and when the last one has, the row folds away into the mark on the logo.

use crate::ffi::*;
use crate::geometry::Notch;
use crate::logos;
use notch_island::store::{IslandState, Kind, Status, MAX_NUMBERS};
use std::ffi::c_void;

// Sizes, in points.

/// Radius of the small outward curve where the island meets the screen edge.
const FLARE: f64 = 6.0;
const BOTTOM_RADIUS: f64 = 10.0;
/// Space between the island's outer edge and a logo.
const PADDING: f64 = 10.0;
/// Space between the logos and the notch. Just enough for the badge, which
/// overhangs the logo's corner, to clear the notch.
const NOTCH_GAP: f64 = 4.0;
const LOGO: f64 = 18.0;
const LOGO_GAP: f64 = 9.0;
/// Diameter of the status badge on a logo's corner.
const BADGE: f64 = 10.5;
/// Width of the black ring that separates the badge from the logo under it.
const BADGE_RING: f64 = 1.5;
/// How far inside the logo's bottom-right corner the badge's centre sits.
const BADGE_INSET: f64 = 2.5;
/// The square each session number sits in.
const NUMBER: f64 = 15.0;
const NUMBER_FONT_SIZE: f64 = 12.5;
/// Space before the first number (beside the notch) and after the last. The
/// digits are narrower than the squares they sit in, which adds to both.
const NUMBER_PADDING: (f64, f64) = (3.0, 9.0);
/// How far each shape continues underneath the notch.
const TUCK: f64 = 48.0;
/// Spare window beside the island, for its spring to overshoot into.
const MARGIN: f64 = 10.0;
/// Where a shape's edge rests when it is hidden: just under the notch.
const HIDDEN: f64 = -(FLARE + 2.0);
/// How long the last number shows as a checkmark before the row folds away.
const COLLAPSE_BEAT: f64 = 0.55;

const GREEN: (f64, f64, f64) = (0.19, 0.82, 0.35);
const AMBER: (f64, f64, f64) = (1.0, 0.62, 0.04);
const RED: (f64, f64, f64) = (1.0, 0.27, 0.23);
const WHITE: (f64, f64, f64) = (0.96, 0.96, 0.96);

/// How far the island reaches left of the notch to hold `logos` logos, with
/// `inner` points between the last of them and the notch.
fn logo_reach(logos: usize, inner: f64) -> f64 {
    let logos = logos.max(1) as f64;
    PADDING + logos * LOGO + (logos - 1.0) * LOGO_GAP + inner
}

/// How far it reaches right of the notch to hold `numbers` session numbers.
fn number_reach(numbers: usize) -> f64 {
    NUMBER_PADDING.0 + numbers as f64 * NUMBER + NUMBER_PADDING.1
}

const MAX_LOGO_REACH: f64 = 2.0 * PADDING + 2.0 * LOGO + LOGO_GAP;
const MAX_NUMBER_REACH: f64 = NUMBER_PADDING.0 + MAX_NUMBERS as f64 * NUMBER + NUMBER_PADDING.1;

struct Logo {
    layer: Id,
    /// The status mark on the logo's corner: a ring, a coloured disc and a glyph.
    badge: Id,
    disc: Id,
    glyph: Id,
}

/// One session's place beside the notch: its number, or the mark it turned into.
#[derive(Clone, Copy)]
struct Slot {
    layer: Id,
    digit: Id,
    mark: Id,
}

/// Extra layers the self-test draws so its captures are readable: a stand-in
/// menu bar behind the island and the hardware notch on top of it.
struct Stage {
    backdrop: Id,
    notch: Id,
}

/// Where everything goes for a given state.
struct Places {
    ear: CGPoint,
    numbers: CGPoint,
    numbers_clip: CGPoint,
    logos: [Option<CGPoint>; 2],
    slots: [Option<CGPoint>; MAX_NUMBERS],
}

pub struct Island {
    panel: Id,
    /// Left of the notch: the black shape and the logos on it. It slides as
    /// one piece, and its origin is the shape's outer edge.
    ear: Id,
    shape: Id,
    logos: [Logo; 2],
    /// Right of the notch: a black layer holding the session numbers. It and
    /// the numbers stay put, measured from the notch's edge (the black also
    /// runs back under the notch). What slides is the shape it is seen
    /// through, which uncovers them as it comes out.
    numbers: Id,
    numbers_clip: Id,
    /// Made the first time each number is needed.
    slots: Vec<Slot>,
    number_font: Id,
    stage: Option<Stage>,
    notch: Notch,
    /// The notch's left edge in window coordinates (or, without a notch, the
    /// centre of the screen).
    anchor: f64,
    /// Without a notch the island is one tab. This is how far it last reached
    /// either side of where the notch would be; it keeps that while it retracts.
    tab: (f64, f64),
    /// What is drawn now, and what was last asked for. They differ for a
    /// moment while a row of numbers folds away.
    state: IslandState,
    target: IslandState,
    /// Counts requests, so delayed work can tell whether it has been overtaken.
    generation: u64,
}

impl Island {
    pub unsafe fn new(staged: bool) -> Box<Island> {
        let panel = msg!(class!("NSPanel"), "alloc" => Id);
        let borderless_nonactivating: usize = 1 << 7;
        let buffered: usize = 2;
        let panel = msg!(panel, "initWithContentRect:styleMask:backing:defer:",
            CGRect = CGRect::default(), usize = borderless_nonactivating, usize = buffered, bool = false => Id);
        msg!(panel, "setOpaque:", bool = false);
        msg!(panel, "setBackgroundColor:", Id = msg!(class!("NSColor"), "clearColor" => Id));
        msg!(panel, "setHasShadow:", bool = false);
        // Above the menu bar, which is at level 24.
        msg!(panel, "setLevel:", isize = 24 + 3);
        // On every Space, unmoved by Mission Control, out of the window cycle,
        // and allowed over full-screen apps.
        msg!(panel, "setCollectionBehavior:", usize = 1 | 1 << 4 | 1 << 6 | 1 << 8);
        msg!(panel, "setIgnoresMouseEvents:", bool = true);
        msg!(panel, "setHidesOnDeactivate:", bool = false);
        msg!(panel, "setReleasedWhenClosed:", bool = false);
        msg!(panel, "setMovable:", bool = false);
        msg!(panel, "setAnimationBehavior:", isize = 2); // none

        let root = new(class!("CALayer"));
        let view = msg!(panel, "contentView" => Id);
        msg!(view, "setLayer:", Id = root);
        msg!(view, "setWantsLayer:", bool = true);

        let black = Color::rgb(0.0, 0.0, 0.0);
        let ear = new(class!("CALayer"));
        msg!(ear, "setAnchorPoint:", CGPoint = CGPoint::default());
        let shape = new(class!("CAShapeLayer"));
        msg!(shape, "setFillColor:", *const c_void = black.raw());
        msg!(ear, "addSublayer:", Id = shape);
        let logos = Kind::ALL.map(|kind| Logo::new(kind));
        for logo in &logos {
            msg!(ear, "addSublayer:", Id = logo.layer);
        }

        let numbers = new(class!("CALayer"));
        let numbers_clip = new(class!("CAShapeLayer"));
        msg!(numbers_clip, "setAnchorPoint:", CGPoint = CGPoint::default());
        msg!(numbers, "setMask:", Id = numbers_clip);

        let stage = staged.then(|| {
            let backdrop = new(class!("CALayer"));
            msg!(backdrop, "setBackgroundColor:", *const c_void = Color::rgb(0.62, 0.74, 0.93).raw());
            msg!(root, "addSublayer:", Id = backdrop);
            Stage { backdrop, notch: new(class!("CAShapeLayer")) }
        });
        msg!(root, "addSublayer:", Id = ear);
        msg!(root, "addSublayer:", Id = numbers);
        if let Some(stage) = &stage {
            msg!(stage.notch, "setFillColor:", *const c_void = Color::rgb(0.13, 0.13, 0.14).raw());
            msg!(root, "addSublayer:", Id = stage.notch);
        }

        let mut island = Box::new(Island {
            panel,
            ear,
            shape,
            logos,
            numbers,
            numbers_clip,
            slots: Vec::new(),
            number_font: std::ptr::null_mut(),
            stage,
            notch: Notch::find(),
            anchor: 0.0,
            tab: (0.0, 0.0),
            state: IslandState::default(),
            target: IslandState::default(),
            generation: 0,
        });
        island.tab = (island.logo_reach(1), 0.0);
        island.layout();
        island
    }

    /// How far the island reaches left of the notch for `logos` logos. As a
    /// tab, with no notch beside it, the logos are centred instead.
    fn logo_reach(&self, logos: usize) -> f64 {
        logo_reach(logos, if self.notch.exists { NOTCH_GAP } else { PADDING })
    }

    // Placement

    /// Moves the island if the notch has: a display was plugged in, the lid
    /// closed, the resolution changed.
    pub unsafe fn follow_notch(&mut self) {
        let notch = Notch::find();
        if notch != self.notch {
            self.notch = notch;
            self.layout();
        }
    }

    /// Sizes the window to the notch and puts every layer where the current
    /// state says it belongs.
    unsafe fn layout(&mut self) {
        let height = self.notch.height;
        let left = MAX_LOGO_REACH + FLARE + MARGIN;
        let width = left + self.notch.width + MAX_NUMBER_REACH + FLARE + MARGIN;
        self.anchor = left;
        let frame = CGRect::new((self.notch.left - left).round(), self.notch.top - height, width, height);
        msg!(self.panel, "setFrame:display:", CGRect = frame, bool = true);

        let _transaction = Transaction::begin();
        let bounds = CGRect::new(0.0, 0.0, MAX_LOGO_REACH + TUCK, height);
        msg!(self.ear, "setBounds:", CGRect = bounds);
        msg!(self.shape, "setFrame:", CGRect = bounds);
        // Wide enough for the flare and for the spring to overshoot.
        let reach = MAX_NUMBER_REACH + FLARE + MARGIN;
        // Like the left shape, the black carries on underneath the notch. The
        // notch's bottom corners are rounded, so black that stopped at its
        // edge would leave the screen showing through beside the corner. The
        // layer is still placed by the notch's edge, where its own x is 0.
        msg!(self.numbers, "setBounds:", CGRect = CGRect::new(-TUCK, 0.0, TUCK + reach, height));
        msg!(self.numbers, "setAnchorPoint:", CGPoint = CGPoint { x: TUCK / (TUCK + reach), y: 0.0 });
        msg!(self.numbers_clip, "setBounds:", CGRect = CGRect::new(0.0, 0.0, reach, height));
        self.reshape();

        let places = self.places(self.state);
        jump(self.ear, places.ear);
        jump(self.numbers, places.numbers);
        jump(self.numbers_clip, places.numbers_clip);
        for (logo, position) in self.logos.iter().zip(places.logos) {
            if let Some(position) = position {
                jump(logo.layer, position);
            }
        }
        for (slot, position) in self.slots.iter().zip(places.slots) {
            if let Some(position) = position {
                jump(slot.layer, position);
            }
        }

        if let Some(stage) = &self.stage {
            msg!(stage.backdrop, "setFrame:", CGRect = CGRect::new(0.0, 0.0, width, height));
            msg!(stage.notch, "setFrame:", CGRect = CGRect::new(0.0, 0.0, width, height));
            let mut outline = Path::top_down(height);
            if self.notch.exists {
                let (left, right, radius) = (self.anchor, self.anchor + self.notch.width, 9.0);
                outline.move_to(left, 0.0);
                outline.line_to(left, height - radius);
                outline.round_corner((left, height), (left + radius, height), radius);
                outline.line_to(right - radius, height);
                outline.round_corner((right, height), (right, height - radius), radius);
                outline.line_to(right, 0.0);
                outline.close();
            }
            msg!(stage.notch, "setPath:", *const c_void = outline.raw());
        }
    }

    /// Where every layer sits for `state`.
    fn places(&self, state: IslandState) -> Places {
        let height = self.notch.height;
        let visible = state.visible();
        let (logo_count, number_count) = (state.logo_count(), state.number_count());

        let (ear, numbers, numbers_clip) = if self.notch.exists {
            // Each shape hides by sliding behind the notch.
            let left = if visible { self.logo_reach(logo_count) } else { HIDDEN };
            let right = if visible && number_count > 0 { number_reach(number_count) } else { HIDDEN };
            (
                CGPoint { x: self.anchor - left, y: 0.0 },
                CGPoint { x: self.anchor + self.notch.width, y: 0.0 },
                CGPoint { x: right, y: 0.0 },
            )
        } else {
            // Without a notch to hide behind, the whole tab slides up off the screen.
            let (left, right) = self.tab;
            let x = self.anchor - (left + right) / 2.0;
            let y = if visible { 0.0 } else { height + 2.0 };
            (CGPoint { x, y }, CGPoint { x: x + left, y }, CGPoint::default())
        };

        let mut logo = 0.0;
        let logos = state.agents.map(|status| {
            status.map(|_| {
                let x = PADDING + LOGO / 2.0 + logo * (LOGO + LOGO_GAP);
                logo += 1.0;
                CGPoint { x, y: height / 2.0 }
            })
        });
        // Numbers close ranks: "1 3" sits as tightly as "1 2".
        let mut rank = 0.0;
        let slots = state.numbers.map(|status| {
            status.map(|_| {
                let x = NUMBER_PADDING.0 + NUMBER / 2.0 + rank * NUMBER;
                rank += 1.0;
                CGPoint { x, y: height / 2.0 }
            })
        });

        Places { ear, numbers, numbers_clip, logos, slots }
    }

    /// Draws the black shapes: flush with the top of the screen, flaring
    /// outward at the top and rounded at the bottom.
    unsafe fn reshape(&mut self) {
        let height = self.notch.height;
        let radius = BOTTOM_RADIUS.min(height / 2.0);
        if self.state.visible() {
            let numbers = self.state.number_count();
            self.tab = (self.logo_reach(self.state.logo_count()), if numbers > 0 { number_reach(numbers) } else { 0.0 });
        }

        // The left shape, drawn from its outer edge.
        let mut left = Path::top_down(height);
        left.move_to(-FLARE, 0.0);
        left.round_corner((0.0, 0.0), (0.0, FLARE), FLARE);
        left.line_to(0.0, height - radius);
        left.round_corner((0.0, height), (radius, height), radius);
        if self.notch.exists {
            // Its other end stays out of sight under the notch.
            left.line_to(MAX_LOGO_REACH + TUCK, height);
            left.line_to(MAX_LOGO_REACH + TUCK, 0.0);
        } else {
            // One tab, holding the logos and any numbers.
            let right = self.tab.0 + self.tab.1;
            left.line_to(right - radius, height);
            left.round_corner((right, height), (right, height - radius), radius);
            left.line_to(right, FLARE);
            left.round_corner((right, 0.0), (right + FLARE, 0.0), FLARE);
        }
        left.close();
        msg!(self.shape, "setPath:", *const c_void = left.raw());

        // The right shape mirrors it, again drawn from its outer edge. The
        // numbers' black layer shows through it.
        let mut right = Path::top_down(height);
        let black = Color::rgb(0.0, 0.0, 0.0);
        if self.notch.exists {
            right.move_to(FLARE, 0.0);
            right.round_corner((0.0, 0.0), (0.0, FLARE), FLARE);
            right.line_to(0.0, height - radius);
            right.round_corner((0.0, height), (-radius, height), radius);
            right.line_to(-(MAX_NUMBER_REACH + TUCK), height);
            right.line_to(-(MAX_NUMBER_REACH + TUCK), 0.0);
            right.close();
            msg!(self.numbers, "setBackgroundColor:", *const c_void = black.raw());
        } else {
            // The tab is already black; the numbers just sit on it.
            let width = MAX_NUMBER_REACH + FLARE + MARGIN;
            right.move_to(0.0, 0.0);
            right.line_to(width, 0.0);
            right.line_to(width, height);
            right.line_to(0.0, height);
            right.close();
            msg!(self.numbers, "setBackgroundColor:", *const c_void = std::ptr::null());
        }
        msg!(self.numbers_clip, "setPath:", *const c_void = right.raw());
    }

    /// The layers for session `index + 1`, made on first use.
    unsafe fn slot(&mut self, index: usize) -> Slot {
        if self.number_font.is_null() {
            self.number_font = number_font();
        }
        while self.slots.len() <= index {
            let slot = Slot::new(self.slots.len() + 1, self.number_font);
            msg!(self.numbers, "addSublayer:", Id = slot.layer);
            self.slots.push(slot);
        }
        self.slots[index]
    }

    // State changes

    /// Shows `state`, animating from whatever is on screen now.
    pub unsafe fn apply(&mut self, state: IslandState) {
        if state == self.target {
            return;
        }
        self.target = state;
        self.generation += 1;

        // When the last session finishes, its number gets to turn into a
        // checkmark like the others before the row folds into the logo's mark.
        let shown = self.state;
        let all_finished = state.visible() && state.agents.iter().flatten().all(|status| status.finished());
        if shown.number_count() > 0 && state.number_count() == 0 && all_finished {
            // It failed if there is a failure now that no number accounted for.
            let failed = state.agents.contains(&Some(Status::Failed)) && !shown.numbers.contains(&Some(Status::Failed));
            let mut interim = shown;
            for status in interim.numbers.iter_mut().flatten().filter(|status| !status.finished()) {
                *status = if failed { Status::Failed } else { Status::Done };
            }
            self.transition(interim);

            let (island, generation) = (self as *mut Island, self.generation);
            after(COLLAPSE_BEAT, move || {
                if (*island).generation == generation {
                    (*island).transition(state);
                }
            });
        } else {
            self.transition(state);
        }
    }

    unsafe fn transition(&mut self, state: IslandState) {
        let old = self.state;
        if state == old {
            return;
        }
        self.state = state;
        let was_open = old.visible();

        if !state.visible() {
            // The logos stay as they are and ride back in with the shape; the
            // numbers are covered over as theirs withdraws.
            let _transaction = Transaction::begin();
            let places = self.places(state);
            slide(self.ear, places.ear);
            slide(self.numbers, places.numbers);
            slide(self.numbers_clip, places.numbers_clip);

            // Take the window off screen once the island is back in the notch.
            let (island, generation) = (self as *mut Island, self.generation);
            after(0.9, move || {
                if (*island).generation == generation {
                    msg!((*island).panel, "orderOut:", Id = std::ptr::null_mut());
                }
            });
            return;
        }

        if !was_open {
            self.follow_notch();
        }
        let _transaction = Transaction::begin();
        if !self.notch.exists {
            self.reshape();
        }
        let places = self.places(state);

        for kind in Kind::ALL {
            let logo = &self.logos[kind as usize];
            let was_showing = if was_open { old.of(kind) } else { None };
            match (state.of(kind), places.logos[kind as usize]) {
                (Some(status), Some(position)) => {
                    if was_showing.is_some() {
                        slide(logo.layer, position);
                    } else {
                        jump(logo.layer, position);
                        if was_open {
                            // Joining an island that is already out.
                            fade(logo.layer, 1.0, 0.2);
                            pop(logo.layer, 0.5);
                        } else {
                            set_opacity(logo.layer, 1.0);
                        }
                    }
                    logo.show(was_showing, status);
                }
                _ if was_showing.is_some() => fade(logo.layer, 0.0, 0.18),
                _ => set_opacity(logo.layer, 0.0),
            }
        }

        for index in 0..MAX_NUMBERS {
            let was_showing = if was_open { old.numbers[index] } else { None };
            match (state.numbers[index], places.slots[index]) {
                (Some(status), Some(position)) => {
                    let slot = self.slot(index);
                    if was_showing.is_some() {
                        slide(slot.layer, position);
                    } else {
                        jump(slot.layer, position);
                        appear(slot.layer);
                    }
                    slot.show(was_showing, status);
                }
                _ => {
                    if let Some(slot) = self.slots.get(index) {
                        if was_showing.is_some() {
                            fade(slot.layer, 0.0, 0.12);
                        } else {
                            set_opacity(slot.layer, 0.0);
                        }
                    }
                }
            }
        }

        slide(self.ear, places.ear);
        slide(self.numbers, places.numbers);
        slide(self.numbers_clip, places.numbers_clip);

        if !was_open {
            msg!(self.panel, "orderFrontRegardless");
        }
    }

    // Self-test

    /// Saves what the window is drawing to a PNG.
    pub unsafe fn capture(&self, path: &str) -> bool {
        let view = msg!(self.panel, "contentView" => Id);
        let bounds = msg!(view, "bounds" => CGRect);
        let bitmap = msg!(view, "bitmapImageRepForCachingDisplayInRect:", CGRect = bounds => Id);
        if bitmap.is_null() {
            return false;
        }
        msg!(view, "cacheDisplayInRect:toBitmapImageRep:", CGRect = bounds, Id = bitmap);
        let png: usize = 4;
        let no_properties = msg!(class!("NSDictionary"), "dictionary" => Id);
        let data = msg!(bitmap, "representationUsingType:properties:", usize = png, Id = no_properties => Id);
        !data.is_null() && msg!(data, "writeToFile:atomically:", Id = nsstring(path), bool = true => bool)
    }

    /// What is on screen at this instant, mid-animation included: how far the
    /// island reaches left and right of the notch, and the scale and opacity
    /// of the first logo's badge.
    pub unsafe fn probe(&self) -> Probe {
        let on_screen = |layer: Id| {
            let presentation = msg!(layer, "presentationLayer" => Id);
            if presentation.is_null() { layer } else { presentation }
        };
        let badge = on_screen(self.logos[0].badge);
        let scale = msg!(badge, "valueForKeyPath:", Id = ns!("transform.scale") => Id);
        Probe {
            left_reach: self.anchor - msg!(on_screen(self.ear), "position" => CGPoint).x,
            right_reach: msg!(on_screen(self.numbers_clip), "position" => CGPoint).x,
            badge_scale: msg!(scale, "doubleValue" => f64),
            badge_opacity: msg!(badge, "opacity" => f32) as f64,
        }
    }

    /// The window's frame on screen and whether it is currently shown.
    pub unsafe fn window(&self) -> (CGRect, bool) {
        (msg!(self.panel, "frame" => CGRect), msg!(self.panel, "isVisible" => bool))
    }
}

pub struct Probe {
    pub left_reach: f64,
    pub right_reach: f64,
    pub badge_scale: f64,
    pub badge_opacity: f64,
}

impl Logo {
    unsafe fn new(kind: Kind) -> Logo {
        let layer = new(class!("CALayer"));
        msg!(layer, "setBounds:", CGRect = CGRect::new(0.0, 0.0, LOGO, LOGO));
        msg!(layer, "setOpacity:", f32 = 0.0);
        msg!(layer, "addSublayer:", Id = logos::logo(kind, LOGO));

        // The badge overlaps the logo's bottom-right corner.
        let side = BADGE + 2.0 * BADGE_RING;
        let badge = new(class!("CALayer"));
        msg!(badge, "setBounds:", CGRect = CGRect::new(0.0, 0.0, side, side));
        msg!(badge, "setPosition:", CGPoint = CGPoint { x: LOGO - BADGE_INSET, y: BADGE_INSET });
        msg!(badge, "setCornerRadius:", f64 = side / 2.0);
        msg!(badge, "setBackgroundColor:", *const c_void = Color::rgb(0.0, 0.0, 0.0).raw());
        msg!(badge, "setOpacity:", f32 = 0.0);
        msg!(layer, "addSublayer:", Id = badge);

        let disc = new(class!("CALayer"));
        msg!(disc, "setFrame:", CGRect = CGRect::new(BADGE_RING, BADGE_RING, BADGE, BADGE));
        msg!(disc, "setCornerRadius:", f64 = BADGE / 2.0);
        msg!(badge, "addSublayer:", Id = disc);

        let glyph = stroke_layer(side, 1.8);
        msg!(glyph, "setStrokeColor:", *const c_void = Color::rgb(0.0, 0.0, 0.0).raw());
        msg!(badge, "addSublayer:", Id = glyph);

        Logo { layer, badge, disc, glyph }
    }

    /// Changes the badge from what it showed for `old` (`None` if the logo
    /// wasn't on screen) to what `new` needs.
    unsafe fn show(&self, old: Option<Status>, new: Status) {
        if old == Some(new) {
            return;
        }
        let on_screen = old.is_some();
        let had_badge = old.is_some_and(|old| old != Status::Working);
        msg!(self.disc, "removeAnimationForKey:", Id = ns!("pulse"));

        // Marks are placed inside the disc, within its ring.
        let side = BADGE + 2.0 * BADGE_RING;
        let inset = BADGE_RING / side;
        let (colour, glyph) = match new {
            Status::Working => {
                // Working is the logo alone.
                if had_badge {
                    fade(self.badge, 0.0, 0.18);
                } else {
                    set_opacity(self.badge, 0.0);
                }
                return;
            }
            Status::Waiting => (AMBER, None),
            Status::Done => (GREEN, Some(checkmark(side, inset + 0.04))),
            Status::Failed => (RED, Some(cross(side, inset + 0.06))),
        };

        msg!(self.disc, "setBackgroundColor:", *const c_void = rgb(colour).raw());
        msg!(self.glyph, "setPath:", *const c_void = glyph.as_ref().map_or(std::ptr::null(), Path::raw));
        if had_badge || !on_screen {
            set_opacity(self.badge, 1.0);
        } else {
            fade(self.badge, 1.0, 0.12);
        }
        if on_screen {
            pop(self.badge, if had_badge { 0.6 } else { 0.2 });
            if glyph.is_some() {
                draw_in(self.glyph);
            }
        }
        if new == Status::Waiting {
            pulse(self.disc);
        }
    }
}

impl Slot {
    unsafe fn new(number: usize, font: Id) -> Slot {
        let frame = CGRect::new(0.0, 0.0, NUMBER, NUMBER);
        let layer = new(class!("CALayer"));
        msg!(layer, "setBounds:", CGRect = frame);
        msg!(layer, "setOpacity:", f32 = 0.0);

        // The digit is drawn from the font's own outline, centred in the square.
        let digit = new(class!("CAShapeLayer"));
        msg!(digit, "setFrame:", CGRect = frame);
        let character = char::from_digit(number as u32, 10).unwrap_or('+');
        if let Some(outline) = Path::glyph(font, character) {
            let bounds = outline.bounds();
            let centred = outline.transformed(CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: NUMBER / 2.0 - (bounds.origin.x + bounds.size.width / 2.0),
                ty: NUMBER / 2.0 - (bounds.origin.y + bounds.size.height / 2.0),
            });
            msg!(digit, "setPath:", *const c_void = centred.raw());
        }
        msg!(layer, "addSublayer:", Id = digit);

        let mark = stroke_layer(NUMBER, 2.1);
        msg!(mark, "setOpacity:", f32 = 0.0);
        msg!(layer, "addSublayer:", Id = mark);

        Slot { layer, digit, mark }
    }

    /// Changes the slot from what it showed for `old` (`None` if it wasn't on
    /// screen) to what `new` needs: a number while the session runs, a mark
    /// once it has finished.
    unsafe fn show(&self, old: Option<Status>, new: Status) {
        if old == Some(new) {
            return;
        }
        msg!(self.digit, "removeAnimationForKey:", Id = ns!("pulse"));
        let was_finished = old.is_some_and(Status::finished);

        if new.finished() {
            let (colour, outline) = if new == Status::Done { (GREEN, checkmark(NUMBER, 0.12)) } else { (RED, cross(NUMBER, 0.2)) };
            msg!(self.mark, "setStrokeColor:", *const c_void = rgb(colour).raw());
            msg!(self.mark, "setPath:", *const c_void = outline.raw());
            if old.is_some() {
                // The number turns into the mark.
                fade(self.digit, 0.0, 0.12);
                fade(self.mark, 1.0, 0.1);
                pop(self.mark, 0.3);
                draw_in(self.mark);
            } else {
                set_opacity(self.digit, 0.0);
                set_opacity(self.mark, 1.0);
            }
        } else {
            let colour = if new == Status::Waiting { AMBER } else { WHITE };
            msg!(self.digit, "setFillColor:", *const c_void = rgb(colour).raw());
            if was_finished {
                // The session picked up again: back to its number.
                fade(self.mark, 0.0, 0.12);
                fade(self.digit, 1.0, 0.15);
                pop(self.digit, 0.6);
            } else {
                set_opacity(self.mark, 0.0);
                set_opacity(self.digit, 1.0);
            }
            if new == Status::Waiting {
                pulse(self.digit);
            }
        }
    }
}

/// The system's rounded font, semibold, for the session numbers.
unsafe fn number_font() -> Id {
    let font = msg!(class!("NSFont"), "systemFontOfSize:weight:", f64 = NUMBER_FONT_SIZE, f64 = NSFontWeightSemibold => Id);
    let descriptor = msg!(font, "fontDescriptor" => Id);
    let rounded = msg!(descriptor, "fontDescriptorWithDesign:", Id = NSFontDescriptorSystemDesignRounded => Id);
    let font = if rounded.is_null() {
        font
    } else {
        let rounded = msg!(class!("NSFont"), "fontWithDescriptor:size:", Id = rounded, f64 = NUMBER_FONT_SIZE => Id);
        if rounded.is_null() { font } else { rounded }
    };
    msg!(font, "retain" => Id)
}

/// A square layer that strokes a path with round ends, for checkmarks and crosses.
unsafe fn stroke_layer(side: f64, line_width: f64) -> Id {
    let layer = new(class!("CAShapeLayer"));
    msg!(layer, "setFrame:", CGRect = CGRect::new(0.0, 0.0, side, side));
    msg!(layer, "setFillColor:", *const c_void = std::ptr::null());
    msg!(layer, "setLineWidth:", f64 = line_width);
    msg!(layer, "setLineCap:", Id = kCALineCapRound);
    msg!(layer, "setLineJoin:", Id = kCALineJoinRound);
    layer
}

/// A checkmark for a square `side` points across, kept `inset` (a fraction of
/// the side) clear of its edges.
unsafe fn checkmark(side: f64, inset: f64) -> Path {
    let at = |x: f64, y: f64| ((inset + x * (1.0 - 2.0 * inset)) * side, (inset + y * (1.0 - 2.0 * inset)) * side);
    let (start, corner, end) = (at(0.14, 0.54), at(0.40, 0.80), at(0.88, 0.22));
    let mut path = Path::top_down(side);
    path.move_to(start.0, start.1);
    path.line_to(corner.0, corner.1);
    path.line_to(end.0, end.1);
    path
}

unsafe fn cross(side: f64, inset: f64) -> Path {
    let (near, far) = (inset * side, (1.0 - inset) * side);
    let mut path = Path::top_down(side);
    for (from, to) in [((near, near), (far, far)), ((far, near), (near, far))] {
        path.move_to(from.0, from.1);
        path.line_to(to.0, to.1);
    }
    path
}

unsafe fn rgb(colour: (f64, f64, f64)) -> Color {
    Color::rgb(colour.0, colour.1, colour.2)
}

// Animation

/// Moves a layer straight to `position`.
unsafe fn jump(layer: Id, position: CGPoint) {
    msg!(layer, "removeAnimationForKey:", Id = ns!("position"));
    msg!(layer, "setPosition:", CGPoint = position);
}

/// Springs a layer from wherever it appears right now to `position`.
unsafe fn slide(layer: Id, position: CGPoint) {
    let from = msg!(displayed(layer, ns!("position")), "position" => CGPoint);
    msg!(layer, "setPosition:", CGPoint = position);
    if from == position {
        return;
    }
    let animation = spring(ns!("position"), 224.0, 21.5);
    msg!(animation, "setFromValue:", Id = msg!(class!("NSValue"), "valueWithPoint:", CGPoint = from => Id));
    msg!(animation, "setToValue:", Id = msg!(class!("NSValue"), "valueWithPoint:", CGPoint = position => Id));
    msg!(layer, "addAnimation:forKey:", Id = animation, Id = ns!("position"));
}

unsafe fn set_opacity(layer: Id, opacity: f32) {
    msg!(layer, "removeAnimationForKey:", Id = ns!("opacity"));
    msg!(layer, "setOpacity:", f32 = opacity);
}

unsafe fn fade(layer: Id, opacity: f32, duration: f64) {
    let from = msg!(displayed(layer, ns!("opacity")), "opacity" => f32);
    msg!(layer, "setOpacity:", f32 = opacity);
    if from == opacity {
        return;
    }
    let animation = msg!(class!("CABasicAnimation"), "animationWithKeyPath:", Id = ns!("opacity") => Id);
    msg!(animation, "setFromValue:", Id = number(from as f64));
    msg!(animation, "setToValue:", Id = number(opacity as f64));
    msg!(animation, "setDuration:", f64 = duration);
    msg!(layer, "addAnimation:forKey:", Id = animation, Id = ns!("opacity"));
}

/// Fades a layer in a beat late, once the black has slid out underneath it.
unsafe fn appear(layer: Id) {
    msg!(layer, "setOpacity:", f32 = 1.0);
    let animation = msg!(class!("CABasicAnimation"), "animationWithKeyPath:", Id = ns!("opacity") => Id);
    msg!(animation, "setFromValue:", Id = number(0.0));
    msg!(animation, "setToValue:", Id = number(1.0));
    msg!(animation, "setDuration:", f64 = 0.2);
    msg!(animation, "setBeginTime:", f64 = CACurrentMediaTime() + 0.1);
    msg!(animation, "setFillMode:", Id = kCAFillModeBackwards);
    msg!(layer, "addAnimation:forKey:", Id = animation, Id = ns!("opacity"));
}

/// Bounces a layer up to full size from `scale`.
unsafe fn pop(layer: Id, scale: f64) {
    let animation = spring(ns!("transform.scale"), 420.0, 19.0);
    msg!(animation, "setFromValue:", Id = number(scale));
    msg!(animation, "setToValue:", Id = number(1.0));
    msg!(layer, "addAnimation:forKey:", Id = animation, Id = ns!("pop"));
}

/// Draws a stroked shape in from its start, just after it appears.
unsafe fn draw_in(shape: Id) {
    let animation = msg!(class!("CABasicAnimation"), "animationWithKeyPath:", Id = ns!("strokeEnd") => Id);
    msg!(animation, "setFromValue:", Id = number(0.0));
    msg!(animation, "setToValue:", Id = number(1.0));
    msg!(animation, "setDuration:", f64 = 0.24);
    msg!(animation, "setBeginTime:", f64 = CACurrentMediaTime() + 0.1);
    msg!(animation, "setFillMode:", Id = kCAFillModeBackwards);
    msg!(animation, "setTimingFunction:", Id = timing(kCAMediaTimingFunctionEaseOut));
    msg!(shape, "addAnimation:forKey:", Id = animation, Id = ns!("draw"));
}

/// A slow throb, to draw the eye while the agent waits on the user.
unsafe fn pulse(layer: Id) {
    let animation = msg!(class!("CABasicAnimation"), "animationWithKeyPath:", Id = ns!("opacity") => Id);
    msg!(animation, "setFromValue:", Id = number(1.0));
    msg!(animation, "setToValue:", Id = number(0.35));
    msg!(animation, "setDuration:", f64 = 0.8);
    msg!(animation, "setAutoreverses:", bool = true);
    msg!(animation, "setRepeatCount:", f32 = f32::INFINITY);
    msg!(animation, "setTimingFunction:", Id = timing(kCAMediaTimingFunctionEaseInEaseOut));
    msg!(layer, "addAnimation:forKey:", Id = animation, Id = ns!("pulse"));
}

/// The layer whose values match what is on screen: the in-flight copy while
/// the animation named `key` is running, otherwise the layer itself.
unsafe fn displayed(layer: Id, key: Id) -> Id {
    if msg!(layer, "animationForKey:", Id = key => Id).is_null() {
        return layer;
    }
    let presentation = msg!(layer, "presentationLayer" => Id);
    if presentation.is_null() {
        layer
    } else {
        presentation
    }
}

unsafe fn spring(key_path: Id, stiffness: f64, damping: f64) -> Id {
    let animation = msg!(class!("CASpringAnimation"), "animationWithKeyPath:", Id = key_path => Id);
    msg!(animation, "setMass:", f64 = 1.0);
    msg!(animation, "setStiffness:", f64 = stiffness);
    msg!(animation, "setDamping:", f64 = damping);
    msg!(animation, "setDuration:", f64 = msg!(animation, "settlingDuration" => f64));
    animation
}

unsafe fn timing(name: Id) -> Id {
    msg!(class!("CAMediaTimingFunction"), "functionWithName:", Id = name => Id)
}

unsafe fn number(value: f64) -> Id {
    msg!(class!("NSNumber"), "numberWithDouble:", f64 = value => Id)
}
