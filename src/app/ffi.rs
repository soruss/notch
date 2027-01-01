//! The few system interfaces the app needs, declared by hand: the Objective-C
//! runtime (to reach AppKit and Core Animation), Core Graphics paths and
//! colours, and libdispatch for timers on the main thread.

#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_void};

/// An Objective-C object (or class).
pub type Id = *mut c_void;
pub type Selector = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width, height } }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NSEdgeInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CGAffineTransform {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

// Objective-C

// Struct returns below rely on the arm64 calling convention, where
// `objc_msgSend` serves every return type.
#[cfg(not(target_arch = "aarch64"))]
compile_error!("Notch Island targets Apple-silicon Macs, the only ones with a notch.");

#[link(name = "objc")]
extern "C" {
    pub fn objc_getClass(name: *const c_char) -> Id;
    pub fn sel_registerName(name: *const c_char) -> Selector;
    pub fn objc_msgSend();
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    pub fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra_bytes: usize) -> Id;
    pub fn class_addMethod(class: Id, name: Selector, implementation: unsafe extern "C" fn(), types: *const c_char) -> bool;
    pub fn objc_registerClassPair(class: Id);
}

#[link(name = "Foundation", kind = "framework")]
extern "C" {}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    pub static NSFontWeightSemibold: f64;
    pub static NSFontDescriptorSystemDesignRounded: Id;
    pub static NSWorkspaceDidActivateApplicationNotification: Id;
    pub static NSWorkspaceDidTerminateApplicationNotification: Id;
    pub static NSWorkspaceDidLaunchApplicationNotification: Id;
    pub static NSWorkspaceApplicationKey: Id;
    pub static NSApplicationDidChangeScreenParametersNotification: Id;
}

/// Sends an Objective-C message. Arguments are written `Type = value`, and a
/// return type other than `void` follows `=>`:
///
/// ```ignore
/// let layer = msg!(view, "layer" => Id);
/// msg!(panel, "setFrame:display:", CGRect = frame, bool = true);
/// ```
///
/// The types must match the method's real signature; nothing checks them.
macro_rules! msg {
    ($object:expr, $selector:literal $(, $kind:ty = $argument:expr)* => $returns:ty) => {{
        let send: unsafe extern "C" fn($crate::ffi::Id, $crate::ffi::Selector $(, $kind)*) -> $returns =
            ::std::mem::transmute($crate::ffi::objc_msgSend as unsafe extern "C" fn());
        send(
            $object,
            $crate::ffi::sel_registerName(concat!($selector, "\0").as_ptr().cast())
            $(, $argument)*
        )
    }};
    ($object:expr, $selector:literal $(, $kind:ty = $argument:expr)*) => {
        msg!($object, $selector $(, $kind = $argument)* => ())
    };
}

/// Looks up an Objective-C class by name.
macro_rules! class {
    ($name:literal) => {
        $crate::ffi::objc_getClass(concat!($name, "\0").as_ptr().cast())
    };
}

/// An `NSString` for a string literal.
macro_rules! ns {
    ($text:literal) => {
        $crate::ffi::nsstring_from_c(concat!($text, "\0").as_ptr().cast())
    };
}

pub unsafe fn nsstring_from_c(text: *const c_char) -> Id {
    msg!(class!("NSString"), "stringWithUTF8String:", *const c_char = text => Id)
}

pub unsafe fn nsstring(text: &str) -> Id {
    let text = std::ffi::CString::new(text).unwrap_or_default();
    nsstring_from_c(text.as_ptr())
}

/// A new object that is never released; everything the island is built from
/// lives as long as the app does.
pub unsafe fn new(class: Id) -> Id {
    msg!(msg!(class, "alloc" => Id), "init" => Id)
}

// Core Animation

#[link(name = "QuartzCore", kind = "framework")]
extern "C" {
    pub static kCAFillModeBackwards: Id;
    pub static kCAMediaTimingFunctionEaseOut: Id;
    pub static kCAMediaTimingFunctionEaseInEaseOut: Id;
    pub static kCALineCapRound: Id;
    pub static kCALineJoinRound: Id;
    pub fn CACurrentMediaTime() -> f64;
}

/// Groups layer changes and applies them at once, without the implicit
/// quarter-second animations Core Animation would otherwise add.
pub struct Transaction;

impl Transaction {
    pub unsafe fn begin() -> Transaction {
        msg!(class!("CATransaction"), "begin");
        msg!(class!("CATransaction"), "setDisableActions:", bool = true);
        Transaction
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        unsafe { msg!(class!("CATransaction"), "commit") }
    }
}

// Core Graphics

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPathCreateMutable() -> *mut c_void;
    fn CGPathCreateMutableCopyByTransformingPath(path: *const c_void, transform: *const CGAffineTransform) -> *mut c_void;
    fn CGPathMoveToPoint(path: *mut c_void, transform: *const CGAffineTransform, x: f64, y: f64);
    fn CGPathAddLineToPoint(path: *mut c_void, transform: *const CGAffineTransform, x: f64, y: f64);
    fn CGPathAddQuadCurveToPoint(path: *mut c_void, transform: *const CGAffineTransform, cx: f64, cy: f64, x: f64, y: f64);
    fn CGPathAddCurveToPoint(
        path: *mut c_void,
        transform: *const CGAffineTransform,
        c1x: f64,
        c1y: f64,
        c2x: f64,
        c2y: f64,
        x: f64,
        y: f64,
    );
    fn CGPathAddArcToPoint(path: *mut c_void, transform: *const CGAffineTransform, x1: f64, y1: f64, x2: f64, y2: f64, radius: f64);
    fn CGPathAddEllipseInRect(path: *mut c_void, transform: *const CGAffineTransform, rect: CGRect);
    fn CGPathCloseSubpath(path: *mut c_void);
    fn CGPathGetPathBoundingBox(path: *const c_void) -> CGRect;
    fn CGPathRelease(path: *mut c_void);
    fn CGColorCreateSRGB(red: f64, green: f64, blue: f64, alpha: f64) -> *mut c_void;
    fn CGColorRelease(color: *mut c_void);
}

#[link(name = "CoreText", kind = "framework")]
extern "C" {
    fn CTFontGetGlyphsForCharacters(font: Id, characters: *const u16, glyphs: *mut u16, count: isize) -> bool;
    fn CTFontCreatePathForGlyph(font: Id, glyph: u16, transform: *const CGAffineTransform) -> *mut c_void;
}

/// A vector outline. Core Animation layers on the Mac measure y upwards from
/// the bottom edge, which is awkward for a shape that hangs from the top of
/// the screen, so a path can be drawn in top-down coordinates instead.
pub struct Path {
    raw: *mut c_void,
    transform: CGAffineTransform,
}

impl Path {
    /// A path in the layer's own bottom-up coordinates.
    pub unsafe fn new() -> Path {
        Path { raw: CGPathCreateMutable(), transform: CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 } }
    }

    /// A path drawn top-down, for a layer `height` points tall.
    pub unsafe fn top_down(height: f64) -> Path {
        Path { raw: CGPathCreateMutable(), transform: CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: -1.0, tx: 0.0, ty: height } }
    }

    /// The outline of one character in `font` (an `NSFont`), in bottom-up
    /// coordinates with its origin on the baseline.
    pub unsafe fn glyph(font: Id, character: char) -> Option<Path> {
        let mut units = [0u16; 2];
        let units = character.encode_utf16(&mut units);
        let mut glyph = 0u16;
        if units.len() != 1 || !CTFontGetGlyphsForCharacters(font, units.as_ptr(), &mut glyph, 1) {
            return None;
        }
        let raw = CTFontCreatePathForGlyph(font, glyph, std::ptr::null());
        (!raw.is_null()).then(|| Path { raw, transform: CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 } })
    }

    pub unsafe fn move_to(&mut self, x: f64, y: f64) {
        CGPathMoveToPoint(self.raw, &self.transform, x, y);
    }

    pub unsafe fn line_to(&mut self, x: f64, y: f64) {
        CGPathAddLineToPoint(self.raw, &self.transform, x, y);
    }

    pub unsafe fn quad_to(&mut self, control: (f64, f64), end: (f64, f64)) {
        CGPathAddQuadCurveToPoint(self.raw, &self.transform, control.0, control.1, end.0, end.1);
    }

    pub unsafe fn curve_to(&mut self, control1: (f64, f64), control2: (f64, f64), end: (f64, f64)) {
        CGPathAddCurveToPoint(self.raw, &self.transform, control1.0, control1.1, control2.0, control2.1, end.0, end.1);
    }

    /// Rounds the corner at `corner` on the way towards `towards`.
    pub unsafe fn round_corner(&mut self, corner: (f64, f64), towards: (f64, f64), radius: f64) {
        CGPathAddArcToPoint(self.raw, &self.transform, corner.0, corner.1, towards.0, towards.1, radius);
    }

    pub unsafe fn circle(&mut self, centre: (f64, f64), radius: f64) {
        let bounds = CGRect::new(centre.0 - radius, centre.1 - radius, radius * 2.0, radius * 2.0);
        CGPathAddEllipseInRect(self.raw, &self.transform, bounds);
    }

    pub unsafe fn close(&mut self) {
        CGPathCloseSubpath(self.raw);
    }

    pub unsafe fn bounds(&self) -> CGRect {
        CGPathGetPathBoundingBox(self.raw)
    }

    pub unsafe fn transformed(&self, transform: CGAffineTransform) -> Path {
        Path { raw: CGPathCreateMutableCopyByTransformingPath(self.raw, &transform), transform: self.transform }
    }

    /// The `CGPathRef`, for handing to a layer (which keeps its own reference).
    pub fn raw(&self) -> *const c_void {
        self.raw
    }
}

impl Drop for Path {
    fn drop(&mut self) {
        unsafe { CGPathRelease(self.raw) }
    }
}

pub struct Color(*mut c_void);

impl Color {
    pub unsafe fn rgb(red: f64, green: f64, blue: f64) -> Color {
        Color(CGColorCreateSRGB(red, green, blue, 1.0))
    }

    /// The `CGColorRef`, for handing to a layer (which keeps its own reference).
    pub fn raw(&self) -> *const c_void {
        self.0
    }
}

impl Drop for Color {
    fn drop(&mut self) {
        unsafe { CGColorRelease(self.0) }
    }
}

// Running code on the main thread

/// One of libdispatch's global objects, known only by its address.
#[repr(C)]
pub struct DispatchQueue {
    _opaque: [u8; 0],
}

extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_after_f(when: u64, queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_time(when: u64, delta: i64) -> u64;
}

extern "C" {
    static _dispatch_source_type_read: DispatchQueue;
    static _dispatch_source_type_vnode: DispatchQueue;
    fn dispatch_source_create(kind: *const DispatchQueue, handle: usize, mask: usize, queue: *const DispatchQueue) -> *mut c_void;
    fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
    fn dispatch_source_set_event_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
    fn dispatch_source_set_cancel_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
    fn dispatch_source_cancel(source: *mut c_void);
    fn dispatch_release(object: *mut c_void);
    fn dispatch_resume(object: *mut c_void);
}

type Work = Box<dyn FnOnce()>;

extern "C" fn run(context: *mut c_void) {
    unsafe {
        let work = Box::from_raw(context as *mut Work);
        let pool = objc_autoreleasePoolPush();
        work();
        objc_autoreleasePoolPop(pool);
    }
}

fn context(work: impl FnOnce() + 'static) -> *mut c_void {
    let work: Work = Box::new(work);
    Box::into_raw(Box::new(work)).cast()
}

/// Runs `work` on the main thread whenever `descriptor` has something to
/// read, for as long as the app lives.
pub fn when_readable(descriptor: i32, work: impl FnMut() + 'static) {
    extern "C" fn run_again(context: *mut c_void) {
        unsafe {
            let work = &mut *(context as *mut Box<dyn FnMut()>);
            let pool = objc_autoreleasePoolPush();
            work();
            objc_autoreleasePoolPop(pool);
        }
    }
    let work: Box<dyn FnMut()> = Box::new(work);
    unsafe {
        let source = dispatch_source_create(&raw const _dispatch_source_type_read, descriptor as usize, 0, &raw const _dispatch_main_q);
        dispatch_set_context(source, Box::into_raw(Box::new(work)).cast());
        dispatch_source_set_event_handler_f(source, run_again);
        dispatch_resume(source);
    }
}

/// A file or folder being watched, until this is dropped.
pub struct Watch(*mut c_void);

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            dispatch_source_cancel(self.0);
            dispatch_release(self.0);
        }
    }
}

/// Calls `work` on the main thread whenever the file is written to or the
/// folder gains or loses an entry. The system does the watching.
pub fn when_changed(file: &std::fs::File, work: fn()) -> Option<Watch> {
    struct Context {
        work: fn(),
        /// Its own handle, open until the system is done with it.
        _file: std::fs::File,
    }
    extern "C" fn changed(context: *mut c_void) {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            ((*(context as *mut Context)).work)();
            objc_autoreleasePoolPop(pool);
        }
    }
    extern "C" fn cancelled(context: *mut c_void) {
        drop(unsafe { Box::from_raw(context as *mut Context) });
    }
    const WRITE: usize = 0x2;
    const EXTEND: usize = 0x4;

    let file = file.try_clone().ok()?;
    let descriptor = std::os::fd::AsRawFd::as_raw_fd(&file) as usize;
    unsafe {
        let source =
            dispatch_source_create(&raw const _dispatch_source_type_vnode, descriptor, WRITE | EXTEND, &raw const _dispatch_main_q);
        if source.is_null() {
            return None;
        }
        dispatch_set_context(source, Box::into_raw(Box::new(Context { work, _file: file })).cast());
        dispatch_source_set_event_handler_f(source, changed);
        dispatch_source_set_cancel_handler_f(source, cancelled);
        dispatch_resume(source);
        Some(Watch(source))
    }
}

/// Runs `work` on the main thread in `seconds`. Call from the main thread.
pub fn after(seconds: f64, work: impl FnOnce() + 'static) {
    unsafe {
        let when = dispatch_time(0, (seconds * 1e9) as i64);
        dispatch_after_f(when, &raw const _dispatch_main_q, context(work), run);
    }
}
