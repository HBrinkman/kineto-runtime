//! The web runtime's Canvas2D backend (runtime parity plan, part A).
//!
//! Draws a [`RenderScene`] the way `render/vello_scene.rs` draws it for the
//! device runtimes, step for step, so a document looks the same on the web as
//! on a phone. Where Canvas2D has no direct equivalent the vello construction
//! is rebuilt from what it does have:
//!
//! - group layers ([`layer_ops`]) and blended commands draw into an offscreen
//!   canvas the size of the surface, composited back with `globalAlpha` and
//!   `globalCompositeOperation`; a mask layer is multiplied by the mask's
//!   artwork with `destination-in`, as vello's `Compose::DestIn`;
//! - drop and inset shadows are the shadow of a shape drawn off-canvas
//!   (`shadowOffsetX` brings it back), so the gaussian is the browser's own;
//! - blur is `filter = "blur()"` where the context has a `filter`, else the
//!   same sampled gaussian of offset copies vello uses ([`blur_kernel`]);
//! - repeat and reflect gradients, which Canvas2D lacks, are unrolled into
//!   one padded gradient long enough to cover the shape;
//! - outlines (rounded rects, ellipses, trimmed strokes) come from the same
//!   kurbo helpers the vello backend uses, so both stroke the same curve.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use kurbo::{Affine as KAffine, BezPath, PathEl, Point, Rect, RoundedRect, Shape as _, Vec2};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{
    CanvasGradient, CanvasRenderingContext2d as Ctx, CanvasWindingRule, Document,
    HtmlCanvasElement, ImageData, Path2d,
};

use crate::hierarchy::{multiply, Affine};
use crate::render::vello_scene::{render_affine, shape_path, RenderGlyph};
use crate::render::{
    blur_kernel, layer_ops, trim_outline, LayerOp, RenderBlendMode, RenderCap, RenderColor,
    RenderCommand, RenderGradientStop, RenderJoin, RenderLayerKind, RenderMask,
    RenderPaint, RenderScene, RenderShadow, RenderShape, RenderSpread, RenderStroke,
    RenderStrokeAlign,
};

/// Mask artwork can contain masked groups; bounds the recursion, as vello's
/// `MAX_MASK_DEPTH` does.
const MAX_MASK_DEPTH: usize = 16;
/// A repeat/reflect gradient that would need more periods than this to cover
/// its shape pads instead.
const MAX_GRADIENT_PERIODS: f64 = 256.0;
/// Offscreen canvases kept between frames.
const MAX_POOLED_LAYERS: usize = 8;

/// What a player keeps between frames: glyph outlines, decoded images and
/// offscreen layer canvases. The render scene is rebuilt every frame, so
/// without this every frame would re-parse the font and re-upload every
/// bitmap.
#[derive(Default)]
pub struct CanvasCache {
    /// Glyph outlines in font units (y up), per font and glyph id.
    glyphs: HashMap<(u64, u32), Rc<BezPath>>,
    units_per_em: HashMap<u64, f64>,
    /// One straight-alpha canvas per image node.
    images: HashMap<String, CachedImage>,
    pool: Vec<Target>,
    /// Whether the context has `filter` (Safari's does not).
    filter_supported: Option<bool>,
    /// Test hook: draw blurs with the sampled kernel even where `filter`
    /// exists.
    pub force_blur_fallback: bool,
}

struct CachedImage {
    key: u64,
    canvas: HtmlCanvasElement,
}

struct Target {
    canvas: HtmlCanvasElement,
    ctx: Ctx,
}

/// Clears `canvas` and draws `scene` into it through `base` (document space
/// to canvas pixels).
pub fn render(
    canvas: &HtmlCanvasElement,
    scene: &RenderScene,
    base: Affine,
    cache: &mut CanvasCache,
) -> Result<(), String> {
    let ctx = context_of(canvas)?;
    let document = canvas
        .owner_document()
        .ok_or_else(|| "canvas has no document".to_owned())?;
    let width = canvas.width();
    let height = canvas.height();

    if cache.filter_supported.is_none() {
        cache.filter_supported =
            Some(js_sys::Reflect::has(&ctx, &JsValue::from_str("filter")).unwrap_or(false));
    }

    reset_state(&ctx);
    ctx.clear_rect(0.0, 0.0, width as f64, height as f64);
    // The artboard background (issue #233): the whole canvas, letterbox
    // included. Canvas2D takes straight alpha and premultiplies itself.
    if let Some([r, g, b, a]) = scene.background {
        ctx.set_fill_style_str(&css_color(RenderColor { r, g, b, a }));
        ctx.fill_rect(0.0, 0.0, width as f64, height as f64);
    }

    let mut renderer = Renderer {
        document,
        cache,
        stack: vec![Target {
            canvas: canvas.clone(),
            ctx,
        }],
        width,
        height,
        base,
        seen_images: HashSet::new(),
    };
    let result = renderer.draw_commands(&scene.commands, &scene.masks, 0);
    // Balanced on success; on an error, hand any open layer back.
    while renderer.stack.len() > 1 {
        let target = renderer.stack.pop().expect("longer than one");
        renderer.release(target);
    }
    let seen = std::mem::take(&mut renderer.seen_images);
    renderer.cache.images.retain(|id, _| seen.contains(id));
    reset_state(&renderer.stack[0].ctx);
    result
}

fn context_of(canvas: &HtmlCanvasElement) -> Result<Ctx, String> {
    canvas
        .get_context("2d")
        .map_err(|_| "unable to get 2d context".to_owned())?
        .ok_or_else(|| "2d context unavailable".to_owned())?
        .dyn_into::<Ctx>()
        .map_err(|_| "context is not CanvasRenderingContext2D".to_owned())
}

fn reset_state(ctx: &Ctx) {
    let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    ctx.set_global_alpha(1.0);
    let _ = ctx.set_global_composite_operation("source-over");
    ctx.set_shadow_color("rgba(0,0,0,0)");
    ctx.set_shadow_blur(0.0);
    ctx.set_shadow_offset_x(0.0);
    ctx.set_shadow_offset_y(0.0);
}

struct Renderer<'a> {
    document: Document,
    cache: &'a mut CanvasCache,
    /// The surface at the bottom, then every open offscreen layer.
    stack: Vec<Target>,
    width: u32,
    height: u32,
    base: Affine,
    seen_images: HashSet<String>,
}

impl Renderer<'_> {
    fn ctx(&self) -> Ctx {
        self.stack.last().expect("the surface is always there").ctx.clone()
    }

    /// A cleared offscreen canvas the size of the surface.
    fn acquire(&mut self) -> Result<Target, String> {
        let target = match self.cache.pool.pop() {
            Some(target) => target,
            None => {
                let canvas = self
                    .document
                    .create_element("canvas")
                    .map_err(|_| "unable to create an offscreen canvas".to_owned())?
                    .dyn_into::<HtmlCanvasElement>()
                    .map_err(|_| "offscreen element is not a canvas".to_owned())?;
                let ctx = context_of(&canvas)?;
                Target { canvas, ctx }
            }
        };
        if target.canvas.width() != self.width || target.canvas.height() != self.height {
            // Resizing clears the canvas and resets its context state.
            target.canvas.set_width(self.width);
            target.canvas.set_height(self.height);
        } else {
            reset_state(&target.ctx);
            target
                .ctx
                .clear_rect(0.0, 0.0, self.width as f64, self.height as f64);
        }
        if self.cache.filter_supported == Some(true) {
            target.ctx.set_filter("none");
        }
        Ok(target)
    }

    fn release(&mut self, target: Target) {
        if self.cache.pool.len() < MAX_POOLED_LAYERS {
            self.cache.pool.push(target);
        }
    }

    fn push_layer(&mut self) -> Result<(), String> {
        let target = self.acquire()?;
        self.stack.push(target);
        Ok(())
    }

    /// Closes the innermost layer, compositing it onto the one below.
    fn pop_layer(&mut self, opacity: f64, operation: &str) {
        let Some(layer) = self.stack.pop() else {
            return;
        };
        composite(&self.ctx(), &layer.canvas, opacity, operation);
        self.release(layer);
    }

    /// Walks `commands` with [`layer_ops`], as vello's `draw_commands` does.
    fn draw_commands(
        &mut self,
        commands: &[RenderCommand],
        masks: &[RenderMask],
        depth: usize,
    ) -> Result<(), String> {
        for op in layer_ops(commands) {
            match op {
                LayerOp::Draw(command) => self.draw_command(command)?,
                LayerOp::Push(_) => self.push_layer()?,
                LayerOp::Pop(layer) => match layer.kind {
                    RenderLayerKind::Composite {
                        opacity,
                        blend_mode,
                    } => self.pop_layer(opacity, composite_operation(blend_mode)),
                    RenderLayerKind::Mask { mask } => {
                        // The mask artwork in a layer of its own, then the
                        // content keeps only as much as the mask has alpha.
                        self.push_layer()?;
                        if let Some(mask) = masks.get(mask) {
                            if depth < MAX_MASK_DEPTH {
                                self.draw_commands(&mask.commands, masks, depth + 1)?;
                            }
                        }
                        self.pop_layer(1.0, "destination-in");
                        self.pop_layer(1.0, "source-over");
                    }
                },
            }
        }
        Ok(())
    }

    fn draw_command(&mut self, command: &RenderCommand) -> Result<(), String> {
        // `command.clip` is not read: a mask arrives as a mask layer, which
        // masks with the mask's alpha where the clip only cut its outline.
        let m = multiply(multiply(self.base, command.parent), render_affine(command.transform));

        // A non-Normal blend composites the whole node — shadows, fills,
        // stroke — against the backdrop at once, as vello's layer does.
        let blended = command.blend_mode != RenderBlendMode::Normal;
        if blended {
            self.push_layer()?;
        }

        if !command.shadows.is_empty() {
            // Over the shape's bounds, as vello and the editor do.
            let bounds = shape_path(&command.shape).bounding_box();
            for shadow in &command.shadows {
                let rect = bounds.inflate(shadow.spread, shadow.spread)
                    + Vec2::new(shadow.offset_x, shadow.offset_y);
                fill_shadow_of(
                    &self.ctx(),
                    &rect.to_path(0.1),
                    CanvasWindingRule::Nonzero,
                    m,
                    shadow.color,
                    shadow.blur / 2.0,
                );
            }
        }

        match command.blur {
            Some(amount) if amount > 0.0 => self.draw_blurred_body(command, m, amount / 2.0)?,
            _ => self.draw_body(command, m),
        }

        if blended {
            self.pop_layer(1.0, composite_operation(command.blend_mode));
        }
        Ok(())
    }

    /// The node's own paint blurred with a gaussian of `sigma` node units.
    fn draw_blurred_body(
        &mut self,
        command: &RenderCommand,
        m: Affine,
        sigma: f64,
    ) -> Result<(), String> {
        let scale = device_scale(m);
        let kernel = blur_kernel(sigma, scale);
        if kernel.len() <= 1 {
            self.draw_body(command, m);
            return Ok(());
        }

        self.push_layer()?;
        self.draw_body(command, m);
        let body = self.stack.pop().expect("pushed above");

        let use_filter = self.cache.filter_supported == Some(true) && !self.cache.force_blur_fallback;
        if use_filter {
            let ctx = self.ctx();
            ctx.save();
            let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
            ctx.set_filter(&format!("blur({}px)", sigma * scale));
            let _ = ctx.draw_image_with_html_canvas_element(&body.canvas, 0.0, 0.0);
            ctx.restore();
        } else {
            // vello's construction: weighted offset copies summed in an
            // isolated layer.
            self.push_layer()?;
            let ctx = self.ctx();
            let _ = ctx.set_global_composite_operation("lighter");
            for (dx, dy, weight) in kernel {
                ctx.set_global_alpha(weight);
                let _ = ctx.draw_image_with_html_canvas_element(
                    &body.canvas,
                    m[0] * dx + m[2] * dy,
                    m[1] * dx + m[3] * dy,
                );
            }
            self.pop_layer(1.0, "source-over");
        }
        self.release(body);
        Ok(())
    }

    /// Fills, inner shadows and stroke: everything a node paints of its own.
    fn draw_body(&mut self, command: &RenderCommand, m: Affine) {
        let ctx = self.ctx();
        ctx.save();
        set_affine(&ctx, m);
        match &command.shape {
            RenderShape::Rectangle { .. } | RenderShape::Ellipse { .. } | RenderShape::Path { .. } => {
                let outline = shape_path(&command.shape);
                let rule = match command.shape {
                    RenderShape::Path { even_odd: true, .. } => CanvasWindingRule::Evenodd,
                    _ => CanvasWindingRule::Nonzero,
                };
                let degenerate = matches!(command.shape, RenderShape::Path { .. })
                    && outline.area() == 0.0
                    && command.stroke.is_none();
                if !degenerate && !command.fills.is_empty() {
                    let path = path2d(&outline);
                    let bounds = outline.bounding_box();
                    for fill in &command.fills {
                        if set_fill(&ctx, fill, bounds) {
                            ctx.fill_with_path_2d_and_winding(&path, rule);
                        }
                    }
                }
            }
            RenderShape::Text {
                font_data,
                font_size,
                glyphs,
            } => {
                let outline = self.text_outline(font_data, *font_size, glyphs);
                let painted = match command.fills.first() {
                    Some(paint) => set_fill(&ctx, paint, outline.bounding_box()),
                    None => {
                        ctx.set_fill_style_str("#ffffff");
                        true
                    }
                };
                if painted && !outline.is_empty() {
                    ctx.fill_with_path_2d_and_winding(&path2d(&outline), CanvasWindingRule::Nonzero);
                }
            }
            RenderShape::Image {
                width,
                height,
                rgba,
                pixel_width,
                pixel_height,
            } => {
                if let Some(image) =
                    self.image_canvas(&command.node_id, rgba, *pixel_width, *pixel_height)
                {
                    let _ = ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
                        &image, 0.0, 0.0, *width, *height,
                    );
                }
            }
        }
        ctx.restore();

        for shadow in &command.inner_shadows {
            draw_inner_shadow(&ctx, command, shadow, m);
        }
        if let Some(stroke) = &command.stroke {
            draw_stroke(&ctx, stroke, m, &shape_path(&command.shape));
        }
    }

    /// The text's glyphs as one outline in the node's space.
    fn text_outline(&mut self, font_data: &[u8], font_size: f64, glyphs: &[RenderGlyph]) -> BezPath {
        use skrifa::instance::{LocationRef, Size};
        use skrifa::outline::DrawSettings;
        use skrifa::{FontRef, GlyphId, MetadataProvider};

        let mut out = BezPath::new();
        if glyphs.is_empty() {
            return out;
        }
        let key = font_key(font_data);
        let missing: Vec<u32> = glyphs
            .iter()
            .map(|glyph| glyph.id)
            .filter(|id| !self.cache.glyphs.contains_key(&(key, *id)))
            .collect();
        if !self.cache.units_per_em.contains_key(&key) || !missing.is_empty() {
            let Ok(font) = FontRef::new(font_data) else {
                return out;
            };
            let upem = font
                .metrics(Size::unscaled(), LocationRef::default())
                .units_per_em;
            self.cache
                .units_per_em
                .insert(key, f64::from(upem.max(1)));
            let outlines = font.outline_glyphs();
            for id in missing {
                let mut pen = BezPen(BezPath::new());
                if let Some(glyph) = outlines.get(GlyphId::new(id)) {
                    let _ = glyph.draw(
                        DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                        &mut pen,
                    );
                }
                self.cache.glyphs.insert((key, id), Rc::new(pen.0));
            }
        }
        let scale = font_size / self.cache.units_per_em.get(&key).copied().unwrap_or(1000.0);
        for glyph in glyphs {
            let Some(outline) = self.cache.glyphs.get(&(key, glyph.id)) else {
                continue;
            };
            // Font units are y-up; the glyph turns about its own origin.
            let placed = KAffine::translate((glyph.x, glyph.y))
                * KAffine::rotate(glyph.rotation)
                * KAffine::scale_non_uniform(scale, -scale);
            for element in outline.elements() {
                out.push(placed * *element);
            }
        }
        out
    }

    /// The image's straight-alpha canvas, decoded once per node.
    fn image_canvas(
        &mut self,
        node_id: &str,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Option<HtmlCanvasElement> {
        let len = width as usize * height as usize * 4;
        // A truncated buffer draws nothing rather than garbage, as in vello.
        if width == 0 || height == 0 || rgba.len() < len {
            return None;
        }
        self.seen_images.insert(node_id.to_owned());
        let key = sampled_hash(&rgba[..len]) ^ (u64::from(width) << 32 | u64::from(height));
        if let Some(cached) = self.cache.images.get(node_id) {
            if cached.key == key {
                return Some(cached.canvas.clone());
            }
        }
        let canvas = self
            .document
            .create_element("canvas")
            .ok()?
            .dyn_into::<HtmlCanvasElement>()
            .ok()?;
        canvas.set_width(width);
        canvas.set_height(height);
        let ctx = context_of(&canvas).ok()?;
        // ImageData is straight alpha; the scene carries premultiplied.
        let straight = unpremultiply(&rgba[..len]);
        let data = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&straight), width, height)
            .ok()?;
        ctx.put_image_data(&data, 0.0, 0.0).ok()?;
        self.cache.images.insert(
            node_id.to_owned(),
            CachedImage {
                key,
                canvas: canvas.clone(),
            },
        );
        Some(canvas)
    }
}

/// Draws `layer` (surface-sized) onto `ctx` at the identity.
fn composite(ctx: &Ctx, layer: &HtmlCanvasElement, opacity: f64, operation: &str) {
    ctx.save();
    let _ = ctx.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    ctx.set_global_alpha(opacity.clamp(0.0, 1.0));
    let _ = ctx.set_global_composite_operation(operation);
    let _ = ctx.draw_image_with_html_canvas_element(layer, 0.0, 0.0);
    ctx.restore();
}

/// Paints the gaussian shadow of `path` (node space, under `m`) in `color`,
/// with standard deviation `sigma` node units, and nothing of the path
/// itself: the path is drawn off the left of the surface and the shadow
/// offset brings only its shadow back. Shadow offsets and blur are in
/// surface pixels whatever the transform, which is what makes this work.
fn fill_shadow_of(
    ctx: &Ctx,
    path: &BezPath,
    rule: CanvasWindingRule,
    m: Affine,
    color: RenderColor,
    sigma: f64,
) {
    if color.a == 0 {
        return;
    }
    let sigma_px = (sigma * device_scale(m)).max(0.0);
    let device = (KAffine::new(m) * path.clone()).bounding_box();
    if !device.x1.is_finite() {
        return;
    }
    let shift = device.x1.max(0.0) + 3.0 * sigma_px + 16.0;
    ctx.save();
    let _ = ctx.set_transform(m[0], m[1], m[2], m[3], m[4] - shift, m[5]);
    ctx.set_shadow_color(&css_color(color));
    ctx.set_shadow_offset_x(shift);
    ctx.set_shadow_offset_y(0.0);
    // Canvas defines shadowBlur as twice the gaussian's standard deviation.
    ctx.set_shadow_blur(2.0 * sigma_px);
    ctx.set_fill_style_str("#000000");
    ctx.fill_with_path_2d_and_winding(&path2d(path), rule);
    ctx.restore();
}

/// An inset shadow, vello's `draw_inner_shadow`: the shadow colour inside the
/// shape minus a blurred, offset, spread-shrunk copy of it. Drawn as the
/// shadow of a frame (a large rect with that copy punched out): the blur of
/// the frame is exactly one minus the blur of the hole.
fn draw_inner_shadow(ctx: &Ctx, command: &RenderCommand, shadow: &RenderShadow, m: Affine) {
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
        RenderShape::Path { even_odd: true, .. } => CanvasWindingRule::Evenodd,
        _ => CanvasWindingRule::Nonzero,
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

    let mut frame = bounds.inflate(pad, pad).to_path(0.1);
    let hole_path = RoundedRect::from_rect(hole, (radius - spread).max(0.0))
        .to_path(0.1);
    let offset = KAffine::translate((shadow.offset_x, shadow.offset_y));
    for element in hole_path.elements() {
        frame.push(offset * *element);
    }

    ctx.save();
    set_affine(ctx, m);
    ctx.clip_with_path_2d_and_winding(&path2d(&outline), rule);
    fill_shadow_of(ctx, &frame, CanvasWindingRule::Evenodd, m, shadow.color, sigma);
    ctx.restore();
}

/// Strokes `outline` on the side the author asked for, trimmed, with its
/// cap, join, mitre limit and dashes — vello's `stroke_aligned`.
fn draw_stroke(ctx: &Ctx, stroke: &RenderStroke, m: Affine, outline: &BezPath) {
    // A zero lineWidth is ignored by Canvas2D (it keeps the old width); a
    // zero-width stroke draws nothing in vello either.
    if !(stroke.width > 0.0) || outline.is_empty() {
        return;
    }
    let trimmed = trim_outline(outline, stroke);
    let stroked = trimmed.as_ref().unwrap_or(outline);
    if stroked.is_empty() {
        return;
    }

    ctx.save();
    set_affine(ctx, m);
    ctx.set_stroke_style_str(&css_color(stroke.color));
    ctx.set_line_cap(match stroke.cap {
        RenderCap::Butt => "butt",
        RenderCap::Round => "round",
        RenderCap::Square => "square",
    });
    ctx.set_line_join(match stroke.join {
        RenderJoin::Miter => "miter",
        RenderJoin::Round => "round",
        RenderJoin::Bevel => "bevel",
    });
    if stroke.miter_limit > 0.0 {
        ctx.set_miter_limit(stroke.miter_limit);
    }
    if !stroke.dash_array.is_empty() {
        let dashes = js_sys::Array::new();
        for dash in &stroke.dash_array {
            dashes.push(&JsValue::from_f64(dash.max(0.0)));
        }
        let _ = ctx.set_line_dash(&dashes);
        ctx.set_line_dash_offset(stroke.dash_offset);
    }

    let path = path2d(stroked);
    match stroke.align {
        RenderStrokeAlign::Center => {
            ctx.set_line_width(stroke.width);
            ctx.stroke_with_path(&path);
        }
        align => {
            // A double-width centred stroke clipped to one side, so the
            // outline itself never moves.
            let (clip, rule) = match align {
                RenderStrokeAlign::Inside => (outline.clone(), CanvasWindingRule::Nonzero),
                _ => {
                    let grow = stroke.width * 2.0 + 1.0;
                    let mut clip = outline.bounding_box().inflate(grow, grow).to_path(0.1);
                    clip.extend(outline.iter());
                    (clip, CanvasWindingRule::Evenodd)
                }
            };
            ctx.clip_with_path_2d_and_winding(&path2d(&clip), rule);
            ctx.set_line_width(stroke.width * 2.0);
            ctx.stroke_with_path(&path);
        }
    }
    ctx.restore();
}

/// Sets `paint` as the fill style, resolved against `bounds` like
/// `vello_brush`. False when it paints nothing (a degenerate gradient).
fn set_fill(ctx: &Ctx, paint: &RenderPaint, bounds: Rect) -> bool {
    match paint {
        RenderPaint::Solid(color) => {
            ctx.set_fill_style_str(&css_color(*color));
            true
        }
        _ => match gradient(ctx, paint, bounds) {
            Some(gradient) => {
                ctx.set_fill_style_canvas_gradient(&gradient);
                true
            }
            None => false,
        },
    }
}

/// A Canvas2D gradient for a gradient paint. Canvas2D only pads, so repeat
/// and reflect are unrolled: the gradient is stretched over as many periods
/// as reach every corner of `bounds`, with the stops copied (and mirrored
/// for reflect) into each.
fn gradient(ctx: &Ctx, paint: &RenderPaint, bounds: Rect) -> Option<CanvasGradient> {
    let point = |(x, y): (f64, f64)| {
        Point::new(bounds.x0 + x * bounds.width(), bounds.y0 + y * bounds.height())
    };
    let corners = [
        Point::new(bounds.x0, bounds.y0),
        Point::new(bounds.x1, bounds.y0),
        Point::new(bounds.x0, bounds.y1),
        Point::new(bounds.x1, bounds.y1),
    ];
    match paint {
        RenderPaint::Solid(_) => None,
        RenderPaint::LinearGradient {
            stops,
            from,
            to,
            spread,
        } => {
            let p0 = point(*from);
            let p1 = point(*to);
            let d = p1 - p0;
            let len2 = d.hypot2();
            if !(len2 > 1e-12) {
                return None;
            }
            let (mut t0, mut t1) = (0.0, 1.0);
            if *spread != RenderSpread::Pad {
                let along = corners.map(|c| (c - p0).dot(d) / len2);
                let lo = along.iter().copied().fold(f64::INFINITY, f64::min).floor().min(0.0);
                let hi = along.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil().max(1.0);
                if hi - lo <= MAX_GRADIENT_PERIODS {
                    (t0, t1) = (lo, hi);
                }
            }
            let a = p0 + d * t0;
            let b = p0 + d * t1;
            let gradient = ctx.create_linear_gradient(a.x, a.y, b.x, b.y);
            add_stops(&gradient, stops, *spread, t0, t1);
            Some(gradient)
        }
        RenderPaint::RadialGradient {
            stops,
            center,
            focal,
            radius,
            spread,
        } => {
            let f = point(*focal);
            let c = point(*center);
            let r = radius * bounds.width().max(bounds.height());
            if !(r > 0.0) {
                return None;
            }
            // Circle t runs from (f, 0) to (c, r) and on, linearly: period k
            // ends at (f + k·(c − f), k·r). It contains a point p once
            // t·r ≥ |p − f| + t·|c − f|.
            let mut periods = 1.0;
            if *spread != RenderSpread::Pad {
                let off = (c - f).hypot();
                if r > off {
                    let far = corners
                        .iter()
                        .map(|p| (*p - f).hypot())
                        .fold(0.0, f64::max);
                    let k = (far / (r - off)).ceil().max(1.0);
                    if k <= MAX_GRADIENT_PERIODS {
                        periods = k;
                    }
                }
            }
            let end = f + (c - f) * periods;
            let gradient = ctx
                .create_radial_gradient(f.x, f.y, 0.0, end.x, end.y, r * periods)
                .ok()?;
            add_stops(&gradient, stops, *spread, 0.0, periods);
            Some(gradient)
        }
    }
}

fn add_stops(
    gradient: &CanvasGradient,
    stops: &[RenderGradientStop],
    spread: RenderSpread,
    t0: f64,
    t1: f64,
) {
    let span = t1 - t0;
    let mut n = t0;
    while n < t1 - 0.5 {
        let mirrored = spread == RenderSpread::Reflect && (n.rem_euclid(2.0) - 1.0).abs() < 0.5;
        let place = |offset: f64, color: RenderColor| {
            let local = offset.clamp(0.0, 1.0);
            let at = ((n - t0 + local) / span).clamp(0.0, 1.0);
            let _ = gradient.add_color_stop(at as f32, &css_color(color));
        };
        if mirrored {
            for stop in stops.iter().rev() {
                place(1.0 - stop.offset, stop.color);
            }
        } else {
            for stop in stops {
                place(stop.offset, stop.color);
            }
        }
        n += 1.0;
    }
}

fn composite_operation(mode: RenderBlendMode) -> &'static str {
    match mode {
        RenderBlendMode::Normal => "source-over",
        RenderBlendMode::Multiply => "multiply",
        RenderBlendMode::Screen => "screen",
        RenderBlendMode::Overlay => "overlay",
        RenderBlendMode::Darken => "darken",
        RenderBlendMode::Lighten => "lighten",
        RenderBlendMode::ColorDodge => "color-dodge",
        RenderBlendMode::ColorBurn => "color-burn",
        RenderBlendMode::HardLight => "hard-light",
        RenderBlendMode::SoftLight => "soft-light",
        RenderBlendMode::Difference => "difference",
        RenderBlendMode::Exclusion => "exclusion",
        RenderBlendMode::Hue => "hue",
        RenderBlendMode::Saturation => "saturation",
        RenderBlendMode::Color => "color",
        RenderBlendMode::Luminosity => "luminosity",
    }
}

fn set_affine(ctx: &Ctx, m: Affine) {
    let _ = ctx.set_transform(m[0], m[1], m[2], m[3], m[4], m[5]);
}

/// How many surface pixels one node unit covers.
fn device_scale(m: Affine) -> f64 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

fn path2d(path: &BezPath) -> Path2d {
    let out = Path2d::new().expect("Path2D is available wherever canvas is");
    for element in path.elements() {
        match *element {
            PathEl::MoveTo(p) => out.move_to(p.x, p.y),
            PathEl::LineTo(p) => out.line_to(p.x, p.y),
            PathEl::QuadTo(c, p) => out.quadratic_curve_to(c.x, c.y, p.x, p.y),
            PathEl::CurveTo(c1, c2, p) => out.bezier_curve_to(c1.x, c1.y, c2.x, c2.y, p.x, p.y),
            PathEl::ClosePath => out.close_path(),
        }
    }
    out
}

fn css_color(color: RenderColor) -> String {
    format!(
        "rgba({},{},{},{:.4})",
        color.r,
        color.g,
        color.b,
        f64::from(color.a) / 255.0
    )
}

/// Premultiplied RGBA8 to straight, for `ImageData`.
fn unpremultiply(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for px in out.chunks_exact_mut(4) {
        let a = u32::from(px[3]);
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            for channel in &mut px[..3] {
                *channel = ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

/// A cheap identity for a font: its length and a sample of its bytes. The
/// render scene hands over a fresh copy of the font every frame, so hashing
/// all of it each time would cost more than the outlines it saves.
fn font_key(bytes: &[u8]) -> u64 {
    sampled_hash(bytes)
}

fn sampled_hash(bytes: &[u8]) -> u64 {
    const SAMPLES: usize = 8192;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    let step = (bytes.len() / SAMPLES).max(1);
    let mut index = 0;
    while index < bytes.len() {
        hash ^= u64::from(bytes[index]);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        index += step;
    }
    hash
}

/// Collects a glyph outline from skrifa into a kurbo path.
struct BezPen(BezPath);

impl skrifa::outline::OutlinePen for BezPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0
            .quad_to((f64::from(cx0), f64::from(cy0)), (f64::from(x), f64::from(y)));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}
