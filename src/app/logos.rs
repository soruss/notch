//! The agent logos, each built as a layer `size` points square.

use crate::ffi::*;
use notch_island::store::Kind;
use std::ffi::c_void;

pub unsafe fn logo(kind: Kind, size: f64) -> Id {
    match kind {
        Kind::Claude => claude(size),
        Kind::Codex => codex(size),
    }
}

/// The Claude spark.
unsafe fn claude(size: f64) -> Id {
    let outline = svg_path(include_str!("claude-spark.svgpath"));
    let bounds = outline.bounds();
    let scale = (size / bounds.size.width).min(size / bounds.size.height);
    let mid_x = bounds.origin.x + bounds.size.width / 2.0;
    let mid_y = bounds.origin.y + bounds.size.height / 2.0;
    // Centre it, scale it to fit, and turn SVG's top-down y the right way up.
    let fitted = outline.transformed(CGAffineTransform {
        a: scale,
        b: 0.0,
        c: 0.0,
        d: -scale,
        tx: size / 2.0 - scale * mid_x,
        ty: size / 2.0 + scale * mid_y,
    });

    let layer = new(class!("CAShapeLayer"));
    msg!(layer, "setFrame:", CGRect = CGRect::new(0.0, 0.0, size, size));
    msg!(layer, "setPath:", *const c_void = fitted.raw());
    msg!(layer, "setFillColor:", *const c_void = Color::rgb(0.851, 0.467, 0.341).raw());
    layer
}

/// Codex: a soft blue cloud carrying a terminal prompt.
unsafe fn codex(size: f64) -> Id {
    let frame = CGRect::new(0.0, 0.0, size, size);
    let layer = new(class!("CALayer"));
    msg!(layer, "setFrame:", CGRect = frame);

    // Overlapping lobes around a core, filled as one blob.
    let mut cloud = Path::top_down(size);
    let lobes = 8;
    for index in 0..lobes {
        let angle = (index as f64 + 0.5) / lobes as f64 * std::f64::consts::TAU;
        let lobe = (size / 2.0 + angle.cos() * size * 0.285, size / 2.0 + angle.sin() * size * 0.285);
        cloud.circle(lobe, size * 0.2);
    }
    cloud.circle((size / 2.0, size / 2.0), size * 0.33);
    let outline = new(class!("CAShapeLayer"));
    msg!(outline, "setFrame:", CGRect = frame);
    msg!(outline, "setPath:", *const c_void = cloud.raw());

    let gradient = new(class!("CAGradientLayer"));
    msg!(gradient, "setFrame:", CGRect = frame);
    let colors = [Color::rgb(0.72, 0.70, 1.00), Color::rgb(0.40, 0.47, 1.00), Color::rgb(0.22, 0.22, 0.93)];
    let stops = colors.each_ref().map(Color::raw);
    let stops = msg!(class!("NSArray"), "arrayWithObjects:count:", *const *const c_void = stops.as_ptr(), usize = stops.len() => Id);
    msg!(gradient, "setColors:", Id = stops);
    msg!(gradient, "setStartPoint:", CGPoint = CGPoint { x: 0.5, y: 1.0 }); // top
    msg!(gradient, "setEndPoint:", CGPoint = CGPoint { x: 0.5, y: 0.0 });
    msg!(gradient, "setMask:", Id = outline);
    msg!(layer, "addSublayer:", Id = gradient);

    let mut prompt = Path::top_down(size);
    prompt.move_to(0.30 * size, 0.37 * size); // ">"
    prompt.line_to(0.43 * size, 0.50 * size);
    prompt.line_to(0.30 * size, 0.63 * size);
    prompt.move_to(0.53 * size, 0.64 * size); // "_"
    prompt.line_to(0.71 * size, 0.64 * size);
    let stroke = new(class!("CAShapeLayer"));
    msg!(stroke, "setFrame:", CGRect = frame);
    msg!(stroke, "setPath:", *const c_void = prompt.raw());
    msg!(stroke, "setFillColor:", *const c_void = std::ptr::null());
    msg!(stroke, "setStrokeColor:", *const c_void = Color::rgb(1.0, 1.0, 1.0).raw());
    msg!(stroke, "setLineWidth:", f64 = size * 0.085);
    msg!(stroke, "setLineCap:", Id = kCALineCapRound);
    msg!(stroke, "setLineJoin:", Id = kCALineJoinRound);
    msg!(layer, "addSublayer:", Id = stroke);

    layer
}

/// Reads numbers out of an SVG path's `d` attribute.
struct Numbers<'a> {
    text: &'a [u8],
    at: usize,
}

impl Numbers<'_> {
    fn skip_separators(&mut self) {
        while matches!(self.text.get(self.at), Some(b' ' | b',' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn digits(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
    }

    /// The next number. Compact forms like `3.7.3-1` are three numbers.
    fn next(&mut self) -> f64 {
        self.skip_separators();
        let start = self.at;
        if matches!(self.text.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
        }
        self.digits();
        if self.text.get(self.at) == Some(&b'.') {
            self.at += 1;
            self.digits();
        }
        let number = std::str::from_utf8(&self.text[start..self.at]).ok().and_then(|text| text.parse().ok());
        number.unwrap_or_else(|| {
            self.at = self.text.len(); // malformed input: stop rather than loop
            0.0
        })
    }

    fn point(&mut self, relative_to: Option<(f64, f64)>) -> (f64, f64) {
        let (x, y) = (self.next(), self.next());
        let (base_x, base_y) = relative_to.unwrap_or((0.0, 0.0));
        (base_x + x, base_y + y)
    }
}

/// Just enough of the SVG path grammar (M L H V C S Q Z, absolute and
/// relative) to turn a logo's `d` attribute into a path, in SVG coordinates.
unsafe fn svg_path(d: &str) -> Path {
    let mut numbers = Numbers { text: d.as_bytes(), at: 0 };
    let mut path = Path::new();
    let mut current = (0.0, 0.0);
    let mut subpath_start = (0.0, 0.0);
    let mut last_control: Option<(f64, f64)> = None;
    let mut command = 0u8;

    loop {
        numbers.skip_separators();
        let Some(&next) = numbers.text.get(numbers.at) else { break };
        if next.is_ascii_alphabetic() {
            command = next;
            numbers.at += 1;
        } else if command == 0 {
            break;
        }
        let base = command.is_ascii_lowercase().then_some(current);

        match command.to_ascii_uppercase() {
            b'M' => {
                current = numbers.point(base);
                subpath_start = current;
                path.move_to(current.0, current.1);
                last_control = None;
                // Further coordinate pairs after a move are implicit lines.
                command = if base.is_some() { b'l' } else { b'L' };
            }
            b'L' => {
                current = numbers.point(base);
                path.line_to(current.0, current.1);
                last_control = None;
            }
            b'H' => {
                current.0 = base.map_or(0.0, |base| base.0) + numbers.next();
                path.line_to(current.0, current.1);
                last_control = None;
            }
            b'V' => {
                current.1 = base.map_or(0.0, |base| base.1) + numbers.next();
                path.line_to(current.0, current.1);
                last_control = None;
            }
            b'C' => {
                let (control1, control2, end) = (numbers.point(base), numbers.point(base), numbers.point(base));
                path.curve_to(control1, control2, end);
                last_control = Some(control2);
                current = end;
            }
            b'S' => {
                let reflected = last_control.map_or(current, |control| (2.0 * current.0 - control.0, 2.0 * current.1 - control.1));
                let (control2, end) = (numbers.point(base), numbers.point(base));
                path.curve_to(reflected, control2, end);
                last_control = Some(control2);
                current = end;
            }
            b'Q' => {
                let (control, end) = (numbers.point(base), numbers.point(base));
                path.quad_to(control, end);
                last_control = None;
                current = end;
            }
            b'Z' => {
                path.close();
                current = subpath_start;
                last_control = None;
                command = 0;
            }
            _ => break,
        }
    }
    path
}
