//! Text layout: shaping, line breaking, alignment and text on a path.
//!
//! Runtime parity part E. The editor lays text out with Flutter's paragraph
//! engine, which shapes with HarfBuzz — kerning and standard ligatures are on
//! by default — wraps at the box width, and justifies every soft-wrapped line
//! but the last. The runtime mapped characters to glyphs one by one and
//! summed the advances, so kerned pairs sat apart, ligatures never formed and
//! Justify fell back to Left.
//!
//! Text on a path follows the editor's own renderer
//! (`lib/src/data/frame_renderer.dart` `_paintTextOnPath`, mirrored by the
//! canvas painter): every character is laid out on its own, advances by
//! `max(width, 0.35 em)`, and is centred on the point of the path's polyline
//! at `offset + cursor + advance / 2`, rotated to that segment's tangent and
//! nudged 2 units off the path (to the left of travel, or the right when
//! flipped). The polyline is the editor's too: straight segments as they are,
//! curved ones in 18 even steps of `t`.

use harfrust::{ShaperData, UnicodeBuffer};
use skrifa::FontRef;

use super::vello_scene::{RenderGlyph, RenderPathPoint};
use crate::hierarchy::{apply_point, Affine};

/// One shaped glyph, in document units at the requested size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedGlyph {
    pub id: u32,
    /// Byte index of the cluster this glyph starts in, into the shaped text.
    pub cluster: u32,
    pub x_advance: f64,
    pub x_offset: f64,
    /// Y-down, unlike HarfBuzz's y-up.
    pub y_offset: f64,
}

/// Shapes one run of text with the font's default features (kerning,
/// standard ligatures, contextual alternates — what Flutter applies).
pub fn shape(font: &FontRef<'_>, data: &ShaperData, text: &str, size: f64) -> Vec<ShapedGlyph> {
    if text.is_empty() {
        return Vec::new();
    }
    let shaper = data.shaper(font).build();
    let upem = shaper.units_per_em().max(1) as f64;
    let scale = size / upem;
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    let shaped = shaper.shape(buffer, &[]);
    shaped
        .glyph_infos()
        .iter()
        .zip(shaped.glyph_positions())
        .map(|(info, position)| ShapedGlyph {
            id: info.glyph_id,
            cluster: info.cluster,
            x_advance: position.x_advance as f64 * scale,
            x_offset: position.x_offset as f64 * scale,
            y_offset: -(position.y_offset as f64) * scale,
        })
        .collect()
}

/// How a box of text is aligned; mirrors the schema's `TextAlign`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}

/// Everything box layout needs besides the font.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxStyle {
    pub size: f64,
    /// Baseline of the first line, below the box top.
    pub ascent: f64,
    pub line_height: f64,
    pub letter_spacing: f64,
    pub align: Align,
    /// The authored box width, which lines are aligned in.
    pub width: f64,
    /// Lines wider than this wrap at spaces, as the editor's paragraph does;
    /// 0 or less never wraps.
    pub wrap: f64,
}

struct LineGlyph {
    id: u32,
    x_offset: f64,
    y_offset: f64,
    advance: f64,
    is_space: bool,
}

/// Lays `content` out in the node's own space: one paragraph per `\n`,
/// wrapped at `style.wrap`, aligned within the box width.
pub fn layout_box(
    font: &FontRef<'_>,
    data: &ShaperData,
    content: &str,
    style: BoxStyle,
) -> Vec<RenderGlyph> {
    let mut glyphs = Vec::new();
    let mut baseline = style.ascent;
    for paragraph in content.split('\n') {
        let shaped: Vec<LineGlyph> = shape(font, data, paragraph, style.size)
            .into_iter()
            // A character the face has no glyph for is skipped rather than
            // drawn as a tofu box: the runtime has no fallback font.
            .filter(|glyph| glyph.id != 0)
            .map(|glyph| LineGlyph {
                id: glyph.id,
                x_offset: glyph.x_offset,
                y_offset: glyph.y_offset,
                advance: glyph.x_advance + style.letter_spacing,
                is_space: paragraph[glyph.cluster as usize..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch == ' ' || ch == '\u{3000}'),
            })
            .collect();

        let lines = break_lines(&shaped, style.wrap);
        let count = lines.len();
        for (index, (start, end)) in lines.into_iter().enumerate() {
            let line = &shaped[start..end];
            // The last line of a paragraph is never justified, like
            // Flutter's `TextAlign.justify`.
            let soft_wrapped = index + 1 < count;
            place_line(line, style, soft_wrapped, baseline, &mut glyphs);
            baseline += style.line_height;
        }
    }
    glyphs
}

/// Greedy line breaking at spaces. Returns `[start, end)` glyph ranges; the
/// spaces a line breaks at belong to neither line. A word wider than the box
/// on its own breaks between glyphs, as Flutter's does.
fn break_lines(glyphs: &[LineGlyph], width: f64) -> Vec<(usize, usize)> {
    if width <= 0.0 || glyphs.is_empty() {
        return vec![(0, glyphs.len())];
    }
    let mut lines = Vec::new();
    let mut start = 0;
    while start < glyphs.len() {
        let mut pen = 0.0;
        let mut last_space: Option<usize> = None;
        let mut end = glyphs.len();
        for (i, glyph) in glyphs.iter().enumerate().skip(start) {
            if glyph.is_space {
                last_space = Some(i);
                pen += glyph.advance;
                continue;
            }
            if pen + glyph.advance > width + 1e-6 && i > start {
                end = match last_space {
                    Some(space) if space > start => space,
                    _ => i,
                };
                break;
            }
            pen += glyph.advance;
        }
        lines.push((start, end));
        // Skip the spaces the break consumed.
        start = end;
        while start < glyphs.len() && glyphs[start].is_space && end < glyphs.len() {
            start += 1;
        }
    }
    lines
}

fn place_line(
    line: &[LineGlyph],
    style: BoxStyle,
    soft_wrapped: bool,
    baseline: f64,
    out: &mut Vec<RenderGlyph>,
) {
    // Trailing spaces hang past the edge and take no part in alignment.
    let visible_end = line
        .iter()
        .rposition(|glyph| !glyph.is_space)
        .map_or(0, |i| i + 1);
    let visible_start = line.iter().position(|glyph| !glyph.is_space).unwrap_or(0);
    let width: f64 = line[..visible_end].iter().map(|glyph| glyph.advance).sum();

    let (offset, gap_extra) = match style.align {
        Align::Left => (0.0, 0.0),
        Align::Center => ((style.width - width) / 2.0, 0.0),
        Align::Right => (style.width - width, 0.0),
        Align::Justify => {
            let gaps = line[visible_start..visible_end]
                .iter()
                .filter(|glyph| glyph.is_space)
                .count();
            let extra = style.wrap - width;
            if soft_wrapped && gaps > 0 && extra > 0.0 {
                (0.0, extra / gaps as f64)
            } else {
                (0.0, 0.0)
            }
        }
    };

    let mut pen = offset;
    for (i, glyph) in line.iter().enumerate() {
        out.push(RenderGlyph {
            id: glyph.id,
            x: pen + glyph.x_offset,
            y: baseline + glyph.y_offset,
            rotation: 0.0,
        });
        pen += glyph.advance;
        if glyph.is_space && i >= visible_start && i < visible_end {
            pen += gap_extra;
        }
    }
}

/// The editor's polyline for a path (`samplePathShape`): the first anchor,
/// then each segment's end — straight segments directly, curved ones in 18
/// steps of `t`. A closed path walks back to its first anchor. Points are
/// mapped through `to_world`, the path node's world matrix.
pub fn editor_polyline(points: &[RenderPathPoint], closed: bool, to_world: Affine) -> Vec<(f64, f64)> {
    const CUBIC_STEPS: usize = 18;
    let Some(first) = points.first() else {
        return Vec::new();
    };
    let world = |x: f64, y: f64| apply_point(to_world, x, y);
    let mut out = vec![world(first.anchor_x, first.anchor_y)];
    let count = if closed { points.len() } else { points.len() - 1 };
    for i in 0..count {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let p0 = (a.anchor_x, a.anchor_y);
        let p1 = (a.anchor_x + a.out_handle_x, a.anchor_y + a.out_handle_y);
        let p2 = (b.anchor_x + b.in_handle_x, b.anchor_y + b.in_handle_y);
        let p3 = (b.anchor_x, b.anchor_y);
        let straight = a.out_handle_x == 0.0
            && a.out_handle_y == 0.0
            && b.in_handle_x == 0.0
            && b.in_handle_y == 0.0;
        if straight {
            out.push(world(p3.0, p3.1));
            continue;
        }
        for step in 1..=CUBIC_STEPS {
            let t = step as f64 / CUBIC_STEPS as f64;
            let mt = 1.0 - t;
            let (c0, c1, c2, c3) = (mt * mt * mt, 3.0 * mt * mt * t, 3.0 * mt * t * t, t * t * t);
            out.push(world(
                p0.0 * c0 + p1.0 * c1 + p2.0 * c2 + p3.0 * c3,
                p0.1 * c0 + p1.1 * c1 + p2.1 * c2 + p3.1 * c3,
            ));
        }
    }
    out
}

/// A point on the polyline, with the tangent of the segment it lies on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathSample {
    pub point: (f64, f64),
    pub tangent: (f64, f64),
    pub distance: f64,
}

/// Arc-length samples of a polyline (`_samplesFromPolyline`): zero-length
/// steps are dropped, each sample carries the tangent of the segment that
/// ends at it, and the first borrows the second's.
pub fn path_samples(points: &[(f64, f64)]) -> Vec<PathSample> {
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let mut samples = vec![PathSample {
        point: first,
        tangent: (1.0, 0.0),
        distance: 0.0,
    }];
    let mut distance = 0.0;
    for pair in points.windows(2) {
        let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            continue;
        }
        distance += len;
        samples.push(PathSample {
            point: pair[1],
            tangent: (dx / len, dy / len),
            distance,
        });
    }
    if samples.len() > 1 {
        samples[0].tangent = samples[1].tangent;
    }
    samples
}

/// `sampleAtDistance`: clamped to the ends, linear between samples, the
/// tangent of the segment the distance falls on.
pub fn sample_at(samples: &[PathSample], distance: f64) -> Option<PathSample> {
    let first = *samples.first()?;
    let last = *samples.last()?;
    if distance <= 0.0 {
        return Some(first);
    }
    if distance >= last.distance {
        return Some(last);
    }
    for pair in samples.windows(2) {
        let (prev, next) = (pair[0], pair[1]);
        if next.distance < distance {
            continue;
        }
        let span = next.distance - prev.distance;
        let t = if span == 0.0 {
            0.0
        } else {
            (distance - prev.distance) / span
        };
        return Some(PathSample {
            point: (
                prev.point.0 + (next.point.0 - prev.point.0) * t,
                prev.point.1 + (next.point.1 - prev.point.1) * t,
            ),
            tangent: next.tangent,
            distance,
        });
    }
    Some(last)
}

/// Lays `content` along a world-space polyline, the editor's way. Each glyph
/// carries its own rotation (radians, about its origin).
#[allow(clippy::too_many_arguments)]
pub fn layout_on_path(
    font: &FontRef<'_>,
    data: &ShaperData,
    content: &str,
    size: f64,
    ascent: f64,
    offset: f64,
    flip: bool,
    polyline: &[(f64, f64)],
) -> Vec<RenderGlyph> {
    let samples = path_samples(polyline);
    if samples.len() < 2 {
        return Vec::new();
    }
    let total = samples.last().map_or(0.0, |sample| sample.distance);
    let normal_sign = if flip { 1.0 } else { -1.0 };
    let mut cursor = offset;
    let mut glyphs = Vec::new();
    let mut buf = [0u8; 4];
    for ch in content.chars() {
        // One character at a time, as the editor lays it out: no kerning or
        // ligatures across characters on a path, there either.
        let shaped = shape(font, data, ch.encode_utf8(&mut buf), size);
        let width: f64 = shaped.iter().map(|glyph| glyph.x_advance).sum();
        let advance = width.max(size * 0.35);
        let Some(sample) = sample_at(&samples, cursor + advance / 2.0) else {
            break;
        };
        let (tx, ty) = sample.tangent;
        let normal = (-ty, tx);
        let base = (
            sample.point.0 + normal.0 * normal_sign * 2.0,
            sample.point.1 + normal.1 * normal_sign * 2.0,
        );
        let angle = ty.atan2(tx);
        let (sin, cos) = angle.sin_cos();
        // The painter's box starts half an advance back and one font size up
        // from the baseline point; its own baseline is `ascent` below that.
        let mut pen = -advance / 2.0;
        for glyph in shaped {
            if glyph.id != 0 {
                let lx = pen + glyph.x_offset;
                let ly = ascent - size + glyph.y_offset;
                glyphs.push(RenderGlyph {
                    id: glyph.id,
                    x: base.0 + lx * cos - ly * sin,
                    y: base.1 + lx * sin + ly * cos,
                    rotation: angle,
                });
            }
            pen += glyph.x_advance;
        }
        cursor += advance;
        if cursor > total {
            break;
        }
    }
    glyphs
}
