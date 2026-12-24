//! Does a document point land on a drawn node?
//!
//! Tested against the commands of [`super::build_hit_scene`], so a tap meets
//! the geometry the renderer draws: deformed by bones, morphed, composed
//! through every group and bone attachment, in this frame's paint order.
//!
//! Only rectangles and ellipses were tappable before, while the editor lets
//! any node be a listener subject: a tap on a path, a compound path, text or
//! an image fired nothing on device.

use super::vello_scene::{path_segments, render_affine, CubicSegment, RenderCommand, RenderShape};
use crate::hierarchy::{apply_point, invert, multiply};

/// How far outside a thin line a finger still counts as on it, in document
/// units. A hairline stroke or an open path is otherwise untappable.
const LINE_SLOP: f64 = 4.0;

/// Straight pieces per cubic when testing paths. Matches what a finger can
/// tell apart at normal zoom; the area test only needs the winding.
const FLATTEN_STEPS: usize = 16;

/// Whether `(x, y)`, in document space, is on `command`'s shape.
pub fn command_contains(command: &RenderCommand, x: f64, y: f64) -> bool {
    let world = multiply(command.parent, render_affine(command.transform));
    let Some(inverse) = invert(world) else {
        return false;
    };
    let (lx, ly) = apply_point(inverse, x, y);
    // The slop is in document units; convert it to the node's own units.
    let scale = (world[0] * world[3] - world[1] * world[2]).abs().sqrt();
    let slop = if scale > f64::EPSILON {
        LINE_SLOP / scale
    } else {
        LINE_SLOP
    };
    let half_stroke = command
        .stroke
        .as_ref()
        .map_or(0.0, |s| s.width.max(0.0) / 2.0);

    match &command.shape {
        RenderShape::Rectangle { width, height, .. } | RenderShape::Image { width, height, .. } => {
            in_box(lx, ly, 0.0, 0.0, *width, *height, half_stroke)
        }
        RenderShape::Ellipse { width, height } => {
            let (rx, ry) = (width / 2.0 + half_stroke, height / 2.0 + half_stroke);
            if rx <= f64::EPSILON || ry <= f64::EPSILON {
                return false;
            }
            let nx = (lx - width / 2.0) / rx;
            let ny = (ly - height / 2.0) / ry;
            nx * nx + ny * ny <= 1.0
        }
        RenderShape::Path { contours, even_odd } => {
            let polylines: Vec<(bool, Vec<(f64, f64)>)> = path_segments(contours)
                .iter()
                .map(|contour| (contour.closed, flatten(&contour.segments)))
                .filter(|(_, points)| points.len() > 1)
                .collect();
            // The area: closed contours, or any contour when it is filled
            // (a fill closes an open path, as it does on screen).
            let filled = !command.fills.is_empty();
            let area: Vec<&[(f64, f64)]> = polylines
                .iter()
                .filter(|(closed, _)| *closed || filled)
                .map(|(_, points)| points.as_slice())
                .collect();
            if !area.is_empty() && inside(&area, lx, ly, *even_odd) {
                return true;
            }
            // The line itself: strokes, and open contours with no fill.
            let reach = half_stroke + slop;
            polylines.iter().any(|(closed, points)| {
                (command.stroke.is_some() || !(*closed || filled))
                    && near_polyline(points, *closed, lx, ly, reach)
            })
        }
        RenderShape::Text {
            font_size, glyphs, ..
        } => {
            let Some(first) = glyphs.first() else {
                return false;
            };
            // Glyph `y` is the baseline; an advance is not carried, so the
            // last glyph is given a generous em-wide cell.
            let (mut left, mut right) = (first.x, first.x);
            let (mut top, mut bottom) = (first.y, first.y);
            for glyph in glyphs {
                left = left.min(glyph.x);
                right = right.max(glyph.x);
                top = top.min(glyph.y);
                bottom = bottom.max(glyph.y);
            }
            in_box(
                lx,
                ly,
                left,
                top - font_size,
                right + font_size - left,
                bottom + font_size * 0.3 - (top - font_size),
                0.0,
            )
        }
    }
}

fn in_box(x: f64, y: f64, left: f64, top: f64, width: f64, height: f64, grow: f64) -> bool {
    // A negative size (a mirrored box) still covers the same area.
    let (x0, x1) = (left.min(left + width) - grow, left.max(left + width) + grow);
    let (y0, y1) = (top.min(top + height) - grow, top.max(top + height) + grow);
    x >= x0 && x <= x1 && y >= y0 && y <= y1
}

fn flatten(segments: &[CubicSegment]) -> Vec<(f64, f64)> {
    let mut points = Vec::with_capacity(segments.len() * FLATTEN_STEPS + 1);
    for (index, segment) in segments.iter().enumerate() {
        if index == 0 {
            points.push(segment.start);
        }
        for step in 1..=FLATTEN_STEPS {
            points.push(cubic_point(segment, step as f64 / FLATTEN_STEPS as f64));
        }
    }
    points
}

fn cubic_point(s: &CubicSegment, t: f64) -> (f64, f64) {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        a * s.start.0 + b * s.control1.0 + c * s.control2.0 + d * s.end.0,
        a * s.start.1 + b * s.control1.1 + c * s.control2.1 + d * s.end.1,
    )
}

/// Winding test over every contour together, so a hole cut by a second
/// contour stays a hole under either rule.
fn inside(contours: &[&[(f64, f64)]], x: f64, y: f64, even_odd: bool) -> bool {
    let mut winding = 0i32;
    for points in contours {
        let n = points.len();
        for i in 0..n {
            let (x0, y0) = points[i];
            let (x1, y1) = points[(i + 1) % n];
            if y0 <= y {
                if y1 > y && cross(x0, y0, x1, y1, x, y) > 0.0 {
                    winding += 1;
                }
            } else if y1 <= y && cross(x0, y0, x1, y1, x, y) < 0.0 {
                winding -= 1;
            }
        }
    }
    if even_odd {
        winding % 2 != 0
    } else {
        winding != 0
    }
}

fn cross(x0: f64, y0: f64, x1: f64, y1: f64, x: f64, y: f64) -> f64 {
    (x1 - x0) * (y - y0) - (x - x0) * (y1 - y0)
}

fn near_polyline(points: &[(f64, f64)], closed: bool, x: f64, y: f64, reach: f64) -> bool {
    let reach2 = reach * reach;
    let mut pairs: Vec<((f64, f64), (f64, f64))> =
        points.windows(2).map(|w| (w[0], w[1])).collect();
    if closed {
        if let (Some(&last), Some(&first)) = (points.last(), points.first()) {
            pairs.push((last, first));
        }
    }
    pairs
        .into_iter()
        .any(|(a, b)| distance2_to_segment(a, b, x, y) <= reach2)
}

fn distance2_to_segment(a: (f64, f64), b: (f64, f64), x: f64, y: f64) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > f64::EPSILON {
        (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (px, py) = (a.0 + t * dx, a.1 + t * dy);
    (x - px).powi(2) + (y - py).powi(2)
}
