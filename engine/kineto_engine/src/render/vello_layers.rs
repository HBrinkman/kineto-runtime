//! What a frame may ask of vello 0.9's fixed-size GPU buffers.
//!
//! vello sizes its tile, command and blend-spill buffers with constants
//! (`vello_encoding::BufferSizes::new`). A frame that needs more is not
//! truncated: its fine stage writes nothing, the surface keeps the previous
//! or blank contents, and `render_to_texture` still returns `Ok`. So the
//! renderer has to stay within them itself. Two things in a Kineto document
//! can exceed them on a tablet-sized surface:
//!
//! - Nesting. vello keeps four blend levels per 16x16 tile in registers and
//!   spills every deeper one, with room for 4096 tile-levels; a 13-inch iPad
//!   has 22188 tiles. [`LayerLimits::open`] keeps the exact account and
//!   refuses a layer that would not fit, so the caller can draw it a cheaper
//!   way.
//! - Blur without a filter, which draws a shape once per kernel sample.
//!   [`LayerLimits::samples`] shares one budget between all the blurs of the
//!   frame.

use vello::kurbo::{Affine, Rect, Shape as _};

use super::vello_scene::{
    blur_kernel, shape_path, vello_parent, vello_transform, RenderCap, RenderCommand, RenderJoin,
    RenderScene, RenderShape,
};
use crate::hierarchy::Affine as Matrix;

const TILE: f64 = 16.0;
/// `BLEND_STACK_SPLIT` in vello's shaders.
const FREE_DEPTH: usize = 4;
/// Spilled tile-levels: vello has 4096. The rest is left for the edge tiles
/// of plain clips, which are not counted.
const SPILL_TILES: usize = 3072;
/// Path tiles all blur copies of a frame may take. vello has 2^21, and about
/// eleven command words per copy and tile also keeps this inside its 2^23.
const BLUR_TILES: f64 = 1.0e6;
/// Flattened line segments all blur copies may take, of vello's 2^21.
const BLUR_LINES: f64 = 1.0e6;
/// Fewer copies than this show as separate ghosts; the shape is drawn sharp.
const MIN_SAMPLES: usize = 5;

pub(super) struct LayerLimits {
    /// The drawable, in pixels. `None` for a scene built without a surface,
    /// which is never rendered at a size that could be checked.
    grid: Option<Grid>,
    depth: usize,
    /// The share of its full kernel each blur gets.
    blur_share: f64,
}

struct Grid {
    viewport: Rect,
    columns: usize,
    /// The deepest layer opened over each tile so far.
    deepest: Vec<usize>,
    spilled: usize,
}

impl LayerLimits {
    pub(super) fn new(scene: &RenderScene, surface: Option<(f64, f64)>, fit: Matrix) -> Self {
        let grid = surface.map(|(width, height)| {
            let columns = (width / TILE).ceil().max(1.0) as usize;
            let rows = (height / TILE).ceil().max(1.0) as usize;
            Grid {
                viewport: Rect::new(0.0, 0.0, width, height),
                columns,
                deepest: vec![0; columns * rows],
                spilled: 0,
            }
        });
        let mut limits = Self { grid, depth: 0, blur_share: 1.0 };
        let (mut tiles, mut lines) = (0.0, 0.0);
        let masks = scene.masks.iter().flat_map(|mask| &mask.commands);
        for command in scene.commands.iter().chain(masks) {
            let Some(blur) = command.blur.filter(|blur| *blur > 0.0) else {
                continue;
            };
            let transform = command_transform(command, fit);
            let copies = blur_kernel(blur / 2.0, scale_of(transform)).len() as f64;
            if copies > 1.0 {
                let parts = 1 + command.fills.len().max(1) + 2 * usize::from(command.stroke.is_some());
                let covered = limits.tiles(body_bounds(command, transform)) as f64;
                tiles += copies * covered * parts as f64;
                lines += copies * line_estimate(command);
            }
        }
        limits.blur_share = (BLUR_TILES / tiles.max(1.0)).min(BLUR_LINES / lines.max(1.0)).min(1.0);
        limits
    }

    /// `bounds` cut to the drawable and grown to whole pixels: the clip of a
    /// layer that composites without clipping what it holds.
    pub(super) fn clip(&self, bounds: Rect) -> Rect {
        let whole = bounds.inflate(1.0, 1.0).expand();
        match &self.grid {
            Some(grid) if whole.is_finite() => {
                let cut = whole.intersect(grid.viewport);
                if cut.width() > 0.0 && cut.height() > 0.0 { cut } else { Rect::ZERO }
            }
            Some(grid) => grid.viewport,
            None => whole,
        }
    }

    /// Opens `levels` nested layers over `bounds`, or returns false and opens
    /// none when vello has no room to spill them.
    pub(super) fn open(&mut self, bounds: Rect, levels: usize) -> bool {
        let depth = self.depth + levels;
        if let Some((grid, tiles)) = self.grid.as_mut().and_then(|grid| {
            let tiles = grid.covered(bounds)?;
            Some((grid, tiles))
        }) {
            let spill = |depth: usize| depth.saturating_sub(FREE_DEPTH);
            let cells = || tiles.1.clone().flat_map(|y| tiles.0.clone().map(move |x| (x, y)));
            let columns = grid.columns;
            let extra: usize = cells()
                .map(|(x, y)| spill(depth).saturating_sub(spill(grid.deepest[y * columns + x])))
                .sum();
            if grid.spilled + extra > SPILL_TILES {
                return false;
            }
            grid.spilled += extra;
            for (x, y) in cells() {
                let deepest = &mut grid.deepest[y * columns + x];
                *deepest = depth.max(*deepest);
            }
        }
        self.depth = depth;
        true
    }

    pub(super) fn close(&mut self, levels: usize) {
        self.depth -= levels;
    }

    /// The offset copies that blur a shape: the full kernel when the frame
    /// can afford it, else fewer copies spread over a spiral. No two spiral
    /// samples share a row or column, so an edge keeps as many steps as there
    /// are samples where a coarser square grid would show a few wide ones.
    pub(super) fn samples(&self, sigma: f64, device_scale: f64) -> Vec<(f64, f64, f64)> {
        let full = blur_kernel(sigma, device_scale);
        let count = (full.len() as f64 * self.blur_share).floor() as usize;
        if count >= full.len() {
            return full;
        }
        if count < MIN_SAMPLES {
            return vec![(0.0, 0.0, 1.0)];
        }
        // Equal weights at gaussian-distributed radii, cut at 2.5 sigma like
        // the grid, turning by the golden angle.
        let within = 1.0 - (-0.5f64 * 2.5 * 2.5).exp();
        let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
        (0..count)
            .map(|i| {
                let share = (i as f64 + 0.5) / count as f64 * within;
                let radius = sigma * (-2.0 * (1.0 - share).ln()).sqrt();
                let (sin, cos) = (i as f64 * turn).sin_cos();
                (radius * cos, radius * sin, 1.0 / count as f64)
            })
            .collect()
    }

    fn tiles(&self, bounds: Rect) -> usize {
        self.grid
            .as_ref()
            .and_then(|grid| grid.covered(bounds))
            .map_or(0, |(x, y)| x.len() * y.len())
    }
}

type Span = std::ops::Range<usize>;

impl Grid {
    fn covered(&self, bounds: Rect) -> Option<(Span, Span)> {
        let cut = if bounds.is_finite() { bounds.intersect(self.viewport) } else { self.viewport };
        if cut.width() <= 0.0 || cut.height() <= 0.0 {
            return None;
        }
        let span = |from: f64, to: f64, count: usize| {
            (from / TILE).floor() as usize..((to / TILE).ceil() as usize).min(count)
        };
        Some((
            span(cut.x0, cut.x1, self.columns),
            span(cut.y0, cut.y1, self.deepest.len() / self.columns),
        ))
    }
}

pub(super) fn command_transform(command: &RenderCommand, fit: Matrix) -> Affine {
    vello_parent(fit) * vello_parent(command.parent) * vello_transform(command.transform)
}

pub(super) fn scale_of(transform: Affine) -> f64 {
    transform.determinant().abs().sqrt()
}

/// Everything `command` can paint, in pixels: its body, blur and shadows.
pub(super) fn command_bounds(command: &RenderCommand, fit: Matrix) -> Rect {
    let transform = command_transform(command, fit);
    let blur = command.blur.unwrap_or(0.0).max(0.0) * 1.5;
    let mut bounds =
        transform.transform_rect_bbox(local_body(command).inflate(blur, blur));
    for shadow in &command.shadows {
        let grow = shadow.spread.max(0.0) + shadow.blur.max(0.0) * 1.5;
        let cast = local_shape(command).inflate(grow, grow) + vello::kurbo::Vec2::new(shadow.offset_x, shadow.offset_y);
        bounds = bounds.union(transform.transform_rect_bbox(cast));
    }
    bounds
}

/// The fills and stroke of `command` in pixels, without blur or shadows.
pub(super) fn body_bounds(command: &RenderCommand, transform: Affine) -> Rect {
    transform.transform_rect_bbox(local_body(command))
}

/// [`body_bounds`] grown by `reach` node units on every side.
pub(super) fn blur_bounds(command: &RenderCommand, transform: Affine, reach: f64) -> Rect {
    transform.transform_rect_bbox(local_body(command).inflate(reach, reach))
}

fn local_body(command: &RenderCommand) -> Rect {
    let reach = command.stroke.as_ref().map_or(0.0, |stroke| {
        let miter = if stroke.join == RenderJoin::Miter { stroke.miter_limit } else { 1.0 };
        let cap = if stroke.cap == RenderCap::Square { 1.5 } else { 1.0 };
        stroke.width.abs() * miter.max(cap)
    });
    local_shape(command).inflate(reach, reach)
}

fn local_shape(command: &RenderCommand) -> Rect {
    match &command.shape {
        RenderShape::Text { font_size, glyphs, .. } => glyphs
            .iter()
            .map(|glyph| {
                // Generous: accents and swashes may leave the em box.
                Rect::from_center_size((glyph.x, glyph.y), (0.0, 0.0))
                    .inflate(2.0 * font_size, 2.0 * font_size)
            })
            .reduce(|a, b| a.union(b))
            .unwrap_or(Rect::ZERO),
        shape => shape_path(shape).bounding_box(),
    }
}

/// How many line segments vello flattens one copy of `command` into, roughly.
fn line_estimate(command: &RenderCommand) -> f64 {
    let outline = match &command.shape {
        RenderShape::Text { glyphs, .. } => 80 * glyphs.len(),
        RenderShape::Path { contours, .. } => {
            16 * contours.iter().map(|contour| contour.points.len()).sum::<usize>()
        }
        _ => 64,
    };
    let paints = command.fills.len().max(1) + 4 * usize::from(command.stroke.is_some());
    (outline * paints) as f64
}
