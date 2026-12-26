use super::assets::{AssetCache, SharedBytes};
use std::collections::{HashMap, HashSet};

use crate::bones::{
    apply_skeletal_transforms, bones_from_document, matrix4_from_affine, solve_fk,
    RuntimePathPoint, IDENTITY_MATRIX4,
};
use crate::format;
use crate::format::generated::kineto::{Component, Group};
use crate::hierarchy::{parent_map, Affine, IDENTITY};
use crate::player::EvaluatedFrame;
#[cfg(feature = "vello-render")]
use super::vello_layers::{
    blur_bounds, body_bounds, command_bounds, command_transform, scale_of, LayerLimits,
};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct RenderScene {
    pub commands: Vec<RenderCommand>,
    /// The authored document size, in document units.
    ///
    /// The exporter has always written this and the engine never read it, so
    /// the scene was drawn 1:1 in pixels — a 1920x1080 document on a larger
    /// drawable sat in the corner at the wrong size instead of being fitted
    /// (issue #111 parity audit §5.10).
    pub canvas: (f64, f64),
    /// The virtual camera the whole document is drawn through, already
    /// composed. Identity when the document has none.
    pub camera: Affine,
    /// The artboard background (issue #233, ADR-0011): straight, not
    /// premultiplied, RGBA. The whole surface is cleared to it before any
    /// node is painted. `None` is transparent — every file written before the
    /// field existed, and any whose alpha is 0.
    pub background: Option<[u8; 4]>,
    /// The artwork of every clipping mask in the scene, indexed by
    /// [`RenderLayerKind::Mask::mask`].
    ///
    /// The mask node also draws as ordinary artwork in `commands` (a
    /// creative-app clipping mask keeps its base visible); this is the second
    /// copy whose alpha the masked content is multiplied by, as the editor
    /// paints the mask twice (`frame_renderer.dart:707-711`). Empty in the
    /// hit scene.
    pub masks: Vec<RenderMask>,
}

/// One compositing layer a group opens around its contents (runtime parity
/// plan, part C).
///
/// The editor composites every group with opacity below 1, a blend mode, or a
/// clipping mask into a layer of its own (`frame_renderer.dart:700`). The
/// render scene stays a flat list that two backends walk, so instead of
/// nesting it, each command carries the stack of layers it sits in, outermost
/// first ([`RenderCommand::layers`]). A backend opens and closes layers
/// between two commands where their stacks differ — [`layer_ops`] does that
/// diff once for every backend.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderLayer {
    /// The group that opened the layer. Two commands with an equal layer at
    /// the same depth share one layer.
    pub group_id: String,
    pub kind: RenderLayerKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderLayerKind {
    /// The group's own opacity and blend mode, applied once to everything
    /// inside it rather than multiplied into each child.
    Composite {
        opacity: f64,
        blend_mode: RenderBlendMode,
    },
    /// The group's clipping mask. Its content is drawn into an isolated
    /// layer, and when the layer closes the backend draws
    /// `RenderScene::masks[mask]` with *destination-in* compositing, so the
    /// content keeps only where — and as much as — the mask has alpha. That
    /// is the editor's `saveLayer` + `BlendMode.dstIn` pair: a
    /// semi-transparent, gradient, stroked, text, image or group mask all
    /// mask softly.
    Mask { mask: usize },
}

/// The artwork of one clipping mask, drawn as the alpha that masks its
/// group's content.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderMask {
    pub group_id: String,
    pub mask_node_id: String,
    /// The mask node's commands (several when the mask is a group), with
    /// their layer stacks relative to the mask itself.
    pub commands: Vec<RenderCommand>,
}

/// One step of walking a command list: open a layer, draw a command, or
/// close a layer. Closing a [`RenderLayerKind::Mask`] layer is where a
/// backend draws the mask artwork.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayerOp<'a> {
    Push(&'a RenderLayer),
    Draw(&'a RenderCommand),
    Pop(&'a RenderLayer),
}

/// The layer pushes, draws and pops that `commands` describe, balanced.
///
/// Consecutive commands share the layers their stacks have in common; where
/// the stacks part, the old layers close innermost first and the new ones
/// open outermost first. A z-order sort that splits a group's children
/// apart (an authored `draw_order` across groups) therefore opens the group's
/// layer twice — two composites instead of one — rather than producing an
/// unbalanced walk.
pub fn layer_ops(commands: &[RenderCommand]) -> Vec<LayerOp<'_>> {
    let mut ops = Vec::with_capacity(commands.len());
    let mut open: Vec<&RenderLayer> = Vec::new();
    for command in commands {
        let shared = open
            .iter()
            .zip(&command.layers)
            .take_while(|(a, b)| **a == *b)
            .count();
        while open.len() > shared {
            ops.push(LayerOp::Pop(open.pop().expect("longer than shared")));
        }
        for layer in &command.layers[shared..] {
            ops.push(LayerOp::Push(layer));
            open.push(layer);
        }
        ops.push(LayerOp::Draw(command));
    }
    while let Some(layer) = open.pop() {
        ops.push(LayerOp::Pop(layer));
    }
    ops
}

/// The background a document clears to, straight RGBA; `None` when absent or
/// fully transparent so those two can never render differently.
pub fn background_of(document: &format::Document<'_>) -> Option<[u8; 4]> {
    let color = document.background()?;
    (color.a() > 0).then(|| [color.r(), color.g(), color.b(), color.a()])
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderCommand {
    pub node_id: String,
    pub node_name: String,
    /// The node's effective opacity: its own times every enclosing group's.
    ///
    /// Informational since part C: the paints carry only the node's *own*
    /// opacity, and each group's opacity is applied once by its
    /// [`RenderLayerKind::Composite`] layer in [`RenderCommand::layers`]. A
    /// backend that does not walk the layers yet (the web Canvas2D preview)
    /// can multiply this in instead.
    pub opacity: f64,
    /// The composed transform of every group above this node (issue #74).
    /// Identity for a top-level node. Groups were exported all along and
    /// nothing read them, so a group with a transform drew its contents at
    /// the wrong place.
    pub parent: Affine,
    pub transform: RenderTransform,
    pub shape: RenderShape,
    /// Every fill, bottom-most first.
    ///
    /// The editor stacks fills on one node — a solid under a gradient is how a
    /// tint is built — and only the first one was ever drawn. Empty means an
    /// unfilled shape.
    pub fills: Vec<RenderPaint>,
    pub stroke: Option<RenderStroke>,
    /// Drop shadows behind this command, in the order they were authored.
    ///
    /// `RenderCommand` had no effects member at all, so a shape with a shadow
    /// drew flat on device (issue #111).
    pub shadows: Vec<RenderShadow>,
    /// Inset drop shadows, drawn inside the shape over its fills and under
    /// its stroke, clipped to its outline.
    pub inner_shadows: Vec<RenderShadow>,
    /// The authored blur amount of the node's first enabled blur effect, or
    /// `None`. The gaussian standard deviation is half of it, as in the
    /// editor (`frame_renderer.dart:891`). It blurs the node's own paint —
    /// fills, inner shadows and stroke — and not its drop shadows, which the
    /// editor draws outside the blur layer.
    pub blur: Option<f64>,
    /// The group layers this command sits in, outermost first. See
    /// [`RenderLayer`] and [`layer_ops`].
    pub layers: Vec<RenderLayer>,
    /// How this node composites against what is already drawn.
    ///
    /// The editor has had 16 modes since M11 and the schema had none, so every
    /// node composited as Normal on device (issue #111).
    pub blend_mode: RenderBlendMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderBlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

/// The render blend mode for a schema value.
///
/// Unknown values composite as Normal, which is the schema default and the
/// only answer that cannot make a node disappear. `tests/schema_coverage.rs`
/// fails if a mode reaches this fallback, so a mode added to the schema is
/// caught rather than silently flattened.
pub fn blend_mode_from_kineto(
    mode: format::generated::kineto::BlendMode,
) -> Option<RenderBlendMode> {
    use format::generated::kineto::BlendMode as Fb;
    Some(match mode {
        Fb::Normal => RenderBlendMode::Normal,
        Fb::Multiply => RenderBlendMode::Multiply,
        Fb::Screen => RenderBlendMode::Screen,
        Fb::Overlay => RenderBlendMode::Overlay,
        Fb::Darken => RenderBlendMode::Darken,
        Fb::Lighten => RenderBlendMode::Lighten,
        Fb::ColorDodge => RenderBlendMode::ColorDodge,
        Fb::ColorBurn => RenderBlendMode::ColorBurn,
        Fb::HardLight => RenderBlendMode::HardLight,
        Fb::SoftLight => RenderBlendMode::SoftLight,
        Fb::Difference => RenderBlendMode::Difference,
        Fb::Exclusion => RenderBlendMode::Exclusion,
        Fb::Hue => RenderBlendMode::Hue,
        Fb::Saturation => RenderBlendMode::Saturation,
        Fb::Color => RenderBlendMode::Color,
        Fb::Luminosity => RenderBlendMode::Luminosity,
        _ => return None,
    })
}

/// A drop shadow, in the node's own space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderShadow {
    pub color: RenderColor,
    pub offset_x: f64,
    pub offset_y: f64,
    /// The authored blur radius. The renderer halves it for a gaussian
    /// standard deviation, matching `frame_renderer.dart:653`.
    pub blur: f64,
    pub spread: f64,
}

/// How an area is painted.
///
/// Gradient geometry is stored **normalised to the node's bounding box**, the
/// way the editor authors and draws it (`frame_renderer.dart:733-765`): 0..1
/// across the box for the linear endpoints and the radial centre and focus,
/// and a radius scaled by the box's longer side. Keeping it normalised here
/// rather than resolving against bounds in `build_render_scene` is what lets
/// the vello and canvas2d backends each resolve it in their own space, and
/// keeps the render scene independent of how a shape computes its bounds.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderPaint {
    Solid(RenderColor),
    LinearGradient {
        stops: Vec<RenderGradientStop>,
        from: (f64, f64),
        to: (f64, f64),
        spread: RenderSpread,
    },
    RadialGradient {
        stops: Vec<RenderGradientStop>,
        center: (f64, f64),
        focal: (f64, f64),
        /// A fraction of the bounding box's longer side.
        radius: f64,
        spread: RenderSpread,
    },
}

impl RenderPaint {
    /// The paint as a single colour, for a backend that cannot draw gradients.
    ///
    /// A gradient collapses to its first stop. That is a visible
    /// approximation, and it is deliberately not what the vello backend does —
    /// it exists so a fallback surface draws *something* recognisable instead
    /// of nothing, which is what a gradient used to get.
    pub fn approximate_color(&self) -> RenderColor {
        match self {
            RenderPaint::Solid(color) => *color,
            RenderPaint::LinearGradient { stops, .. }
            | RenderPaint::RadialGradient { stops, .. } => stops
                .first()
                .map(|stop| stop.color)
                .unwrap_or(RenderColor { r: 0, g: 0, b: 0, a: 0 }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderGradientStop {
    /// 0..1 along the gradient.
    pub offset: f64,
    pub color: RenderColor,
}

/// What the gradient does outside its own 0..1 range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderSpread {
    Pad,
    Reflect,
    Repeat,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderTransform {
    pub x: f64,
    pub y: f64,
    pub rotation: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
    /// Skew angles in radians, like `rotation`; 0 is no skew. Only the
    /// `skewX`/`skewY` tracks set them — the schema's `Transform` has no
    /// static skew, and neither has the editor's `KTransform`. Composed
    /// between rotation and scale, see [`skew_affine`].
    pub skew_x: f64,
    pub skew_y: f64,
}

impl Default for RenderTransform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            anchor_x: 0.0,
            anchor_y: 0.0,
            skew_x: 0.0,
            skew_y: 0.0,
        }
    }
}

/// Skew past this many radians from 90° is held there: `tan` runs to infinity
/// at a right angle and the artwork would collapse onto a line.
const SKEW_LIMIT: f64 = std::f64::consts::FRAC_PI_2 - 1e-3;

/// The skew matrix for `skewX`/`skewY` in radians: x shifts by `tan(skewX)·y`
/// and y by `tan(skewY)·x`, the CSS `skew()` convention.
///
/// The editor's model defines skew tracks (`AnimatedProperty.skewX/Y`) and no
/// matrix for them — `KTransform.toMatrix4` and the editor canvas ignore the
/// tracks. The runtime composes the skew between rotation and scale,
/// `T(x,y)·T(anchor)·R·K·S·T(-anchor)`, so it pivots on the anchor like
/// rotation and scale do and a skew of 0 is exactly the editor's matrix.
pub fn skew_affine(skew_x: f64, skew_y: f64) -> Affine {
    let tan = |angle: f64| angle.clamp(-SKEW_LIMIT, SKEW_LIMIT).tan();
    [1.0, tan(skew_y), tan(skew_x), 1.0, 0.0, 0.0]
}

#[derive(Debug, Clone, PartialEq)]
pub enum RenderShape {
    Rectangle {
        width: f64,
        height: f64,
        /// Uniform corner radius. The editor and the Metal renderer both draw
        /// it; the runtime used to ignore it and draw sharp corners.
        corner_radius: f64,
    },
    Ellipse {
        width: f64,
        height: f64,
    },
    Path {
        contours: Vec<RenderPathContour>,
        /// True for even-odd, false for non-zero. The runtime used to fill
        /// every path non-zero, so an authored even-odd hole filled solid —
        /// while the Metal renderer honoured the document. Three renderers,
        /// three answers.
        even_odd: bool,
    },
    /// A bitmap, drawn into `0..width x 0..height` in the node's own space.
    ///
    /// The PNG bytes have shipped in every `.kvk` since image nodes existed
    /// and nothing drew them (issue #111), so every image was dead weight in
    /// the package and a hole in the artwork.
    Image {
        width: f64,
        height: f64,
        /// Premultiplied-alpha RGBA8, row-major.
        rgba: SharedBytes,
        /// What the pixels are multiplied by. 1 except inside a group whose
        /// fade is folded into its content.
        alpha: f64,
        pixel_width: u32,
        pixel_height: u32,
    },
    /// Laid-out text, ready for the glyph rasteriser.
    ///
    /// Text nodes exported and drew nothing for want of a font. The face
    /// travels with the document (`FontFace` in the schema), and this carries
    /// the glyphs already positioned in the node's own space.
    Text {
        /// The whole TTF/OTF, as shipped in the document.
        font_data: SharedBytes,
        font_size: f64,
        glyphs: Vec<RenderGlyph>,
    },
}

/// One positioned glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderGlyph {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    /// Radians, clockwise in a y-down space, about the glyph's own origin
    /// `(x, y)`. 0 for box text; text on a path turns each glyph to the
    /// path's tangent (runtime parity part E).
    pub rotation: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderPathContour {
    pub closed: bool,
    pub points: Vec<RenderPathPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderPathPoint {
    pub anchor_x: f64,
    pub anchor_y: f64,
    pub in_handle_x: f64,
    pub in_handle_y: f64,
    pub out_handle_x: f64,
    pub out_handle_y: f64,
}

/// One cubic segment of a path, in the shape a renderer needs: absolute
/// points, control handles already resolved against their anchors.
///
/// Split out of the vello conversion so it can be checked without a GPU —
/// and, more to the point, so the runtime's reading of a path can be compared
/// against the editor's. Four implementations of this rule exist (the editor's
/// Dart and Metal renderers, the web runtime and this one) and one of them
/// silently disagreed for months; see `tests/path_parity.rs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicSegment {
    pub start: (f64, f64),
    pub control1: (f64, f64),
    pub control2: (f64, f64),
    pub end: (f64, f64),
}

/// One contour, decomposed into cubics.
#[derive(Debug, Clone, PartialEq)]
pub struct ContourSegments {
    pub closed: bool,
    pub segments: Vec<CubicSegment>,
}

/// Turns authored path points into absolute cubic segments.
///
/// **Handles are relative to their anchor.** A handle of (0,0) means the
/// segment leaves straight, and is emitted as a cubic whose controls sit on
/// its endpoints — one shape for every segment, so a comparison never has to
/// care whether a reader called something a line or a curve.
pub fn path_segments(contours: &[RenderPathContour]) -> Vec<ContourSegments> {
    contours
        .iter()
        .filter(|contour| !contour.points.is_empty())
        .map(|contour| {
            let mut segments = Vec::new();
            for pair in contour.points.windows(2) {
                segments.push(cubic_between(pair[0], pair[1]));
            }
            if contour.closed && contour.points.len() > 2 {
                // The closing segment is a segment like any other: its
                // handles matter too.
                segments.push(cubic_between(
                    *contour.points.last().expect("non-empty"),
                    contour.points[0],
                ));
            }
            ContourSegments {
                closed: contour.closed,
                segments,
            }
        })
        .collect()
}

fn cubic_between(previous: RenderPathPoint, next: RenderPathPoint) -> CubicSegment {
    CubicSegment {
        start: (previous.anchor_x, previous.anchor_y),
        control1: (
            previous.anchor_x + previous.out_handle_x,
            previous.anchor_y + previous.out_handle_y,
        ),
        control2: (next.anchor_x + next.in_handle_x, next.anchor_y + next.in_handle_y),
        end: (next.anchor_x, next.anchor_y),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderStroke {
    pub color: RenderColor,
    pub width: f64,
    /// How the line ends. `RenderStroke` used to be `{color, width}`, so every
    /// stroke drew butt-capped and mitre-joined however it was authored.
    pub cap: RenderCap,
    pub join: RenderJoin,
    pub miter_limit: f64,
    /// Alternating on/off lengths. Empty means a solid line.
    pub dash_array: Vec<f64>,
    pub dash_offset: f64,
    /// Which side of the outline the line sits on.
    pub align: RenderStrokeAlign,
    /// Trim path (issue #158), as fractions of the outline's arc length:
    /// start and end pick the drawn span, offset slides it and wraps. The
    /// neutral `0, 1, 0` draws the whole stroke. See [`trim_windows`].
    pub trim_start: f64,
    pub trim_end: f64,
    pub trim_offset: f64,
}

/// One drawn span of a trimmed stroke, as fractions of the outline's arc
/// length. On a closed outline `to` may exceed 1: the span runs on through
/// the start point as one unbroken piece.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimWindow {
    pub from: f64,
    pub to: f64,
}

/// Spans shorter than this draw nothing rather than a dot.
const EMPTY_TRIM: f64 = 1e-6;

/// The spans of an outline a trimmed stroke draws (issue #158).
///
/// `None` means the trim is neutral: draw the outline untouched, closed
/// contours staying closed. An empty list draws nothing. Otherwise the spans
/// come in path order.
///
/// Start and end clamp to 0..1 and swap when reversed; offset wraps, so an
/// offset of 1 is no offset. On an open outline a span pushed past the end
/// comes back in at the start as a second piece; on a closed one it continues
/// through the seam. The editor runs the same rule — `strokeTrimWindows` in
/// `stroke_trim.dart` and `StrokeTrim.windows` in `StrokeTrim.swift` — and all
/// three test suites read `test/fixtures/stroke_trim_windows.txt`.
pub fn trim_windows(start: f64, end: f64, offset: f64, closed: bool) -> Option<Vec<TrimWindow>> {
    let mut s = if start.is_nan() { 0.0 } else { start.clamp(0.0, 1.0) };
    let mut e = if end.is_nan() { 1.0 } else { end.clamp(0.0, 1.0) };
    if s > e {
        std::mem::swap(&mut s, &mut e);
    }
    let span = e - s;
    if span >= 1.0 - EMPTY_TRIM {
        return None;
    }
    if span <= EMPTY_TRIM {
        return Some(Vec::new());
    }

    let shift = if offset.is_finite() { offset - offset.floor() } else { 0.0 };
    let mut a = s + shift;
    let mut b = e + shift;
    if a >= 1.0 {
        a -= 1.0;
        b -= 1.0;
    }
    if b <= 1.0 || closed {
        return Some(vec![TrimWindow { from: a, to: b }]);
    }
    // Open outline, span wrapped past the end: the part past 1 starts over.
    Some(vec![
        TrimWindow { from: 0.0, to: b - 1.0 },
        TrimWindow { from: a, to: 1.0 },
    ])
}

impl RenderStroke {
    /// Whether the trim changes what this stroke draws at all.
    pub fn is_trimmed(&self) -> bool {
        trim_windows(self.trim_start, self.trim_end, self.trim_offset, true).is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderStrokeAlign {
    Inside,
    Center,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderCap {
    Butt,
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderJoin {
    Miter,
    Round,
    Bevel,
}

pub fn build_render_scene(document: format::Document<'_>, frame: &EvaluatedFrame) -> RenderScene {
    build_render_scene_with(document, frame, &AssetCache::default())
}

/// [`build_render_scene`] with the images and fonts opened before. `assets` must
/// only ever see one document.
pub fn build_render_scene_with(
    document: format::Document<'_>,
    frame: &EvaluatedFrame,
    assets: &AssetCache,
) -> RenderScene {
    build_scene(document, frame, assets, SceneMode::Draw)
}

/// The scene a pointer is tested against: the same nodes, places and paint
/// order as [`build_render_scene`], with two differences.
///
/// - A fully transparent node is kept. An invisible shape over a button is
///   how a hit area is authored, and it has to stay tappable.
/// - Images keep only their box and text its layout box, so a pointer move
///   never decodes a PNG or lays out glyphs.
pub fn build_hit_scene(
    document: format::Document<'_>,
    frame: &EvaluatedFrame,
    assets: &AssetCache,
) -> RenderScene {
    build_scene(document, frame, assets, SceneMode::Hit)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SceneMode {
    Draw,
    Hit,
}

fn build_scene(
    document: format::Document<'_>,
    frame: &EvaluatedFrame,
    assets: &AssetCache,
    mode: SceneMode,
) -> RenderScene {
    let rest_fk = solve_fk(&bones_from_document(&document));
    let parents = parent_map(&document);
    let attached = crate::hierarchy::attach_worlds(&document, &frame.fk);
    let world =
        crate::hierarchy::world_affines_attached(&document, &frame.node_overrides, &attached);
    let mut commands = Vec::new();
    let mut dash_budget = MAX_FRAME_DASHES;

    // A node's own visibility and opacity are not the whole story: a group
    // hides and fades what is inside it. Groups emit no draw command of their
    // own, so without this a hidden group's children still drew and a faded
    // group did not fade — the editor composites a layer per group
    // (`frame_renderer.dart:469`).
    let nodes_by_id: HashMap<&str, format::Node<'_>> = document
        .nodes()
        .unwrap_or_default()
        .iter()
        .map(|node| (node.id(), node))
        .collect();
    // Every group whose clipping mask is live, with the index its mask
    // artwork gets in `RenderScene::masks`.
    let masks = effective_masks(&document);

    // A text-on-path node's curve: the path node's drawn outline (morph and
    // skinning included) as the editor's polyline, in world space.
    let path_polyline = |path_id: &str| -> Option<Vec<(f64, f64)>> {
        let path_node = *nodes_by_id.get(path_id)?;
        let path = path_node.component_as_path()?;
        let overrides = frame.node_overrides.get(path_id);
        let (parent, transform) = match attached.get(path_id) {
            Some(world) => (*world, RenderTransform::default()),
            None => (
                parents
                    .get(path_id)
                    .and_then(|parent_id| world.get(parent_id))
                    .copied()
                    .unwrap_or(IDENTITY),
                render_transform(path_node.transform(), overrides),
            ),
        };
        let command = path_command(
            path_node, path, 1.0, parent, transform, overrides, &frame.fk, &rest_fk,
        )?;
        let RenderShape::Path { contours, .. } = &command.shape else {
            return None;
        };
        let contour = contours.first()?;
        Some(super::text_layout::editor_polyline(
            &contour.points,
            contour.closed,
            crate::hierarchy::multiply(parent, render_affine(transform)),
        ))
    };

    for node in paint_order(&document, frame) {
        if !node.visible() {
            continue;
        }

        let overrides = frame.node_overrides.get(node.id());
        let own_opacity = overrides
            .and_then(|values| values.scalar("opacity"))
            .unwrap_or(node.opacity() as f64)
            .clamp(0.0, 1.0);

        let Some(inherited) = inherited_opacity(node.id(), &parents, &nodes_by_id, frame) else {
            // An ancestor is hidden, so this node is not on screen at all.
            continue;
        };
        let effective_opacity = (own_opacity * inherited).clamp(0.0, 1.0);
        if effective_opacity <= 0.0 && mode == SceneMode::Draw {
            continue;
        }
        // Paints carry the node's own opacity; each group's applies once, in
        // its composite layer (`group_layers`).
        let opacity = own_opacity;

        let (parent, transform) = match attached.get(node.id()) {
            // Attached to a bone: the bone places it outright, so its own
            // transform does not apply on top.
            Some(world) => (*world, RenderTransform::default()),
            None => (
                // Only the ancestors: the node's own transform still travels
                // as a RenderTransform, which the canvas2d path needs
                // decomposed.
                parents
                    .get(node.id())
                    .and_then(|parent_id| world.get(parent_id))
                    .copied()
                    .unwrap_or(IDENTITY),
                render_transform(node.transform(), overrides),
            ),
        };

        // Dispatched by a single match on the component tag rather than a
        // chain of `component_as_*` ifs. The chain's failure mode was silence:
        // a component it did not know about fell off the end and drew nothing,
        // which is how Text and Image shipped invisible. `component_support`
        // below is the one place that says what the runtime draws, and
        // `tests/schema_coverage.rs` holds it against the schema.
        let command = match node.component_type() {
            Component::Shape => node
                .component_as_shape()
                .and_then(|shape| {
                    shape_command(node, shape, opacity, parent, transform, overrides)
                }),
            Component::Path => node.component_as_path().and_then(|path| {
                path_command(
                    node, path, opacity, parent, transform, overrides, &frame.fk, &rest_fk,
                )
            }),
            Component::CompoundPath => node.component_as_compound_path().and_then(|path| {
                compound_path_command(
                    node, path, opacity, parent, transform, overrides, &frame.fk, &rest_fk,
                )
            }),
            // A group is a transform and a compositing scope, not a mark. Its
            // children carry the drawing.
            Component::Group | Component::NONE => None,
            Component::Image if mode == SceneMode::Hit => {
                node.component_as_image().map(|image| {
                    hit_box_command(
                        node,
                        opacity,
                        parent,
                        transform,
                        RenderShape::Image {
                            width: image.width() as f64,
                            height: image.height() as f64,
                            rgba: Vec::new().into(),
                            alpha: 1.0,
                            pixel_width: 0,
                            pixel_height: 0,
                        },
                    )
                })
            }
            Component::Image => node
                .component_as_image()
                .and_then(|image| {
                    image_command(&document, assets, node, image, opacity, parent, transform)
                }),
            // The layout box when the text has one; otherwise the laid-out
            // glyphs, which `hit_test::command_contains` boxes.
            Component::Text if mode == SceneMode::Hit => {
                node.component_as_text().and_then(|text| {
                    let (width, height) = (text.width() as f64, text.height() as f64);
                    // Text on a path is hit where its glyphs are, not where
                    // its unused box would be.
                    if width > 0.0 && height > 0.0 && text.path_id().is_none() {
                        Some(hit_box_command(
                            node,
                            opacity,
                            parent,
                            transform,
                            RenderShape::Rectangle {
                                width,
                                height,
                                corner_radius: 0.0,
                            },
                        ))
                    } else {
                        text_command(&document, assets, node, text, opacity, parent, transform, overrides, &path_polyline)
                    }
                })
            }
            Component::Text => node.component_as_text().and_then(|text| {
                text_command(&document, assets, node, text, opacity, parent, transform, overrides, &path_polyline)
            }),
            _ => None,
        };
        if let Some(mut command) = command.filter(is_drawable) {
            limit_dashes(&mut command, &mut dash_budget);
            command.opacity = effective_opacity;
            command.layers = group_layers(node.id(), &parents, &nodes_by_id, &masks, frame);
            commands.push(command);
        }
    }

    // The author's z-order. The runtime drew in document order and could not
    // re-sort, so a node sent forward or back in the editor did not move on
    // device (issue #111). A stable sort keeps document order as the
    // tie-break, which is what every pre-#111 file relies on since they all
    // say 0.
    if document
        .nodes()
        .unwrap_or_default()
        .iter()
        .any(|node| node.draw_order() != 0)
    {
        let order: HashMap<&str, i32> = document
            .nodes()
            .unwrap_or_default()
            .iter()
            .map(|node| (node.id(), node.draw_order()))
            .collect();
        commands.sort_by_key(|command| {
            order.get(command.node_id.as_str()).copied().unwrap_or(0)
        });
    }

    // The mask artwork, cut from the commands just built so it is drawn with
    // exactly the paint, place and opacity the visible base has. A mask that
    // drew nothing (hidden, fully transparent) masks its content away, as
    // the editor's `dstIn` against an empty layer does. The hit scene has no
    // use for it.
    let render_masks = if mode == SceneMode::Draw {
        mask_artwork(&masks, &commands, &parents, &nodes_by_id, frame)
    } else {
        Vec::new()
    };

    let canvas = (
        document.canvas_width() as f64,
        document.canvas_height() as f64,
    );
    RenderScene {
        commands,
        canvas,
        camera: camera_affine(&document, frame, canvas),
        background: background_of(&document),
        masks: render_masks,
    }
}

/// The largest coordinate, size or scale the renderers are given. Far past
/// any artboard, and far inside what curve code can still measure.
const MAX_EXTENT: f64 = 1e7;
/// Dashes one stroke, and all strokes of a frame, may be cut into.
const MAX_STROKE_DASHES: f64 = 50_000.0;
const MAX_FRAME_DASHES: f64 = 250_000.0;

/// Whether every number that places or sizes `command` is one the renderers
/// can work with. Animation can carry a value past what any file check sees,
/// and curve code does not finish on infinity, so such a node is not drawn.
fn is_drawable(command: &RenderCommand) -> bool {
    let within = |value: f64| value.abs() <= MAX_EXTENT;
    let t = &command.transform;
    let placed = command.parent.iter().all(|value| within(*value))
        && [
            t.x, t.y, t.rotation, t.scale_x, t.scale_y, t.anchor_x, t.anchor_y, t.skew_x, t.skew_y,
        ]
        .into_iter()
        .all(within);
    let shaped = match &command.shape {
        RenderShape::Rectangle {
            width,
            height,
            corner_radius,
        } => within(*width) && within(*height) && corner_radius.is_finite(),
        RenderShape::Ellipse { width, height } | RenderShape::Image { width, height, .. } => {
            within(*width) && within(*height)
        }
        RenderShape::Path { contours, .. } => contours.iter().all(|contour| {
            contour.points.iter().all(|p| {
                [
                    p.anchor_x,
                    p.anchor_y,
                    p.in_handle_x,
                    p.in_handle_y,
                    p.out_handle_x,
                    p.out_handle_y,
                ]
                .into_iter()
                .all(within)
            })
        }),
        RenderShape::Text {
            font_size, glyphs, ..
        } => {
            within(*font_size)
                && glyphs
                    .iter()
                    .all(|glyph| within(glyph.x) && within(glyph.y) && within(glyph.rotation))
        }
    };
    let stroked = command.stroke.as_ref().is_none_or(|stroke| {
        within(stroke.width) && stroke.miter_limit.is_finite() && within(stroke.dash_offset)
    });
    let effects = command
        .shadows
        .iter()
        .chain(&command.inner_shadows)
        .all(|s| within(s.offset_x) && within(s.offset_y) && within(s.blur) && within(s.spread))
        && command.blur.is_none_or(within);
    let painted = command.fills.iter().all(|fill| match fill {
        RenderPaint::Solid(_) => true,
        RenderPaint::LinearGradient { from, to, .. } => {
            [from.0, from.1, to.0, to.1].into_iter().all(within)
        }
        RenderPaint::RadialGradient {
            center,
            focal,
            radius,
            ..
        } => [center.0, center.1, focal.0, focal.1, *radius]
            .into_iter()
            .all(within),
    });
    placed && shaped && stroked && effects && painted
}

/// Draws a dashed stroke solid when its pattern means nothing (a negative
/// length, or no length at all) or cuts the outline into more pieces than a
/// frame can hold. Dashes that fine are far below a pixel.
fn limit_dashes(command: &mut RenderCommand, budget: &mut f64) {
    let Some(stroke) = &mut command.stroke else {
        return;
    };
    if stroke.dash_array.is_empty() {
        return;
    }
    let period: f64 = stroke.dash_array.iter().sum();
    let meaningful = stroke.dash_array.iter().all(|dash| *dash >= 0.0) && period > 0.0;
    // Never shorter than the outline: the sides of its box, or for a path the
    // legs of its control polygon.
    let length = match &command.shape {
        RenderShape::Rectangle { width, height, .. }
        | RenderShape::Ellipse { width, height }
        | RenderShape::Image { width, height, .. } => 2.0 * (width.abs() + height.abs()),
        RenderShape::Path { contours, .. } => {
            let leg = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
            path_segments(contours)
                .iter()
                .map(|contour| {
                    let sides: f64 = contour
                        .segments
                        .iter()
                        .map(|s| {
                            leg(s.start, s.control1) + leg(s.control1, s.control2) + leg(s.control2, s.end)
                        })
                        .sum();
                    // A closed contour of two points still closes with a line.
                    let ends = contour.segments.first().zip(contour.segments.last());
                    sides + ends.map_or(0.0, |(first, last)| leg(last.end, first.start))
                })
                .sum()
        }
        RenderShape::Text { .. } => 0.0,
    };
    let dashes = length / period * stroke.dash_array.len() as f64;
    if meaningful && dashes <= MAX_STROKE_DASHES && dashes <= *budget {
        *budget -= dashes;
    } else {
        stroke.dash_array.clear();
    }
}

/// A group whose clipping mask is live.
struct EffectiveMask<'a> {
    group_id: &'a str,
    mask_id: &'a str,
}

/// Every live mask, and where each group's is in the list.
struct EffectiveMasks<'a> {
    list: Vec<EffectiveMask<'a>>,
    by_group: HashMap<&'a str, usize>,
}

/// Every group with a live clipping mask, in document order; the position in
/// the list is the mask's index in `RenderScene::masks`.
///
/// The rule is `effectiveMaskChildId` (`document_helpers.dart:331`): the mask
/// names a direct child and the group has something else to mask. The mask
/// node keeps drawing as well: that is what a creative-app clipping mask means
/// and what `frame_renderer.dart:474-483` does.
fn effective_masks<'a>(document: &format::Document<'a>) -> EffectiveMasks<'a> {
    let list: Vec<EffectiveMask<'a>> = document
        .nodes()
        .unwrap_or_default()
        .iter()
        .filter_map(|node| {
            let group = node.component_as_group()?;
            let mask_id = group.mask_child_id()?;
            let children = group.child_ids().unwrap_or_default();
            (children.len() >= 2 && children.iter().any(|child| child == mask_id)).then_some(
                EffectiveMask {
                    group_id: node.id(),
                    mask_id,
                },
            )
        })
        .collect();
    let by_group = list
        .iter()
        .enumerate()
        .rev()
        .map(|(index, mask)| (mask.group_id, index))
        .collect();
    EffectiveMasks { list, by_group }
}

/// The layers every group above `node_id` opens, outermost first.
///
/// Per group, in the editor's order (`_paintGroup`): its composite layer
/// when its opacity is below 1 or its blend mode is not Normal, then — for
/// everything in it but the mask itself — its mask layer.
fn group_layers(
    node_id: &str,
    parents: &HashMap<String, String>,
    nodes: &HashMap<&str, format::Node<'_>>,
    masks: &EffectiveMasks<'_>,
    frame: &EvaluatedFrame,
) -> Vec<RenderLayer> {
    // (group, the child of it this node descends through), innermost first.
    let mut chain: Vec<(&str, &str)> = Vec::new();
    let mut child = node_id;
    let mut current = parents.get(node_id);
    while let Some(group_id) = current {
        if chain.len() > nodes.len() {
            // A cycle in a hand-written file, as in `inherited_opacity`.
            break;
        }
        chain.push((group_id.as_str(), child));
        child = group_id.as_str();
        current = parents.get(group_id);
    }

    let mut layers = Vec::new();
    for (group_id, child) in chain.into_iter().rev() {
        let Some(group) = nodes.get(group_id) else {
            continue;
        };
        let opacity = frame
            .node_overrides
            .get(group_id)
            .and_then(|values| values.scalar("opacity"))
            .unwrap_or(group.opacity() as f64)
            .clamp(0.0, 1.0);
        let blend_mode = blend_mode_from_kineto(group.blend_mode()).unwrap_or_default();
        if opacity < 1.0 || blend_mode != RenderBlendMode::Normal {
            layers.push(RenderLayer {
                group_id: group_id.to_owned(),
                kind: RenderLayerKind::Composite {
                    opacity,
                    blend_mode,
                },
            });
        }
        if let Some(&index) = masks.by_group.get(group_id) {
            if masks.list[index].mask_id != child {
                layers.push(RenderLayer {
                    group_id: group_id.to_owned(),
                    kind: RenderLayerKind::Mask { mask: index },
                });
            }
        }
    }
    layers
}

/// The artwork of every mask: the commands that draw its node — itself, or
/// everything under it when it is a group — with the layers above the mask
/// node stripped, so they are relative to the mask layer they are drawn into.
fn mask_artwork(
    masks: &EffectiveMasks<'_>,
    commands: &[RenderCommand],
    parents: &HashMap<String, String>,
    nodes: &HashMap<&str, format::Node<'_>>,
    frame: &EvaluatedFrame,
) -> Vec<RenderMask> {
    let mut artwork: Vec<RenderMask> = masks
        .list
        .iter()
        .map(|mask| RenderMask {
            group_id: mask.group_id.to_owned(),
            mask_node_id: mask.mask_id.to_owned(),
            commands: Vec::new(),
        })
        .collect();
    if artwork.is_empty() {
        return artwork;
    }
    // Mask node → every mask it is, with the layers above it.
    let mut by_node: HashMap<&str, (usize, Vec<usize>)> = HashMap::new();
    for (index, mask) in masks.list.iter().enumerate() {
        by_node
            .entry(mask.mask_id)
            .or_insert_with(|| {
                let above = group_layers(mask.mask_id, parents, nodes, masks, frame).len();
                (above, Vec::new())
            })
            .1
            .push(index);
    }
    for command in commands {
        let mut current = Some(command.node_id.as_str());
        let mut guard = 0;
        while let Some(id) = current {
            if let Some((above, indices)) = by_node.get(id) {
                for index in indices {
                    let mut command = command.clone();
                    command.layers.drain(..(*above).min(command.layers.len()));
                    artwork[*index].commands.push(command);
                }
            }
            guard += 1;
            if guard > nodes.len() {
                break; // a cycle, as in `group_layers`
            }
            current = parents.get(id).map(String::as_str);
        }
    }
    artwork
}

/// Maps a point on the drawable back into document space.
///
/// The inverse of [`fit_transform`] composed with the camera — everything the
/// renderer puts between a document coordinate and a pixel. A host that hit
/// tests has to undo exactly that, and doing the arithmetic on its side is how
/// it drifts: the surface started fitting the document into the drawable
/// (issue #111) while the reference app still multiplied the touch by the
/// layer's contents scale, so every tap landed somewhere the artwork was not.
///
/// A degenerate surface or a non-invertible camera returns the point
/// unchanged, which is the 1:1 mapping that was correct before the fit.
pub fn document_point(
    canvas: (f64, f64),
    camera: Affine,
    surface: (f64, f64),
    x: f64,
    y: f64,
) -> (f64, f64) {
    let composed = crate::hierarchy::multiply(fit_transform(canvas, surface), camera);
    match crate::hierarchy::invert(composed) {
        Some(inverse) => crate::hierarchy::apply_point(inverse, x, y),
        None => (x, y),
    }
}

/// The virtual camera, as a transform applied to the whole document.
///
/// The editor has drawn through one since M11 and the runtime had no camera at
/// all, so a document that panned or zoomed sat still on device. Camera tracks
/// target the reserved id `__camera__`, which matches no node — the runtime
/// used to hand them to a node lookup that always failed, so they did nothing
/// twice over (issue #111).
///
/// Applied about the canvas centre, which is what
/// `frame_renderer.dart:141-147` does.
pub fn camera_affine(
    document: &format::Document<'_>,
    frame: &EvaluatedFrame,
    canvas: (f64, f64),
) -> Affine {
    use crate::hierarchy::multiply;

    let base = document.camera();
    let overrides = frame.node_overrides.get(CAMERA_NODE_ID);
    let scalar = |key: &str, fallback: f64| {
        overrides
            .and_then(|values| values.scalar(key))
            .unwrap_or(fallback)
    };

    let x = scalar("cameraX", base.map(|c| c.x() as f64).unwrap_or(0.0));
    let y = scalar("cameraY", base.map(|c| c.y() as f64).unwrap_or(0.0));
    let zoom = scalar("cameraZoom", base.map(|c| c.zoom() as f64).unwrap_or(1.0));
    let rotation = scalar(
        "cameraRotation",
        base.map(|c| c.rotation() as f64).unwrap_or(0.0),
    );

    if x == 0.0 && y == 0.0 && zoom == 1.0 && rotation == 0.0 {
        return IDENTITY;
    }

    let (cx, cy) = (canvas.0 / 2.0, canvas.1 / 2.0);
    let (sin, cos) = rotation.sin_cos();
    let mut affine = [1.0, 0.0, 0.0, 1.0, cx, cy];
    affine = multiply(affine, [cos, sin, -sin, cos, 0.0, 0.0]);
    affine = multiply(affine, [zoom, 0.0, 0.0, zoom, 0.0, 0.0]);
    multiply(affine, [1.0, 0.0, 0.0, 1.0, -cx + x, -cy + y])
}

/// The reserved subject id camera tracks target.
///
/// Matches `_cameraNodeId` in `timeline_eval.dart:223`. It is deliberately not
/// a node: a camera is a property of the document, and giving it a node would
/// mean it could be grouped, hidden or masked.
pub const CAMERA_NODE_ID: &str = "__camera__";

/// Nodes back to front, the order the editor paints them (issue #148,
/// `RenderStackResolver`): root nodes in `doc.nodes` order, each group in its
/// `children` order.
///
/// `doc.nodes` alone is not that order. The exporter lists a group's members
/// before the group itself, so a root shape listed after a root group (a
/// background behind a character) drew on top of the whole group. A node
/// claimed by two groups belongs to the first, and one no walk reaches (a
/// cycle) does not draw: the editor's rules.
///
/// The frame changes the walk in two ways (issue #214), both sibling-local
/// (D5) and both the editor's own rules:
///
///  * a Swap Group walks only the child it shows ([`solo_child`]) — and its
///    clipping mask, which keeps its role;
///  * a sibling list with a keyed `drawOrder` child is re-sorted first
///    ([`sorted_siblings`]).
pub fn paint_order<'a>(
    document: &format::Document<'a>,
    frame: &EvaluatedFrame,
) -> Vec<format::Node<'a>> {
    let nodes = document.nodes().unwrap_or_default();
    let by_id: HashMap<&'a str, format::Node<'a>> =
        nodes.iter().map(|node| (node.id(), node)).collect();
    let mut container: HashMap<&'a str, &'a str> = HashMap::new();
    for node in nodes.iter() {
        let Some(group) = node.component_as_group() else {
            continue;
        };
        for child in group.child_ids().unwrap_or_default() {
            if child != node.id() && by_id.contains_key(child) {
                container.entry(child).or_insert(node.id());
            }
        }
    }

    let mut visited: HashSet<&'a str> = HashSet::new();
    let mut out = Vec::with_capacity(nodes.len());
    // Depth-first with an explicit stack; children are pushed in reverse so
    // the first child pops first.
    let roots: Vec<&'a str> = nodes
        .iter()
        .filter(|node| !container.contains_key(node.id()))
        .map(|node| node.id())
        .collect();
    let mut stack = sorted_siblings(roots, frame);
    stack.reverse();
    while let Some(id) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(node) = by_id.get(id).copied() else {
            continue;
        };
        out.push(node);
        if let Some(group) = node.component_as_group() {
            let shown = solo_child(node.id(), group, frame);
            let mask = group.mask_child_id();
            let children: Vec<&'a str> = group
                .child_ids()
                .unwrap_or_default()
                .iter()
                .filter(|child| container.get(child) == Some(&id))
                .filter(|child| match shown {
                    Some(solo) => *child == solo || Some(*child) == mask,
                    None => true,
                })
                .collect();
            let children = sorted_siblings(children, frame);
            stack.extend(children.into_iter().rev());
        }
    }
    out
}

/// The child a group shows this frame, or `None` for every child.
///
/// A `soloIndex` override wins over the file's `solo_child_id`: it indexes
/// the group's `child_ids` as written, and -1 — or an index the group does not
/// have — shows every child (`soloChildAt` in the editor). The file's own
/// solo is taken as written, as `paintedChildren` takes it.
pub fn solo_child<'a>(
    group_id: &str,
    group: Group<'a>,
    frame: &EvaluatedFrame,
) -> Option<&'a str> {
    let children = group.child_ids().unwrap_or_default();
    let keyed = frame
        .node_overrides
        .get(group_id)
        .and_then(|values| values.scalar("soloIndex"));
    match keyed {
        Some(index) => {
            let index = index.round();
            if index >= 0.0 && (index as usize) < children.len() {
                Some(children.get(index as usize))
            } else {
                None
            }
        }
        None => group.solo_child_id(),
    }
}

/// [`ids`] — one sibling list, back to front — re-sorted by this frame's
/// `drawOrder` overrides: a keyed sibling sorts as its rounded value, an
/// unkeyed one as its own position, ties keep the list's order. The rule of
/// `withPosedStackOrder` in the editor. A list with no keyed sibling comes
/// back untouched.
pub fn sorted_siblings<'a>(ids: Vec<&'a str>, frame: &EvaluatedFrame) -> Vec<&'a str> {
    let keyed = |id: &str| {
        frame
            .node_overrides
            .get(id)
            .and_then(|values| values.scalar("drawOrder"))
    };
    if !ids.iter().any(|id| keyed(id).is_some()) {
        return ids;
    }
    let mut indexed: Vec<(usize, &'a str, f64)> = ids
        .into_iter()
        .enumerate()
        .map(|(i, id)| (i, id, keyed(id).map(f64::round).unwrap_or(i as f64)))
        .collect();
    indexed.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
    indexed.into_iter().map(|(_, id, _)| id).collect()
}

/// The transform that fits a document of `canvas` size into a `surface` of
/// pixels, and the offset that centres it.
///
/// The policy is *contain*: scale uniformly by the tighter of the two axes and
/// centre the remainder, so the whole document is visible and nothing is
/// stretched. Uniform is the important half — a non-uniform fit would silently
/// distort every circle in the document.
///
/// Returns identity when either size is degenerate, so a surface that has not
/// been laid out yet draws 1:1 rather than collapsing to nothing.
pub fn fit_transform(canvas: (f64, f64), surface: (f64, f64)) -> Affine {
    let (cw, ch) = canvas;
    let (sw, sh) = surface;
    if !(cw > 0.0 && ch > 0.0 && sw > 0.0 && sh > 0.0) {
        return IDENTITY;
    }
    let scale = (sw / cw).min(sh / ch);
    [
        scale,
        0.0,
        0.0,
        scale,
        (sw - cw * scale) / 2.0,
        (sh - ch * scale) / 2.0,
    ]
}

/// Whether the runtime draws a component, and if not, why.
///
/// FlatBuffers emits schema enums as newtype structs, so Rust cannot force the
/// dispatch above to be exhaustive the way Dart forces the editor-side ledger
/// (`lib/src/data/runtime_capabilities.dart`). This function is the stand-in:
/// `tests/schema_coverage.rs` walks `ENUM_VALUES_COMPONENT` — which the
/// generator regenerates from the schema — and fails on any component that
/// lands in [`ComponentSupport::Unclassified`]. Adding a component to the
/// schema without deciding what the runtime does with it breaks that test.
pub fn component_support(component: Component) -> ComponentSupport {
    match component {
        Component::Shape | Component::Path | Component::CompoundPath => ComponentSupport::Drawn,
        Component::Group => ComponentSupport::NotDrawn(
            "a group is a transform and a compositing scope; its children draw",
        ),
        Component::NONE => ComponentSupport::NotDrawn("no component"),
        Component::Text => ComponentSupport::Drawn,
        Component::Image => ComponentSupport::Drawn,
        _ => ComponentSupport::Unclassified,
    }
}

/// The verdict [`component_support`] returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentSupport {
    /// The renderer emits a command for it.
    Drawn,
    /// Deliberately not drawn, for the stated reason.
    NotDrawn(&'static str),
    /// In the schema, and nobody has said what the runtime does with it.
    Unclassified,
}

/// Lays a text node out into positioned glyphs.
///
/// Layout is deliberately simple: one advance after another along each line,
/// with the node's `letter_spacing` and `line_height`, and the line aligned in
/// the node's own box. That covers Latin text in the families the editor
/// bundles. It is *not* full shaping — no kerning pairs from GPOS, no
/// ligatures, no bidi or complex scripts — so text that needs those sits a
/// little differently here than in the editor. That is a real divergence and
/// it is recorded on the capability ledger rather than left to be discovered
/// on a device.
///
/// Text with no font in the document draws nothing: the runtime has no
/// system-font lookup on purpose, because substituting a face silently
/// renders the document in the wrong one.
fn text_command(
    document: &format::Document<'_>,
    assets: &AssetCache,
    node: format::Node<'_>,
    text: format::generated::kineto::Text<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
    overrides: Option<&crate::animation::NodeOverrides>,
    path_polyline: &dyn Fn(&str) -> Option<Vec<(f64, f64)>>,
) -> Option<RenderCommand> {
    use skrifa::{prelude::*, MetadataProvider};

    let content = text.content()?;
    if content.is_empty() {
        return None;
    }

    let family = text.font_family().unwrap_or_default();
    let bytes = font_bytes(document, family, text.font_weight(), text.italic())?;
    let face = assets.face(document, bytes)?;
    let font = FontRef::new(&face.data).ok()?;

    // `fontSize`, `letterSpacing` and `lineHeight` are animation-only in the
    // editor — the document model has no static field for the latter two — so
    // the track *is* the value. Reading them here is what makes those three
    // properties mean anything at runtime.
    let size = overrides
        .and_then(|values| values.scalar("fontSize"))
        .unwrap_or(text.font_size() as f64);
    let metrics = font.metrics(Size::new(size as f32), LocationRef::default());

    // Text on a path: laid along the referenced path's drawn curve in world
    // space, ignoring the node's own transform and box — the editor paints it
    // that way (`frame_renderer.dart` `_paintTextOnPath`). A missing or
    // non-path target falls back to box text, as in the editor.
    let on_path = text
        .path_id()
        .and_then(path_polyline)
        .map(|polyline| {
            super::text_layout::layout_on_path(
                &font,
                &face.shaper,
                content,
                size,
                metrics.ascent as f64,
                text.path_offset() as f64,
                text.path_flip(),
                &polyline,
            )
        });
    let (glyphs, parent, transform) = match on_path {
        Some(glyphs) => (glyphs, IDENTITY, RenderTransform::default()),
        None => {
            // The editor treats `lineHeight` as a multiplier of the font
            // size; a node with no track gets the face's own line spacing.
            let line_height = overrides
                .and_then(|values| values.scalar("lineHeight"))
                .map(|multiplier| multiplier * size)
                .unwrap_or((metrics.ascent - metrics.descent + metrics.leading) as f64);
            let letter_spacing = overrides
                .and_then(|values| values.scalar("letterSpacing"))
                .unwrap_or(0.0);
            use format::generated::kineto::TextAlign;
            let align = match text.align() {
                TextAlign::Center => super::text_layout::Align::Center,
                TextAlign::Right => super::text_layout::Align::Right,
                TextAlign::Justify => super::text_layout::Align::Justify,
                _ => super::text_layout::Align::Left,
            };
            // Shaped (kerning, ligatures), wrapped where a fixed box wraps
            // and aligned within the box, which is what the editor draws into.
            let glyphs = super::text_layout::layout_box(
                &font,
                &face.shaper,
                content,
                super::text_layout::BoxStyle {
                    size,
                    ascent: metrics.ascent as f64,
                    line_height,
                    letter_spacing,
                    align,
                    width: text.width() as f64,
                    wrap: text.wrap_width() as f64,
                },
            );
            (glyphs, parent, transform)
        }
    };

    if glyphs.is_empty() {
        return None;
    }

    let colour = text
        .color()
        .and_then(|colour| color_from_kineto(colour, opacity))
        .unwrap_or(RenderColor {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        });

    Some(RenderCommand {
        shadows: Vec::new(),
        inner_shadows: Vec::new(),
        blur: None,
        layers: Vec::new(),
        blend_mode: blend_mode_from_kineto(node.blend_mode()).unwrap_or_default(),
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape: RenderShape::Text {
            font_data: face.data.clone(),
            font_size: size,
            glyphs,
        },
        fills: vec![RenderPaint::Solid(colour)],
        stroke: None,
    })
}

/// The bytes for the closest face the document ships.
///
/// Weight and italic are matched exactly first; failing that, any face in the
/// same family, because drawing the text in the wrong weight is better than
/// not drawing it. A family the document does not carry returns nothing.
fn font_bytes<'a>(
    document: &format::Document<'a>,
    family: &str,
    weight: u16,
    italic: bool,
) -> Option<&'a [u8]> {
    let fonts = document.fonts()?;
    let mut fallback = None;
    for face in fonts.iter() {
        if face.family() != family {
            continue;
        }
        let data = face.data()?;
        if face.weight() == weight && face.italic() == italic {
            return Some(data.bytes());
        }
        if fallback.is_none() {
            fallback = Some(data.bytes());
        }
    }
    fallback
}

/// Replaces a path's vertices with an evaluated `pathData` morph.
///
/// A vertex-count mismatch holds the authored geometry, mirroring the editor
/// (`frame_renderer.dart:685`): a morph recorded against a different shape has
/// no correspondence to apply, and stretching one onto the other would produce
/// a shape nobody drew.
///
/// The morph carries anchors and handles only. Bone bindings and weights stay
/// with the authored vertex, because a morph is about where the outline is,
/// not what drives it.
fn apply_morph(
    points: Vec<RuntimePathPoint>,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RuntimePathPoint> {
    let Some(morph) = overrides.and_then(|values| values.path("pathData")) else {
        return points;
    };
    if morph.len() != points.len() {
        return points;
    }
    points
        .into_iter()
        .zip(morph)
        .map(|(point, vertex)| RuntimePathPoint {
            anchor: crate::bones::Point2 {
                x: vertex.anchor.0,
                y: vertex.anchor.1,
            },
            in_handle: crate::bones::Point2 {
                x: vertex.in_handle.0,
                y: vertex.in_handle.1,
            },
            out_handle: crate::bones::Point2 {
                x: vertex.out_handle.0,
                y: vertex.out_handle.1,
            },
            ..point
        })
        .collect()
}

/// What an effect list draws: outer shadows, inset shadows and the blur.
#[derive(Default)]
struct RenderEffects {
    shadows: Vec<RenderShadow>,
    inner_shadows: Vec<RenderShadow>,
    blur: Option<f64>,
}

/// Sample offsets and weights that approximate a gaussian blur of standard
/// deviation `sigma` (node units) as a sum of offset copies, for a backend
/// with no blur filter. `device_scale` is how many pixels one node unit
/// covers, so the sampling is as fine as the pixels need and no finer.
///
/// The copies sit on a square grid at most half a sigma apart — or one pixel
/// apart when that is coarser — out to 2.5 sigma, trimmed to a disc; weights
/// are the gaussian at each offset, normalised to sum to 1. At most 11
/// samples across (≈ 90 in all). A blur under half a pixel returns the
/// single unshifted copy: drawing the node sharp is then the exact answer.
pub fn blur_kernel(sigma: f64, device_scale: f64) -> Vec<(f64, f64, f64)> {
    const MAX_RADIUS_STEPS: f64 = 5.0;
    let sigma_px = sigma * device_scale;
    if !(sigma_px >= 0.5) || !device_scale.is_finite() {
        return vec![(0.0, 0.0, 1.0)];
    }
    let extent = 2.5 * sigma;
    let step = (0.5 * sigma).max(1.0 / device_scale);
    let steps = (extent / step).ceil().min(MAX_RADIUS_STEPS) as i32;
    let step = extent / steps.max(1) as f64;
    let mut samples = Vec::new();
    for iy in -steps..=steps {
        for ix in -steps..=steps {
            let (dx, dy) = (ix as f64 * step, iy as f64 * step);
            let r2 = dx * dx + dy * dy;
            if r2 > extent * extent + 1e-9 {
                continue;
            }
            samples.push((dx, dy, (-r2 / (2.0 * sigma * sigma)).exp()));
        }
    }
    let total: f64 = samples.iter().map(|sample| sample.2).sum();
    for sample in &mut samples {
        sample.2 /= total;
    }
    samples
}

/// Reads an effect list.
///
/// Inset shadows go to their own list: they are drawn inside the shape,
/// clipped to it, rather than behind it. Only the first enabled blur counts,
/// as in the editor (`blurs.first` in `frame_renderer.dart:891`).
fn effects_from(
    effects: Option<
        flatbuffers::Vector<
            '_,
            flatbuffers::ForwardsUOffset<format::generated::kineto::EffectEntry<'_>>,
        >,
    >,
    opacity: f64,
) -> RenderEffects {
    let mut out = RenderEffects::default();
    let Some(effects) = effects else {
        return out;
    };
    for entry in effects.iter() {
        if let Some(shadow) = entry.kind_as_drop_shadow() {
            if !shadow.enabled() {
                continue;
            }
            let Some(color) = shadow
                .color()
                .and_then(|color| color_from_kineto(color, opacity * shadow.opacity() as f64))
            else {
                continue;
            };
            let render = RenderShadow {
                color,
                offset_x: shadow.offset_x() as f64,
                offset_y: shadow.offset_y() as f64,
                blur: shadow.blur() as f64,
                spread: shadow.spread() as f64,
            };
            if shadow.inset() {
                out.inner_shadows.push(render);
            } else {
                out.shadows.push(render);
            }
        } else if let Some(blur) = entry.kind_as_blur() {
            if blur.enabled() && out.blur.is_none() && blur.amount() > 0.0 {
                out.blur = Some(blur.amount() as f64);
            }
        }
    }
    out
}

/// Decodes an image node's PNG and places it in the scene.
///
/// A PNG the decoder rejects produces no command rather than a blank
/// rectangle: an image that fails to decode is a broken asset, and drawing a
/// placeholder over the artwork hides that.
/// A paintless command that only carries a node's place and shape, for
/// [`build_hit_scene`].
fn hit_box_command(
    node: format::Node<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
    shape: RenderShape,
) -> RenderCommand {
    RenderCommand {
        shadows: Vec::new(),
        inner_shadows: Vec::new(),
        blur: None,
        layers: Vec::new(),
        blend_mode: RenderBlendMode::Normal,
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape,
        fills: Vec::new(),
        stroke: None,
    }
}

fn image_command(
    document: &format::Document<'_>,
    assets: &AssetCache,
    node: format::Node<'_>,
    image: format::generated::kineto::Image<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
) -> Option<RenderCommand> {
    let bitmap = assets.image(document, image.png_data()?.bytes())?;

    Some(RenderCommand {
        shadows: Vec::new(),
        inner_shadows: Vec::new(),
        blur: None,
        layers: Vec::new(),
        blend_mode: blend_mode_from_kineto(node.blend_mode()).unwrap_or_default(),
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape: RenderShape::Image {
            width: image.width() as f64,
            height: image.height() as f64,
            rgba: bitmap.rgba,
            alpha: 1.0,
            pixel_width: bitmap.width,
            pixel_height: bitmap.height,
        },
        fills: Vec::new(),
        stroke: None,
    })
}

/// The pixels of a 256 MB bitmap.
const MAX_IMAGE_PIXELS: u64 = 1 << 26;

/// Decodes a PNG to premultiplied RGBA8, which is what vello's image brush
/// wants.
pub(super) fn decode_png(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let decoder = png::Decoder::new(bytes);
    let mut reader = decoder.read_info().ok()?;
    // The size is the header's claim, which nothing has backed up yet. A
    // document with a larger image does not load (`format::validate`).
    let size = u64::from(reader.info().width) * u64::from(reader.info().height);
    if size > MAX_IMAGE_PIXELS {
        return None;
    }
    // Anything but 8 bits per channel is left undrawn below.
    if reader.output_color_type().1 != png::BitDepth::Eight {
        return None;
    }
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(reader.output_buffer_size()).ok()?;
    buffer.resize(reader.output_buffer_size(), 0);
    let info = reader.next_frame(&mut buffer).ok()?;
    buffer.truncate(info.buffer_size());

    let rgba: Vec<u8> = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => buffer,
        (png::ColorType::Rgb, png::BitDepth::Eight) => buffer
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        (png::ColorType::Grayscale, png::BitDepth::Eight) => {
            buffer.iter().flat_map(|v| [*v, *v, *v, 255]).collect()
        }
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => buffer
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        // Anything else (16-bit, a palette the transformer did not expand) is
        // left undrawn rather than guessed at.
        _ => return None,
    };

    // Premultiply: vello composites premultiplied, and straight alpha shows as
    // a bright fringe around every soft edge.
    let rgba = rgba
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            [
                ((p[0] as u32 * a) / 255) as u8,
                ((p[1] as u32 * a) / 255) as u8,
                ((p[2] as u32 * a) / 255) as u8,
                p[3],
            ]
        })
        .collect();

    Some((rgba, info.width, info.height))
}

fn shape_command(
    node: format::Node<'_>,
    shape: format::generated::kineto::Shape<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Option<RenderCommand> {
    let render_shape = if let Some(rect) = shape.geometry_as_rectangle() {
        RenderShape::Rectangle {
            width: overrides
                .and_then(|values| values.scalar("width"))
                .unwrap_or(rect.width() as f64),
            height: overrides
                .and_then(|values| values.scalar("height"))
                .unwrap_or(rect.height() as f64),
            corner_radius: overrides
                .and_then(|values| values.scalar("cornerRadius"))
                .unwrap_or(rect.corner_radius() as f64)
                .max(0.0),
        }
    } else if let Some(ellipse) = shape.geometry_as_ellipse() {
        RenderShape::Ellipse {
            width: overrides
                .and_then(|values| values.scalar("width"))
                .unwrap_or(ellipse.width() as f64),
            height: overrides
                .and_then(|values| values.scalar("height"))
                .unwrap_or(ellipse.height() as f64),
        }
    } else {
        return None;
    };

    let effects = effects_from(shape.effects(), opacity);
    Some(RenderCommand {
        shadows: effects.shadows,
        inner_shadows: effects.inner_shadows,
        blur: effects.blur,
        layers: Vec::new(),
        blend_mode: blend_mode_from_kineto(node.blend_mode()).unwrap_or_default(),
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape: render_shape,
        fills: shape_fill(shape, opacity, overrides),
        stroke: shape_stroke(shape.stroke(), opacity, overrides),
    })
}

fn path_command(
    node: format::Node<'_>,
    path: format::generated::kineto::Path<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
    overrides: Option<&crate::animation::NodeOverrides>,
    current_fk: &std::collections::HashMap<String, crate::bones::Matrix4>,
    rest_fk: &std::collections::HashMap<String, crate::bones::Matrix4>,
) -> Option<RenderCommand> {
    let points = path
        .nodes_v2()
        .map(|nodes| {
            nodes
                .iter()
                .map(RuntimePathPoint::from_path_node_v2)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if points.is_empty() {
        return None;
    }

    // A `pathData` morph replaces the vertices before the skeleton deforms
    // them: the morph is the shape the author drew, and skinning moves that
    // shape. Doing it the other way would deform the rest pose and then throw
    // the result away.
    let points = apply_morph(points, overrides);

    let (local_to_world, world_to_local) = skinning_space(parent, transform);
    let points = apply_skeletal_transforms(
        &points,
        current_fk,
        rest_fk,
        local_to_world,
        world_to_local,
    );
    let effects = effects_from(path.effects(), opacity);
    Some(RenderCommand {
        shadows: effects.shadows,
        inner_shadows: effects.inner_shadows,
        blur: effects.blur,
        layers: Vec::new(),
        blend_mode: blend_mode_from_kineto(node.blend_mode()).unwrap_or_default(),
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape: RenderShape::Path {
            // A single contour cannot self-overlap in a way the two rules
            // disagree about, so non-zero is the honest default here.
            even_odd: false,
            contours: vec![RenderPathContour {
                closed: path.closed(),
                points: points
                    .into_iter()
                    .map(RenderPathPoint::from_runtime)
                    .collect(),
            }],
        },
        fills: path_fill(path, opacity, overrides),
        stroke: shape_stroke(path.stroke(), opacity, overrides),
    })
}

fn compound_path_command(
    node: format::Node<'_>,
    path: format::generated::kineto::CompoundPath<'_>,
    opacity: f64,
    parent: Affine,
    transform: RenderTransform,
    overrides: Option<&crate::animation::NodeOverrides>,
    current_fk: &std::collections::HashMap<String, crate::bones::Matrix4>,
    rest_fk: &std::collections::HashMap<String, crate::bones::Matrix4>,
) -> Option<RenderCommand> {
    let (local_to_world, world_to_local) = skinning_space(parent, transform);
    let contours = path
        .contours()?
        .iter()
        .filter_map(|contour| {
            let points = contour.nodes_v2()?;
            let points = points
                .iter()
                .map(RuntimePathPoint::from_path_node_v2)
                .collect::<Vec<_>>();
            let points = apply_skeletal_transforms(
                &points,
                current_fk,
                rest_fk,
                local_to_world,
                world_to_local,
            );
            Some(RenderPathContour {
                closed: contour.closed(),
                points: points
                    .into_iter()
                    .map(RenderPathPoint::from_runtime)
                    .collect(),
            })
        })
        .collect::<Vec<_>>();

    if contours.is_empty() {
        return None;
    }

    // `CompoundPath.effects` was appended in part C; a file written before it
    // reads as no effects.
    let effects = effects_from(path.effects(), opacity);
    Some(RenderCommand {
        shadows: effects.shadows,
        inner_shadows: effects.inner_shadows,
        blur: effects.blur,
        layers: Vec::new(),
        blend_mode: blend_mode_from_kineto(node.blend_mode()).unwrap_or_default(),
        parent,
        node_id: node.id().to_owned(),
        node_name: node.name().to_owned(),
        opacity,
        transform,
        shape: RenderShape::Path {
            contours,
            even_odd: path.fill_rule() == format::generated::kineto::PathFillRule::EvenOdd,
        },
        fills: compound_path_fill(path, opacity, overrides),
        stroke: shape_stroke(path.stroke(), opacity, overrides),
    })
}

/// The opacity every ancestor contributes, or `None` when one of them is
/// hidden.
///
/// The product only feeds [`RenderCommand::opacity`] and the "skip what is
/// fully transparent" test. The vello backend fades a group once, through
/// its composite layer ([`group_layers`]), the way the editor composites a
/// layer per group — multiplying into each child made overlapping children
/// of a faded group show through each other.
fn inherited_opacity(
    node_id: &str,
    parents: &HashMap<String, String>,
    nodes: &HashMap<&str, format::Node<'_>>,
    frame: &EvaluatedFrame,
) -> Option<f64> {
    let mut opacity = 1.0;
    let mut current = parents.get(node_id);
    let mut guard = 0;
    while let Some(parent_id) = current {
        if guard > nodes.len() {
            // A cycle in a hand-written file stops the walk rather than
            // hanging the runtime, matching `world_affines`.
            break;
        }
        guard += 1;
        if let Some(parent) = nodes.get(parent_id.as_str()) {
            if !parent.visible() {
                return None;
            }
            let parent_opacity = frame
                .node_overrides
                .get(parent_id.as_str())
                .and_then(|values| values.scalar("opacity"))
                .unwrap_or(parent.opacity() as f64)
                .clamp(0.0, 1.0);
            opacity *= parent_opacity;
        }
        current = parents.get(parent_id);
    }
    Some(opacity)
}

fn render_transform(
    transform: Option<format::Transform<'_>>,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> RenderTransform {
    let base = transform
        .map(|transform| RenderTransform {
            x: transform.x() as f64,
            y: transform.y() as f64,
            rotation: transform.rotation() as f64,
            scale_x: transform.scale_x() as f64,
            scale_y: transform.scale_y() as f64,
            anchor_x: transform.anchor_x() as f64,
            anchor_y: transform.anchor_y() as f64,
            ..RenderTransform::default()
        })
        .unwrap_or_default();

    RenderTransform {
        x: overrides
            .and_then(|values| values.scalar("positionX"))
            .unwrap_or(base.x),
        y: overrides
            .and_then(|values| values.scalar("positionY"))
            .unwrap_or(base.y),
        rotation: overrides
            .and_then(|values| values.scalar("rotation"))
            .unwrap_or(base.rotation),
        scale_x: overrides
            .and_then(|values| values.scalar("scaleX"))
            .unwrap_or(base.scale_x),
        scale_y: overrides
            .and_then(|values| values.scalar("scaleY"))
            .unwrap_or(base.scale_y),
        anchor_x: overrides
            .and_then(|values| values.scalar("anchorX"))
            .unwrap_or(base.anchor_x),
        anchor_y: overrides
            .and_then(|values| values.scalar("anchorY"))
            .unwrap_or(base.anchor_y),
        // Track-only: there is no static skew in the schema or the editor.
        skew_x: overrides
            .and_then(|values| values.scalar("skewX"))
            .unwrap_or(0.0),
        skew_y: overrides
            .and_then(|values| values.scalar("skewY"))
            .unwrap_or(0.0),
    }
}

fn shape_fill(
    shape: format::generated::kineto::Shape<'_>,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RenderPaint> {
    let mut fills = all_fills_v2(shape.fills_v2(), opacity, overrides);
    if fills.is_empty() {
        // The v1 single-fill fields, for files written before fills_v2.
        fills.extend(
            fill_v2_paint(shape.fill_v2(), opacity, overrides)
                .or_else(|| fill_color(shape.fill(), opacity)),
        );
    }
    let override_color = overrides.and_then(|values| values.color("fillColor"));
    fills
        .into_iter()
        .map(|fill| override_fill(fill, override_color))
        .collect()
}

fn path_fill(
    path: format::generated::kineto::Path<'_>,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RenderPaint> {
    let mut fills = all_fills_v2(path.fills_v2(), opacity, overrides);
    if fills.is_empty() {
        // The v1 single-fill fields, for files written before fills_v2.
        fills.extend(
            fill_v2_paint(path.fill_v2(), opacity, overrides)
                .or_else(|| fill_color(path.fill(), opacity)),
        );
    }
    let override_color = overrides.and_then(|values| values.color("fillColor"));
    fills
        .into_iter()
        .map(|fill| override_fill(fill, override_color))
        .collect()
}

fn compound_path_fill(
    path: format::generated::kineto::CompoundPath<'_>,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RenderPaint> {
    let mut fills = all_fills_v2(path.fills_v2(), opacity, overrides);
    if fills.is_empty() {
        // The v1 single-fill fields, for files written before fills_v2.
        fills.extend(
            fill_v2_paint(path.fill_v2(), opacity, overrides)
                .or_else(|| fill_color(path.fill(), opacity)),
        );
    }
    let override_color = overrides.and_then(|values| values.color("fillColor"));
    fills
        .into_iter()
        .map(|fill| override_fill(fill, override_color))
        .collect()
}

fn all_fills_v2(
    fills: Option<
        flatbuffers::Vector<
            '_,
            flatbuffers::ForwardsUOffset<format::generated::kineto::FillV2<'_>>,
        >,
    >,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RenderPaint> {
    let Some(fills) = fills else {
        return Vec::new();
    };
    fills
        .iter()
        .filter_map(|fill| fill_v2_paint(Some(fill), opacity, overrides))
        .collect()
}

/// Reads a `FillV2` union, gradients included.
///
/// This used to be `kind_as_solid_fill()?`, so a gradient node returned `None`
/// and drew with no fill at all — the single biggest "it looks wrong" for a
/// designed document (issue #111 parity audit §3).
fn fill_v2_paint(
    fill: Option<format::generated::kineto::FillV2<'_>>,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Option<RenderPaint> {
    let fill = fill?;

    if let Some(solid) = fill.kind_as_solid_fill() {
        return color_from_kineto(solid.color()?, opacity * solid.opacity() as f64)
            .map(RenderPaint::Solid);
    }

    if let Some(linear) = fill.kind_as_linear_gradient_fill() {
        let stops = gradient_stops(linear.stops(), opacity, overrides);
        if stops.is_empty() {
            return None;
        }
        return Some(RenderPaint::LinearGradient {
            stops,
            from: (linear.p0x() as f64, linear.p0y() as f64),
            to: (linear.p1x() as f64, linear.p1y() as f64),
            spread: spread_from_kineto(linear.spread()),
        });
    }

    if let Some(radial) = fill.kind_as_radial_gradient_fill() {
        let stops = gradient_stops(radial.stops(), opacity, overrides);
        if stops.is_empty() {
            return None;
        }
        return Some(RenderPaint::RadialGradient {
            stops,
            center: (radial.cx() as f64, radial.cy() as f64),
            focal: (radial.fx() as f64, radial.fy() as f64),
            radius: radial.r() as f64,
            spread: spread_from_kineto(radial.spread()),
        });
    }

    None
}

/// Reads a gradient's stops, letting the animation move them.
///
/// `gradientStopColor`, `gradientStopOpacity` and `gradientStopOffset` used to
/// export as `FillColor`/`Opacity` — the "closest analogue" — so animating a
/// stop replaced the node's whole fill or faded the node (issue #111). They
/// have kinds of their own now, and drive every stop of the gradient
/// together: the schema keys an override by node, not by stop index, so
/// per-stop animation is still out of reach and is recorded as such.
fn gradient_stops(
    stops: Option<
        flatbuffers::Vector<
            '_,
            flatbuffers::ForwardsUOffset<format::generated::kineto::GradientStop<'_>>,
        >,
    >,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Vec<RenderGradientStop> {
    let Some(stops) = stops else {
        return Vec::new();
    };
    let colour_override = overrides.and_then(|values| values.color("gradientStopColor"));
    let opacity_override = overrides.and_then(|values| values.scalar("gradientStopOpacity"));
    let offset_override = overrides.and_then(|values| values.scalar("gradientStopOffset"));

    stops
        .iter()
        .filter_map(|stop| {
            let alpha = opacity * opacity_override.unwrap_or(stop.opacity() as f64);
            let colour = color_from_kineto(stop.color()?, alpha)?;
            Some(RenderGradientStop {
                // The offset track shifts every stop by the same amount rather
                // than snapping them all together, which would collapse the
                // gradient to one colour.
                offset: (stop.offset() as f64 + offset_override.unwrap_or(0.0)).clamp(0.0, 1.0),
                color: override_color(colour, colour_override),
            })
        })
        .collect()
}

fn spread_from_kineto(spread: format::generated::kineto::SpreadMethod) -> RenderSpread {
    match spread {
        format::generated::kineto::SpreadMethod::Reflect => RenderSpread::Reflect,
        format::generated::kineto::SpreadMethod::Repeat => RenderSpread::Repeat,
        // Pad is both the schema default and the sane answer for a value this
        // build does not know.
        _ => RenderSpread::Pad,
    }
}

fn fill_color(
    fill: Option<format::generated::kineto::Fill<'_>>,
    opacity: f64,
) -> Option<RenderPaint> {
    let fill = fill?;
    color_from_kineto(fill.color()?, opacity * fill.opacity() as f64).map(RenderPaint::Solid)
}

fn shape_stroke(
    stroke: Option<format::generated::kineto::Stroke<'_>>,
    opacity: f64,
    overrides: Option<&crate::animation::NodeOverrides>,
) -> Option<RenderStroke> {
    let stroke = stroke?;
    // A stroke still paints one colour: the schema's stroke fill can hold a
    // gradient, but `RenderStroke` has nowhere to put one yet, so a gradient
    // stroke collapses to its first stop rather than vanishing.
    let color = fill_v2_paint(stroke.stroke_fill_v2(), opacity * stroke.opacity() as f64, overrides)
        .map(|paint| paint.approximate_color())
        .or_else(|| color_from_kineto(stroke.color()?, opacity * stroke.opacity() as f64))?;
    let color = override_color(
        color,
        overrides.and_then(|values| values.color("strokeColor")),
    );
    Some(RenderStroke {
        color,
        width: overrides
            .and_then(|values| values.scalar("strokeWidth"))
            .unwrap_or(stroke.width() as f64),
        cap: match stroke.cap() {
            format::generated::kineto::StrokeCap::Round => RenderCap::Round,
            format::generated::kineto::StrokeCap::Square => RenderCap::Square,
            // Butt is the schema default and the right answer for a value this
            // build does not know.
            _ => RenderCap::Butt,
        },
        join: match stroke.join() {
            format::generated::kineto::StrokeJoin::Round => RenderJoin::Round,
            format::generated::kineto::StrokeJoin::Bevel => RenderJoin::Bevel,
            _ => RenderJoin::Miter,
        },
        miter_limit: stroke.miter_limit() as f64,
        dash_array: stroke
            .dash_array()
            .map(|dashes| dashes.iter().map(|d| d as f64).collect())
            .unwrap_or_default(),
        dash_offset: stroke.dash_offset() as f64,
        align: match stroke.align() {
            format::generated::kineto::StrokeAlign::Inside => RenderStrokeAlign::Inside,
            format::generated::kineto::StrokeAlign::Outside => RenderStrokeAlign::Outside,
            // Center is the schema default and the only safe answer for a
            // value this build does not know.
            _ => RenderStrokeAlign::Center,
        },
        trim_start: overrides
            .and_then(|values| values.scalar("strokeTrimStart"))
            .unwrap_or(stroke.trim_start() as f64),
        trim_end: overrides
            .and_then(|values| values.scalar("strokeTrimEnd"))
            .unwrap_or(stroke.trim_end() as f64),
        trim_offset: overrides
            .and_then(|values| values.scalar("strokeTrimOffset"))
            .unwrap_or(stroke.trim_offset() as f64),
    })
}

fn color_from_kineto(color: &format::Color, opacity: f64) -> Option<RenderColor> {
    let alpha = (color.a() as f64 * opacity.clamp(0.0, 1.0)).round() as u8;
    Some(RenderColor {
        r: color.r(),
        g: color.g(),
        b: color.b(),
        a: alpha,
    })
}

/// Applies a `fillColor` animation track to a paint.
///
/// A track only replaces a *solid* fill. Animating one colour over a gradient
/// would have to mean recolouring every stop, which is the editor's separate
/// `gradientStopColor` property — and that one has no runtime representation
/// and is reported as such by the export pre-flight. Silently flattening the
/// gradient to a solid here would be the same class of mistake this issue
/// exists to remove.
fn override_fill(base: RenderPaint, color: Option<u32>) -> RenderPaint {
    match base {
        RenderPaint::Solid(solid) => RenderPaint::Solid(override_color(solid, color)),
        gradient => gradient,
    }
}

fn override_color(base: RenderColor, color: Option<u32>) -> RenderColor {
    let Some(color) = color else {
        return base;
    };
    let [a, r, g, b] = color.to_be_bytes();
    let effective_opacity = base.a as f64 / 255.0;
    RenderColor {
        r,
        g,
        b,
        a: (a as f64 * effective_opacity).round() as u8,
    }
}

impl RenderPathPoint {
    /// Public so the constraint solver can measure a path's curve bounds
    /// with the same decomposition the renderer draws with.
    pub fn from_runtime(point: RuntimePathPoint) -> Self {
        Self {
            anchor_x: point.anchor.x,
            anchor_y: point.anchor.y,
            in_handle_x: point.in_handle.x,
            in_handle_y: point.in_handle.y,
            out_handle_x: point.out_handle.x,
            out_handle_y: point.out_handle.y,
        }
    }
}

#[cfg(feature = "vello-render")]
pub fn build_vello_scene(render_scene: &RenderScene) -> vello::Scene {
    build_vello_scene_fitted(render_scene, None)
}

/// Builds the vello scene, fitting the document into `surface` when one is
/// given.
///
/// `None` draws 1:1 in document units, which is what every caller got before
/// and what the unit tests want. A surface fits the document into it with
/// [`fit_transform`].
#[cfg(feature = "vello-render")]
pub fn build_vello_scene_fitted(
    render_scene: &RenderScene,
    surface: Option<(f64, f64)>,
) -> vello::Scene {
    let mut scene = vello::Scene::new();
    let fit = match surface {
        Some(surface) => fit_transform(render_scene.canvas, surface),
        None => IDENTITY,
    };
    // The camera sits inside the fit: it moves the document within its own
    // canvas, and the fit places that canvas on the drawable.
    let fit = crate::hierarchy::multiply(fit, render_scene.camera);
    let mut limits = LayerLimits::new(render_scene, surface, fit);
    draw_commands(
        &mut scene,
        &mut limits,
        &render_scene.commands,
        &render_scene.masks,
        fit,
        0,
    );
    scene
}

/// Mask artwork can itself contain masked groups; this bounds the recursion
/// for a hand-written file that would otherwise nest without end.
#[cfg(feature = "vello-render")]
const MAX_MASK_DEPTH: usize = 16;

/// How [`draw_commands`] opened a layer, and so how it has to close it.
#[cfg(feature = "vello-render")]
enum OpenLayer {
    Composite,
    Mask { mask: usize, clip: vello::kurbo::Rect },
    /// No room for a composite layer: the opacity went into each command.
    Faded,
    /// No room for a soft mask: the content is cut along the mask's outline.
    Outline,
}

/// The device bounds of what each layer in `ops` holds, in push order.
#[cfg(feature = "vello-render")]
fn layer_bounds(ops: &[LayerOp<'_>], fit: Affine) -> Vec<vello::kurbo::Rect> {
    let mut bounds: Vec<Option<vello::kurbo::Rect>> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for op in ops {
        match op {
            LayerOp::Push(_) => {
                open.push(bounds.len());
                bounds.push(None);
            }
            LayerOp::Draw(command) if !open.is_empty() => {
                let drawn = command_bounds(command, fit);
                for index in &open {
                    let held = &mut bounds[*index];
                    *held = Some(held.map_or(drawn, |held| held.union(drawn)));
                }
            }
            LayerOp::Draw(_) => {}
            LayerOp::Pop(_) => {
                open.pop();
            }
        }
    }
    bounds.into_iter().map(Option::unwrap_or_default).collect()
}

/// The outlines of a mask's artwork as one path in device space, for cutting
/// along it. Text has no assembled outline here and contributes its box.
#[cfg(feature = "vello-render")]
fn mask_outline(mask: &RenderMask, fit: Affine) -> vello::kurbo::BezPath {
    use vello::kurbo::Shape as _;

    let mut outline = vello::kurbo::BezPath::new();
    for command in &mask.commands {
        let transform = command_transform(command, fit);
        let path = match command.shape {
            RenderShape::Text { .. } => body_bounds(command, transform).to_path(0.1),
            _ => transform * shape_path(&command.shape),
        };
        outline.extend(path);
    }
    outline
}

/// Walks `commands` with [`layer_ops`], opening and closing group layers.
///
/// Every layer is clipped to what it holds, and one that [`LayerLimits`] has
/// no room for is drawn a cheaper way: a composite fades its commands one by
/// one, a mask cuts along its outline. Close to right beats the empty frame
/// vello would produce.
#[cfg(feature = "vello-render")]
fn draw_commands(
    scene: &mut vello::Scene,
    limits: &mut LayerLimits,
    commands: &[RenderCommand],
    masks: &[RenderMask],
    fit: Affine,
    depth: usize,
) {
    use vello::kurbo::Affine as KAffine;
    use vello::peniko::{BlendMode, Compose, Fill, Mix};

    let ops = layer_ops(commands);
    let mut bounds = layer_bounds(&ops, fit).into_iter();
    // What is open, with the fade that applied outside it.
    let mut open: Vec<(OpenLayer, f64)> = Vec::new();
    // Opacity of refused composite layers, still to be applied.
    let mut fade = 1.0;

    for op in ops {
        match op {
            LayerOp::Draw(command) if fade < 1.0 => {
                draw_command(scene, limits, &faded(command, fade), fit)
            }
            LayerOp::Draw(command) => draw_command(scene, limits, command, fit),
            LayerOp::Push(layer) => {
                let clip = limits.clip(bounds.next().unwrap_or_default());
                let outside = fade;
                let opened = match layer.kind {
                    RenderLayerKind::Composite {
                        opacity,
                        blend_mode,
                    } => {
                        if limits.open(clip, 1) {
                            scene.push_layer(
                                Fill::NonZero,
                                BlendMode::new(vello_mix(blend_mode), Compose::SrcOver),
                                (opacity * fade) as f32,
                                KAffine::IDENTITY,
                                &clip,
                            );
                            fade = 1.0;
                            OpenLayer::Composite
                        } else {
                            fade *= opacity;
                            OpenLayer::Faded
                        }
                    }
                    // The content is isolated so the mask, drawn when the
                    // layer closes, multiplies only the content and not the
                    // backdrop. The second level is that mask.
                    RenderLayerKind::Mask { mask } => {
                        if limits.open(clip, 2) {
                            scene.push_layer(
                                Fill::NonZero,
                                Mix::Normal,
                                fade as f32,
                                KAffine::IDENTITY,
                                &clip,
                            );
                            limits.close(1);
                            fade = 1.0;
                            OpenLayer::Mask { mask, clip }
                        } else {
                            let outline = masks
                                .get(mask)
                                .map(|mask| mask_outline(mask, fit))
                                .unwrap_or_default();
                            scene.push_clip_layer(Fill::NonZero, KAffine::IDENTITY, &outline);
                            OpenLayer::Outline
                        }
                    }
                };
                open.push((opened, outside));
            }
            LayerOp::Pop(_) => {
                let Some((opened, outside)) = open.pop() else {
                    continue;
                };
                fade = outside;
                match opened {
                    OpenLayer::Faded => {}
                    OpenLayer::Outline => scene.pop_layer(),
                    OpenLayer::Composite => {
                        scene.pop_layer();
                        limits.close(1);
                    }
                    OpenLayer::Mask { mask, clip } => {
                        // destination-in: the content keeps the mask's alpha.
                        scene.push_layer(
                            Fill::NonZero,
                            BlendMode::new(Mix::Normal, Compose::DestIn),
                            1.0,
                            KAffine::IDENTITY,
                            &clip,
                        );
                        // Reserved when the content layer opened.
                        limits.open(vello::kurbo::Rect::ZERO, 1);
                        if let Some(mask) = masks.get(mask) {
                            if depth < MAX_MASK_DEPTH {
                                draw_commands(
                                    scene,
                                    limits,
                                    &mask.commands,
                                    masks,
                                    fit,
                                    depth + 1,
                                );
                            }
                        }
                        scene.pop_layer();
                        scene.pop_layer();
                        limits.close(2);
                    }
                }
            }
        }
    }
}

/// `command` with everything it paints multiplied by `opacity`.
#[cfg(feature = "vello-render")]
fn faded(command: &RenderCommand, opacity: f64) -> RenderCommand {
    let fade = |alpha: &mut u8| *alpha = (*alpha as f64 * opacity).round() as u8;
    let mut command = command.clone();
    for fill in &mut command.fills {
        match fill {
            RenderPaint::Solid(color) => fade(&mut color.a),
            RenderPaint::LinearGradient { stops, .. }
            | RenderPaint::RadialGradient { stops, .. } => {
                stops.iter_mut().for_each(|stop| fade(&mut stop.color.a))
            }
        }
    }
    if let Some(stroke) = &mut command.stroke {
        fade(&mut stroke.color.a);
    }
    for shadow in command.shadows.iter_mut().chain(&mut command.inner_shadows) {
        fade(&mut shadow.color.a);
    }
    if let RenderShape::Image { alpha, .. } = &mut command.shape {
        *alpha *= opacity;
    }
    command
}

#[cfg(feature = "vello-render")]
fn draw_command(
    scene: &mut vello::Scene,
    limits: &mut LayerLimits,
    command: &RenderCommand,
    fit: Affine,
) {
    use vello::kurbo::Shape as _;
    use vello::peniko::Fill;

    // A non-Normal blend needs its own layer: vello composites a layer against
    // the backdrop, where a bare fill just paints over it.
    // With no room for one the node paints as Normal.
    let blended = command.blend_mode != RenderBlendMode::Normal && {
        let clip = limits.clip(command_bounds(command, fit));
        let opened = limits.open(clip, 1);
        if opened {
            scene.push_layer(
                Fill::NonZero,
                vello_mix(command.blend_mode),
                1.0,
                vello::kurbo::Affine::IDENTITY,
                &clip,
            );
        }
        opened
    };

    let transform = command_transform(command, fit);

    // Shadows go down before the shape, so the shape sits on top of them.
    //
    // Drawn as a blurred rounded rect over the shape's bounds rather than the
    // shape's own outline. That is not a shortcut: it is what the editor does
    // (`frame_renderer.dart:653-655` blurs `bounds.inflate(blur)`), and the
    // two renderers agreeing matters more here than either being prettier.
    if !command.shadows.is_empty() {
        let bounds = shape_path(&command.shape).bounding_box();
        for shadow in &command.shadows {
            let spread = shadow.spread;
            scene.draw_blurred_rounded_rect(
                transform
                    * vello::kurbo::Affine::translate((shadow.offset_x, shadow.offset_y)),
                bounds.inflate(spread, spread),
                vello_color(shadow.color),
                0.0,
                shadow.blur / 2.0,
            );
        }
    }

    match command.blur {
        Some(amount) if amount > 0.0 => {
            draw_blurred_body(scene, limits, command, transform, amount / 2.0)
        }
        _ => draw_body(scene, limits, command, transform),
    }

    if blended {
        scene.pop_layer();
        limits.close(1);
    }
}

/// The node's own paint, blurred with a gaussian of `sigma` in node space.
///
/// The editor blurs through `saveLayer` with `ImageFilter.blur`
/// (`frame_renderer.dart:890-898`); vello 0.9 has no image filters. Two
/// approximations, the closer one first:
///
/// - A rectangle or circle with one solid fill and nothing else is drawn
///   with vello's analytic blurred rounded rect — the same gaussian, up to
///   vello's erf approximation.
/// - Anything else is drawn as a weighted sum of offset copies
///   ([`blur_kernel`]), summed with `Compose::Plus` in an isolated layer: a
///   sampled gaussian. At small radii it matches; at large radii the copies
///   are half a sigma apart and a hard edge shows faint steps, and vello
///   accumulates each copy in 8 bits, so the faint outer tail (≈5% of the
///   weight) is dimmer than the editor's. A frame whose blurs together ask
///   for more than vello can hold draws fewer copies ([`LayerLimits`]).
#[cfg(feature = "vello-render")]
fn draw_blurred_body(
    scene: &mut vello::Scene,
    limits: &mut LayerLimits,
    command: &RenderCommand,
    transform: vello::kurbo::Affine,
    sigma: f64,
) {
    use vello::kurbo::Affine as KAffine;
    use vello::peniko::{BlendMode, Compose, Fill, Mix};

    let device_scale = scale_of(transform);
    if blur_kernel(sigma, device_scale).len() <= 1 {
        draw_body(scene, limits, command, transform);
        return;
    }

    if let Some((rect, radius, color)) = analytic_blur_shape(command) {
        scene.draw_blurred_rounded_rect(transform, rect, vello_color(color), radius, sigma);
        return;
    }

    let kernel = limits.samples(sigma, device_scale);
    let body = body_bounds(command, transform);
    let reach = 2.5 * sigma;
    let blurred = limits.clip(blur_bounds(command, transform, reach));
    if kernel.len() <= 1 || !limits.open(blurred, 2) {
        draw_body(scene, limits, command, transform);
        return;
    }

    scene.push_layer(Fill::NonZero, Mix::Normal, 1.0, KAffine::IDENTITY, &blurred);
    for (dx, dy, weight) in kernel {
        let copy = transform * KAffine::translate((dx, dy));
        scene.push_layer(
            Fill::NonZero,
            BlendMode::new(Mix::Normal, Compose::Plus),
            weight as f32,
            KAffine::IDENTITY,
            &limits.clip(body + (copy.translation() - transform.translation())),
        );
        draw_body(scene, limits, command, copy);
        scene.pop_layer();
    }
    scene.pop_layer();
    limits.close(2);
}

/// The rectangle, corner radius and colour of a command vello can blur
/// analytically: a rectangle or a circle with one solid fill, no stroke and
/// no inner shadow.
#[cfg(feature = "vello-render")]
fn analytic_blur_shape(command: &RenderCommand) -> Option<(vello::kurbo::Rect, f64, RenderColor)> {
    use vello::kurbo::Rect;

    if command.stroke.is_some() || !command.inner_shadows.is_empty() || command.fills.len() != 1 {
        return None;
    }
    let RenderPaint::Solid(color) = command.fills[0] else {
        return None;
    };
    match command.shape {
        RenderShape::Rectangle {
            width,
            height,
            corner_radius,
        } => {
            let rect = Rect::new(0.0, 0.0, width, height).abs();
            let radius = corner_radius.min(rect.width().min(rect.height()) / 2.0).max(0.0);
            Some((rect, radius, color))
        }
        RenderShape::Ellipse { width, height } if (width - height).abs() <= 1e-9 => {
            let rect = Rect::new(0.0, 0.0, width, height).abs();
            Some((rect, rect.width() / 2.0, color))
        }
        _ => None,
    }
}

/// Fills, inner shadows and stroke: everything a node paints of its own.
#[cfg(feature = "vello-render")]
fn draw_body(
    scene: &mut vello::Scene,
    limits: &mut LayerLimits,
    command: &RenderCommand,
    transform: vello::kurbo::Affine,
) {
    use vello::kurbo::{Ellipse, Rect, Shape as _};
    use vello::peniko::Fill;

    match &command.shape {
        RenderShape::Rectangle {
            width,
            height,
            corner_radius,
        } => {
            let rect = Rect::new(0.0, 0.0, *width, *height);
            // A radius cannot exceed half the shorter side, or the corners
            // cross over each other.
            let radius = corner_radius.min(width.min(*height) / 2.0).max(0.0);
            // `Shape` is not dyn-compatible, so the rounded and square cases
            // are drawn on their own paths rather than through one box.
            if radius > 0.0 {
                let rounded = rect.to_rounded_rect(radius);
                for fill in &command.fills {
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        &vello_brush(fill, rounded.bounding_box()),
                        None,
                        &rounded,
                    );
                }
            } else {
                for fill in &command.fills {
                    scene.fill(
                        Fill::NonZero,
                        transform,
                        &vello_brush(fill, rect.bounding_box()),
                        None,
                        &rect,
                    );
                }
            }
        }
        RenderShape::Ellipse { width, height } => {
            let ellipse = Ellipse::from_rect(Rect::new(0.0, 0.0, *width, *height));
            for fill in &command.fills {
                scene.fill(
                    Fill::NonZero,
                    transform,
                    &vello_brush(fill, ellipse.bounding_box()),
                    None,
                    &ellipse,
                );
            }
        }
        RenderShape::Text {
            font_data,
            font_size,
            glyphs,
        } => {
            let brush = command
                .fills
                .first()
                .map(|paint| vello_brush(paint, vello::kurbo::Rect::ZERO))
                .unwrap_or_else(|| {
                    vello::peniko::Brush::Solid(vello::peniko::Color::WHITE)
                });
            let font = vello::peniko::FontData::new(
                font_data.blob(),
                0,
            );
            if glyphs.iter().all(|glyph| glyph.rotation == 0.0) {
                scene
                    .draw_glyphs(&font)
                    .font_size(*font_size as f32)
                    .transform(transform)
                    .brush(&brush)
                    .draw(
                        Fill::NonZero,
                        glyphs.iter().map(|glyph| vello::Glyph {
                            id: glyph.id,
                            x: glyph.x as f32,
                            y: glyph.y as f32,
                        }),
                    );
            } else {
                // Text on a path: every glyph turned to its own tangent.
                for glyph in glyphs {
                    let placed = transform
                        * vello::kurbo::Affine::translate((glyph.x, glyph.y))
                        * vello::kurbo::Affine::rotate(glyph.rotation);
                    scene
                        .draw_glyphs(&font)
                        .font_size(*font_size as f32)
                        .transform(placed)
                        .brush(&brush)
                        .draw(
                            Fill::NonZero,
                            std::iter::once(vello::Glyph {
                                id: glyph.id,
                                x: 0.0,
                                y: 0.0,
                            }),
                        );
                }
            }
        }
        RenderShape::Image {
            width,
            height,
            rgba,
            alpha,
            pixel_width,
            pixel_height,
        } => {
            if let Some(image) = vello_image(rgba, *alpha, *pixel_width, *pixel_height) {
                // The brush samples in its own pixel space, so the scale that
                // fits it into the node's `0..width x 0..height` box rides on
                // the brush transform rather than the scene transform.
                let scale = vello::kurbo::Affine::scale_non_uniform(
                    width / (*pixel_width).max(1) as f64,
                    height / (*pixel_height).max(1) as f64,
                );
                scene.draw_image(image.as_ref(), transform * scale);
            }
        }
        RenderShape::Path { contours, even_odd } => {
            let path = vello_path(contours);
            // The authored rule, not a fixed one: an even-odd compound path
            // is how a hole is drawn, and filling it non-zero fills the hole.
            let rule = if *even_odd {
                Fill::EvenOdd
            } else {
                Fill::NonZero
            };
            // A degenerate outline with nothing to stroke draws nothing.
            if path.area() != 0.0 || command.stroke.is_some() {
                for fill in &command.fills {
                    scene.fill(
                        rule,
                        transform,
                        &vello_brush(fill, path.bounding_box()),
                        None,
                        &path,
                    );
                }
            }
        }
    }

    for shadow in &command.inner_shadows {
        draw_inner_shadow(scene, limits, command, shadow, transform);
    }

    if let Some(stroke) = &command.stroke {
        stroke_aligned(scene, stroke, transform, &shape_path(&command.shape));
    }
}

/// An inset shadow: the shadow colour inside the shape, minus a blurred copy
/// of the shape moved by the offset and shrunk by the spread — so the colour
/// gathers along the edges the offset points away from, the CSS
/// `inset box-shadow` construction.
///
/// The blurred copy is vello's analytic blurred rounded rect: exact for a
/// rectangle (with its corner radius) and a circle. An ellipse uses a
/// stadium, and a path, image or text uses its bounding box, as the outer
/// shadow already does; the result is clipped to the real outline, so the
/// shadow always stays inside the shape.
///
/// The editor does not draw inset shadows as inset: `_paintEffects` ignores
/// the flag and paints every shadow behind the shape. The runtime draws the
/// authored intent instead.
#[cfg(feature = "vello-render")]
fn draw_inner_shadow(
    scene: &mut vello::Scene,
    limits: &mut LayerLimits,
    command: &RenderCommand,
    shadow: &RenderShadow,
    transform: vello::kurbo::Affine,
) {
    use vello::kurbo::{Affine as KAffine, Rect, Shape as _};
    use vello::peniko::{BlendMode, Color, Compose, Fill, Mix};

    let outline = shape_path(&command.shape);
    let bounds = outline.bounding_box();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return;
    }
    let (rect, radius) = match command.shape {
        RenderShape::Rectangle {
            width,
            height,
            corner_radius,
        } => {
            let rect = Rect::new(0.0, 0.0, width, height).abs();
            (rect, corner_radius.min(rect.width().min(rect.height()) / 2.0).max(0.0))
        }
        RenderShape::Ellipse { width, height } => {
            let rect = Rect::new(0.0, 0.0, width, height).abs();
            (rect, rect.width().min(rect.height()) / 2.0)
        }
        _ => (bounds, 0.0),
    };
    let rule = match command.shape {
        RenderShape::Path { even_odd: true, .. } => Fill::EvenOdd,
        _ => Fill::NonZero,
    };
    let spread = shadow.spread;
    let hole = {
        let inset = rect.inflate(-spread, -spread);
        if inset.width() <= 0.0 || inset.height() <= 0.0 {
            Rect::from_center_size(rect.center(), (0.0, 0.0))
        } else {
            inset
        }
    };
    let sigma = (shadow.blur / 2.0).max(1e-3);
    let pad = 3.0 * sigma + shadow.offset_x.abs() + shadow.offset_y.abs() + spread.abs() + 1.0;

    // An isolated layer, not a plain clip: the hole below erases only what
    // this layer holds.
    let clip = limits.clip(transform.transform_rect_bbox(bounds));
    if !limits.open(clip, 2) {
        return;
    }
    scene.push_layer(rule, Mix::Normal, 1.0, transform, &outline);
    scene.fill(
        Fill::NonZero,
        transform,
        vello_color(shadow.color),
        None,
        &bounds.inflate(pad, pad),
    );
    scene.push_layer(
        Fill::NonZero,
        BlendMode::new(Mix::Normal, Compose::DestOut),
        1.0,
        KAffine::IDENTITY,
        &clip,
    );
    scene.draw_blurred_rounded_rect(
        transform * KAffine::translate((shadow.offset_x, shadow.offset_y)),
        hole,
        Color::BLACK,
        (radius - spread).max(0.0),
        sigma,
    );
    scene.pop_layer();
    scene.pop_layer();
    limits.close(2);
}

/// Strokes `outline`, on the side the author asked for.
///
/// vello strokes centred on a path, so inside and outside are drawn as a
/// double-width centred stroke clipped to one half. That is how the shape's
/// own outline stays exactly where it is — offsetting the curve instead would
/// move it, and round-join artefacts on tight corners would differ from the
/// editor. `RenderStroke` used to have no alignment at all, so every stroke
/// straddled the outline however it was authored (issue #111).
#[cfg(feature = "vello-render")]
fn stroke_aligned(
    scene: &mut vello::Scene,
    stroke: &RenderStroke,
    transform: vello::kurbo::Affine,
    outline: &vello::kurbo::BezPath,
) {
    use vello::kurbo::Shape as _;
    use vello::peniko::Fill;

    // The trim cuts only the line; the alignment clip below keeps the whole
    // outline, so an inside stroke stays inside wherever it is cut.
    let trimmed = trim_outline(outline, stroke);
    let stroked = trimmed.as_ref().unwrap_or(outline);

    if stroke.align == RenderStrokeAlign::Center {
        scene.stroke(
            &vello_stroke(stroke),
            transform,
            vello_color(stroke.color),
            None,
            stroked,
        );
        return;
    }

    let mut doubled = stroke.clone();
    doubled.width = stroke.width * 2.0;

    let clip = match stroke.align {
        RenderStrokeAlign::Inside => outline.clone(),
        // The complement: a rectangle far larger than the shape, with the
        // shape punched out of it by the even-odd rule.
        RenderStrokeAlign::Outside => {
            let bounds = outline.bounding_box().inflate(
                stroke.width * 2.0 + 1.0,
                stroke.width * 2.0 + 1.0,
            );
            let mut path = bounds.to_path(0.1);
            path.extend(outline.iter());
            path
        }
        RenderStrokeAlign::Center => unreachable!("handled above"),
    };
    let rule = match stroke.align {
        RenderStrokeAlign::Outside => Fill::EvenOdd,
        _ => Fill::NonZero,
    };

    // A plain clip, which takes a blend level only in the tiles on its edge.
    scene.push_clip_layer(rule, transform, &clip);
    scene.stroke(
        &vello_stroke(&doubled),
        transform,
        vello_color(stroke.color),
        None,
        stroked,
    );
    scene.pop_layer();
}

/// Arc-length accuracy for trimming, in user-space units.
#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
const TRIM_ACCURACY: f64 = 1e-3;

/// `outline` cut down to the spans `stroke`'s trim draws (issue #158), each
/// subpath trimmed on its own. `None` when the trim is neutral and the
/// outline should be stroked as it is.
#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
pub fn trim_outline(
    outline: &kurbo::BezPath,
    stroke: &RenderStroke,
) -> Option<kurbo::BezPath> {
    use kurbo::{BezPath, ParamCurveArclen, PathEl, PathSeg};

    if !stroke.is_trimmed() {
        return None;
    }

    // Split into subpaths; `segments()` then yields each one's closing line.
    let mut subpaths: Vec<BezPath> = Vec::new();
    for element in outline.elements() {
        if matches!(element, PathEl::MoveTo(_)) || subpaths.is_empty() {
            subpaths.push(BezPath::new());
        }
        subpaths.last_mut().expect("pushed above").push(*element);
    }

    let mut out = BezPath::new();
    for subpath in &subpaths {
        let closed = matches!(subpath.elements().last(), Some(PathEl::ClosePath));
        let segments: Vec<PathSeg> = subpath.segments().collect();
        let lengths: Vec<f64> = segments
            .iter()
            .map(|segment| segment.arclen(TRIM_ACCURACY))
            .collect();
        let total: f64 = lengths.iter().sum();
        if total <= 0.0 {
            continue;
        }
        let Some(windows) =
            trim_windows(stroke.trim_start, stroke.trim_end, stroke.trim_offset, closed)
        else {
            out.extend(subpath.iter());
            continue;
        };
        for window in windows {
            let from = window.from * total;
            let to = window.to * total;
            append_arc_range(&mut out, &segments, &lengths, from, to.min(total), true);
            if to > total {
                // Through the seam of a closed subpath: one unbroken piece.
                append_arc_range(&mut out, &segments, &lengths, 0.0, to - total, false);
            }
        }
    }
    Some(out)
}

/// Appends the part of `segments` between arc lengths `from` and `to`,
/// starting a new subpath when `start_new`, else continuing the current one.
#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
fn append_arc_range(
    out: &mut kurbo::BezPath,
    segments: &[kurbo::PathSeg],
    lengths: &[f64],
    from: f64,
    to: f64,
    start_new: bool,
) {
    use kurbo::{ParamCurve, ParamCurveArclen, PathSeg};

    let mut needs_move = start_new;
    let mut cursor = 0.0;
    for (segment, &length) in segments.iter().zip(lengths) {
        let (seg_start, seg_end) = (cursor, cursor + length);
        cursor = seg_end;
        let lo = from.max(seg_start);
        let hi = to.min(seg_end);
        if hi <= lo || length <= 0.0 {
            continue;
        }
        let t0 = if lo <= seg_start {
            0.0
        } else {
            segment.inv_arclen(lo - seg_start, TRIM_ACCURACY)
        };
        let t1 = if hi >= seg_end {
            1.0
        } else {
            segment.inv_arclen(hi - seg_start, TRIM_ACCURACY)
        };
        let piece = segment.subsegment(t0..t1);
        if needs_move {
            out.move_to(piece.start());
            needs_move = false;
        }
        match piece {
            PathSeg::Line(line) => out.line_to(line.p1),
            PathSeg::Quad(quad) => out.quad_to(quad.p1, quad.p2),
            PathSeg::Cubic(cubic) => out.curve_to(cubic.p1, cubic.p2, cubic.p3),
        }
    }
}

#[cfg(feature = "vello-render")]
fn vello_mix(mode: RenderBlendMode) -> vello::peniko::Mix {
    use vello::peniko::Mix;
    match mode {
        RenderBlendMode::Normal => Mix::Normal,
        RenderBlendMode::Multiply => Mix::Multiply,
        RenderBlendMode::Screen => Mix::Screen,
        RenderBlendMode::Overlay => Mix::Overlay,
        RenderBlendMode::Darken => Mix::Darken,
        RenderBlendMode::Lighten => Mix::Lighten,
        RenderBlendMode::ColorDodge => Mix::ColorDodge,
        RenderBlendMode::ColorBurn => Mix::ColorBurn,
        RenderBlendMode::HardLight => Mix::HardLight,
        RenderBlendMode::SoftLight => Mix::SoftLight,
        RenderBlendMode::Difference => Mix::Difference,
        RenderBlendMode::Exclusion => Mix::Exclusion,
        RenderBlendMode::Hue => Mix::Hue,
        RenderBlendMode::Saturation => Mix::Saturation,
        RenderBlendMode::Color => Mix::Color,
        RenderBlendMode::Luminosity => Mix::Luminosity,
    }
}

#[cfg(feature = "vello-render")]
pub(super) fn vello_parent(parent: Affine) -> vello::kurbo::Affine {
    vello::kurbo::Affine::new(parent)
}

#[cfg(feature = "vello-render")]
pub(super) fn vello_transform(transform: RenderTransform) -> vello::kurbo::Affine {
    use vello::kurbo::{Affine, Vec2};

    Affine::translate(Vec2::new(transform.x, transform.y))
        * Affine::translate(Vec2::new(transform.anchor_x, transform.anchor_y))
        * Affine::rotate(transform.rotation)
        * Affine::new(skew_affine(transform.skew_x, transform.skew_y))
        * Affine::scale_non_uniform(transform.scale_x, transform.scale_y)
        * Affine::translate(Vec2::new(-transform.anchor_x, -transform.anchor_y))
}

#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
pub(crate) fn vello_path(contours: &[RenderPathContour]) -> kurbo::BezPath {
    use kurbo::BezPath;

    let mut path = BezPath::new();
    for (contour, decomposed) in contours.iter().zip(path_segments(contours)) {
        let Some(first) = contour.points.first() else {
            continue;
        };
        path.move_to((first.anchor_x, first.anchor_y));

        for (index, segment) in decomposed.segments.iter().enumerate() {
            // The closing segment is drawn by `close_path`, which draws a
            // straight line — so only emit it here when it actually curves.
            let is_closing = decomposed.closed && index == decomposed.segments.len() - 1;
            let straight = segment.control1 == segment.start && segment.control2 == segment.end;
            if is_closing && straight {
                continue;
            }
            if straight {
                path.line_to(segment.end);
            } else {
                path.curve_to(segment.control1, segment.control2, segment.end);
            }
        }

        if contour.closed {
            path.close_path();
        }
    }
    path
}

/// Resolves a [`RenderPaint`] against the bounds of the shape it fills.
///
/// [`RenderPaint`] stores gradient geometry normalised to the node's box, the
/// way the editor authors it, so this is where 0..1 becomes user space. The
/// radius scales by the box's longer side and the focal point is honoured,
/// both to match `frame_renderer.dart:748-765` — the runtime and the editor
/// have to agree on the gradient's shape, not merely both draw one.
/// The vello stroke style for a [`RenderStroke`].
///
/// `RenderStroke` was `{color, width}`, so cap, join, mitre limit and dashes
/// were read out of the file and thrown away: every stroke drew butt-capped,
/// mitre-joined and solid however it was authored.
#[cfg(feature = "vello-render")]
fn vello_stroke(stroke: &RenderStroke) -> vello::kurbo::Stroke {
    use vello::kurbo::{Cap, Join, Stroke};

    let style = Stroke::new(stroke.width)
        .with_caps(match stroke.cap {
            RenderCap::Butt => Cap::Butt,
            RenderCap::Round => Cap::Round,
            RenderCap::Square => Cap::Square,
        })
        .with_join(match stroke.join {
            RenderJoin::Miter => Join::Miter,
            RenderJoin::Round => Join::Round,
            RenderJoin::Bevel => Join::Bevel,
        })
        .with_miter_limit(stroke.miter_limit);

    if stroke.dash_array.is_empty() {
        style
    } else {
        style.with_dashes(stroke.dash_offset, stroke.dash_array.iter().copied())
    }
}

/// A [`RenderTransform`] as a plain affine.
///
/// The same composition `vello_transform` builds, without the vello feature —
/// skinning has to work on every backend, and on none at all in tests.
pub(crate) fn render_affine(transform: RenderTransform) -> Affine {
    use crate::hierarchy::multiply;

    let translate = |x: f64, y: f64| -> Affine { [1.0, 0.0, 0.0, 1.0, x, y] };
    let (sin, cos) = transform.rotation.sin_cos();

    let mut affine = translate(transform.x, transform.y);
    affine = multiply(affine, translate(transform.anchor_x, transform.anchor_y));
    affine = multiply(affine, [cos, sin, -sin, cos, 0.0, 0.0]);
    if transform.skew_x != 0.0 || transform.skew_y != 0.0 {
        affine = multiply(affine, skew_affine(transform.skew_x, transform.skew_y));
    }
    affine = multiply(
        affine,
        [transform.scale_x, 0.0, 0.0, transform.scale_y, 0.0, 0.0],
    );
    multiply(
        affine,
        translate(-transform.anchor_x, -transform.anchor_y),
    )
}

/// The node's world matrix and its inverse, for skinning.
///
/// Bone matrices are world-space, so a vertex has to travel out of node space
/// and back. A non-invertible world matrix (a zero scale) returns identity
/// both ways, which deforms in node space rather than dividing by zero.
fn skinning_space(
    parent: Affine,
    transform: RenderTransform,
) -> (crate::bones::Matrix4, crate::bones::Matrix4) {
    let local_to_world = crate::hierarchy::multiply(parent, render_affine(transform));
    match crate::hierarchy::invert(local_to_world) {
        Some(inverse) => (
            matrix4_from_affine(local_to_world),
            matrix4_from_affine(inverse),
        ),
        None => (IDENTITY_MATRIX4, IDENTITY_MATRIX4),
    }
}

/// The shape's outline as a path, in its own local space.
#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
pub(crate) fn shape_path(shape: &RenderShape) -> kurbo::BezPath {
    use kurbo::{Ellipse, Rect, Shape as _};

    match shape {
        RenderShape::Rectangle {
            width,
            height,
            corner_radius,
        } => {
            let rect = Rect::new(0.0, 0.0, *width, *height);
            let radius = corner_radius.min(width.min(*height) / 2.0).max(0.0);
            if radius > 0.0 {
                rect.to_rounded_rect(radius).to_path(0.1)
            } else {
                rect.to_path(0.1)
            }
        }
        RenderShape::Ellipse { width, height } => {
            Ellipse::new((width / 2.0, height / 2.0), (width / 2.0, height / 2.0), 0.0).to_path(0.1)
        }
        RenderShape::Path { contours, .. } => vello_path(contours),
        // A mask made of an image clips to its frame; its alpha is not
        // consulted, which is the same geometric-clip limitation every other
        // mask shape has here.
        RenderShape::Image { width, height, .. } => {
            Rect::new(0.0, 0.0, *width, *height).to_path(0.1)
        }
        // Text has no assembled outline; callers that need one use its box.
        RenderShape::Text { .. } => kurbo::BezPath::new(),
    }
}

/// Wraps decoded pixels in a vello image brush.
#[cfg(feature = "vello-render")]
fn vello_image(
    rgba: &SharedBytes,
    alpha: f64,
    width: u32,
    height: u32,
) -> Option<vello::peniko::ImageBrush> {
    use vello::peniko::{ImageAlphaType, ImageBrush, ImageData, ImageFormat};

    // A truncated buffer would read past the pixels it has, so a short decode
    // draws nothing rather than garbage.
    if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
        return None;
    }
    let image = ImageBrush::new(ImageData {
        data: rgba.blob(),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width,
        height,
    });
    Some(image.with_alpha(alpha.clamp(0.0, 1.0) as f32))
}

#[cfg(feature = "vello-render")]
fn vello_brush(paint: &RenderPaint, bounds: vello::kurbo::Rect) -> vello::peniko::Brush {
    use vello::peniko::{Brush, ColorStop, Extend, Gradient};

    fn extend(spread: RenderSpread) -> Extend {
        match spread {
            RenderSpread::Pad => Extend::Pad,
            RenderSpread::Reflect => Extend::Reflect,
            RenderSpread::Repeat => Extend::Repeat,
        }
    }

    fn color_stops(stops: &[RenderGradientStop]) -> Vec<ColorStop> {
        stops
            .iter()
            .map(|stop| ColorStop {
                offset: stop.offset as f32,
                color: vello_color(stop.color).into(),
            })
            .collect()
    }

    let point = |(x, y): (f64, f64)| {
        vello::kurbo::Point::new(
            bounds.x0 + x * bounds.width(),
            bounds.y0 + y * bounds.height(),
        )
    };

    match paint {
        RenderPaint::Solid(color) => Brush::Solid(vello_color(*color)),
        RenderPaint::LinearGradient {
            stops,
            from,
            to,
            spread,
        } => Brush::Gradient(
            Gradient::new_linear(point(*from), point(*to))
                .with_extend(extend(*spread))
                .with_stops(&color_stops(stops)[..]),
        ),
        RenderPaint::RadialGradient {
            stops,
            center,
            focal,
            radius,
            spread,
        } => {
            let r = (*radius * bounds.width().max(bounds.height())) as f32;
            Brush::Gradient(
                // Focus and centre as a two-point radial: a zero-radius circle
                // at the focus growing to the full circle at the centre, which
                // is how dart:ui's `focal` parameter behaves.
                Gradient::new_two_point_radial(point(*focal), 0.0, point(*center), r)
                    .with_extend(extend(*spread))
                    .with_stops(&color_stops(stops)[..]),
            )
        }
    }
}

#[cfg(feature = "vello-render")]
fn vello_color(color: RenderColor) -> vello::peniko::Color {
    vello::peniko::Color::from_rgba8(color.r, color.g, color.b, color.a)
}

#[cfg(all(test, feature = "vello-render"))]
mod path_tests {
    use super::*;

    /// Issue #111 device QA: paths rendered as spikes fanning out from the
    /// top-left while rectangles came out fine.
    ///
    /// Handles are stored relative to their anchor. Treating them as absolute
    /// control points put every control near the origin — which is exactly
    /// what a spike from the origin is.
    fn point(
        anchor: (f64, f64),
        in_handle: (f64, f64),
        out_handle: (f64, f64),
    ) -> RenderPathPoint {
        RenderPathPoint {
            anchor_x: anchor.0,
            anchor_y: anchor.1,
            in_handle_x: in_handle.0,
            in_handle_y: in_handle.1,
            out_handle_x: out_handle.0,
            out_handle_y: out_handle.1,
        }
    }

    #[test]
    fn a_relative_handle_becomes_an_absolute_control_point() {
        let contour = RenderPathContour {
            points: vec![
                point((100.0, 100.0), (0.0, 0.0), (50.0, 0.0)),
                point((300.0, 100.0), (-50.0, 0.0), (0.0, 0.0)),
            ],
            closed: false,
        };

        let path = vello_path(&[contour]);
        let elements: Vec<_> = path.elements().to_vec();

        assert_eq!(elements.len(), 2, "a move and one curve");
        match elements[1] {
            vello::kurbo::PathEl::CurveTo(c1, c2, end) => {
                // anchor + handle, not the handle on its own.
                assert_eq!((c1.x, c1.y), (150.0, 100.0));
                assert_eq!((c2.x, c2.y), (250.0, 100.0));
                assert_eq!((end.x, end.y), (300.0, 100.0));
            }
            ref other => panic!("expected a curve, got {other:?}"),
        }
    }

    #[test]
    fn a_zero_handle_stays_a_straight_line() {
        let contour = RenderPathContour {
            points: vec![
                point((0.0, 0.0), (0.0, 0.0), (0.0, 0.0)),
                point((100.0, 0.0), (0.0, 0.0), (0.0, 0.0)),
            ],
            closed: false,
        };

        let path = vello_path(&[contour]);
        let elements: Vec<_> = path.elements().to_vec();

        // The old test asked whether an absolute handle sat on its anchor,
        // which is almost never true — so straight segments were curved
        // through the origin.
        assert!(
            matches!(elements[1], vello::kurbo::PathEl::LineTo(_)),
            "a handle of (0,0) means the segment is straight, got {:?}",
            elements[1]
        );
    }
}
