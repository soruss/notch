use crate::ffi::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by the self-test to see the island as it looks on a display with no notch.
pub static PRETEND_NO_NOTCH: AtomicBool = AtomicBool::new(false);

/// Where the notch is, in global screen coordinates (y measured upwards).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notch {
    /// False when no notched display is attached. The island then hangs as a
    /// small tab from the top-centre of the main screen, and `left` is that
    /// screen's centre.
    pub exists: bool,
    /// The notch's left edge.
    pub left: f64,
    pub width: f64,
    pub height: f64,
    /// The top edge of the screen.
    pub top: f64,
}

impl Notch {
    pub unsafe fn find() -> Notch {
        let screens = msg!(class!("NSScreen"), "screens" => Id);
        let count = msg!(screens, "count" => usize);

        let look_for_notch = !PRETEND_NO_NOTCH.load(Ordering::Relaxed);
        for index in (0..count).filter(|_| look_for_notch) {
            let screen = msg!(screens, "objectAtIndex:", usize = index => Id);
            let insets = msg!(screen, "safeAreaInsets" => NSEdgeInsets);
            // The strips of menu bar either side of the notch.
            let left = msg!(screen, "auxiliaryTopLeftArea" => CGRect);
            let right = msg!(screen, "auxiliaryTopRightArea" => CGRect);
            if insets.top <= 0.0 || left.size.width <= 0.0 || right.size.width <= 0.0 {
                continue;
            }
            let frame = msg!(screen, "frame" => CGRect);
            return Notch {
                exists: true,
                left: frame.origin.x + left.size.width,
                width: frame.size.width - left.size.width - right.size.width,
                height: insets.top,
                top: frame.origin.y + frame.size.height,
            };
        }

        // No notched display attached (lid closed, say).
        let mut screen = msg!(class!("NSScreen"), "mainScreen" => Id);
        if screen.is_null() && count > 0 {
            screen = msg!(screens, "objectAtIndex:", usize = 0 => Id);
        }
        let (frame, visible) = if screen.is_null() {
            (CGRect::default(), CGRect::default())
        } else {
            (msg!(screen, "frame" => CGRect), msg!(screen, "visibleFrame" => CGRect))
        };
        let top = frame.origin.y + frame.size.height;
        let menu_bar = top - (visible.origin.y + visible.size.height);
        Notch {
            exists: false,
            left: frame.origin.x + frame.size.width / 2.0,
            width: 0.0,
            height: menu_bar.max(24.0),
            top,
        }
    }
}
