//! Runtime parity plan, part C: group layers (opacity, blend mode), soft
//! masks, blur, inner shadows, skew and effects on compound paths — at the
//! render-scene level, plus the vello encoding where the feature is on.

use flatbuffers::{FlatBufferBuilder, ForwardsUOffset, Vector, WIPOffset};
use kineto_engine::format;
use kineto_engine::format::generated::kineto::{
    finish_document_buffer, AnimatedPropertyKind, Animation, AnimationArgs, BlendMode, Blur,
    BlurArgs, Color, Component, CompoundPath, CompoundPathArgs, Document, DocumentArgs,
    DropShadow, DropShadowArgs, EffectEntry, EffectEntryArgs, EffectKind, FillKind, FillV2,
    FillV2Args, FontFace, FontFaceArgs, Geometry, Group, GroupArgs, KFKeyframe, KFKeyframeArgs,
    KFTrack, KFTrackArgs, KeyframeInterpolationKind, Node, NodeArgs, PathContour,
    PathContourArgs, PathFillRule, PathNodeFBV2, PathNodeFBV2Args, Rectangle, RectangleArgs,
    Shape, ShapeArgs, SolidFill, SolidFillArgs, Text, TextArgs, Transform, TransformArgs,
};
use kineto_engine::player::KinetoPlayer;
use kineto_engine::render::{
    blur_kernel, build_render_scene, layer_ops, skew_affine, LayerOp, RenderBlendMode,
    RenderLayerKind, RenderPaint, RenderScene, RenderShape,
};

type Fbb<'a> = FlatBufferBuilder<'a>;
type Effects<'a> = WIPOffset<Vector<'a, ForwardsUOffset<EffectEntry<'a>>>>;

fn scene_of(bytes: &[u8]) -> RenderScene {
    let document = format::load(bytes).expect("document should parse");
    let mut player = KinetoPlayer::load(bytes.to_vec()).expect("player should load");
    let frame = player.play().expect("frame should evaluate");
    build_render_scene(document, &frame)
}

fn command<'s>(scene: &'s RenderScene, id: &str) -> &'s kineto_engine::render::RenderCommand {
    scene
        .commands
        .iter()
        .find(|command| command.node_id == id)
        .unwrap_or_else(|| panic!("no command for {id}"))
}

fn fill_alpha(paint: &RenderPaint) -> u8 {
    match paint {
        RenderPaint::Solid(color) => color.a,
        other => panic!("expected a solid fill, got {other:?}"),
    }
}

/// A short name for each op, so a whole walk reads as one assertion.
fn ops_of(commands: &[kineto_engine::render::RenderCommand]) -> Vec<String> {
    layer_ops(commands)
        .into_iter()
        .map(|op| match op {
            LayerOp::Push(layer) => format!("push {} {}", kind_name(&layer.kind), layer.group_id),
            LayerOp::Draw(command) => format!("draw {}", command.node_id),
            LayerOp::Pop(layer) => format!("pop {} {}", kind_name(&layer.kind), layer.group_id),
        })
        .collect()
}

fn kind_name(kind: &RenderLayerKind) -> &'static str {
    match kind {
        RenderLayerKind::Composite { .. } => "composite",
        RenderLayerKind::Mask { .. } => "mask",
    }
}

// ---------------------------------------------------------------------------
// Group opacity and blend mode
// ---------------------------------------------------------------------------

/// A faded group used to multiply its opacity into each child, so two
/// overlapping children showed through each other. The editor fades the
/// group once, as a layer.
#[test]
fn a_faded_group_composites_once_as_a_layer() {
    let bytes = build_doc(|fbb| {
        let a = rect(fbb, "a", 255, 1.0, BlendMode::Normal, None);
        let b = rect(fbb, "b", 255, 1.0, BlendMode::Normal, None);
        let g = group(fbb, "g", &["a", "b"], None, 0.5, BlendMode::Normal);
        vec![g, a, b]
    });
    let scene = scene_of(&bytes);

    let a = command(&scene, "a");
    // The paint keeps the child's own opacity; the group's is in the layer.
    assert_eq!(fill_alpha(&a.fills[0]), 255);
    assert!((a.opacity - 0.5).abs() < 1e-9, "effective opacity stays informative");
    assert_eq!(a.layers.len(), 1);
    assert_eq!(
        a.layers[0].kind,
        RenderLayerKind::Composite {
            opacity: 0.5,
            blend_mode: RenderBlendMode::Normal
        }
    );
    assert_eq!(
        ops_of(&scene.commands),
        ["push composite g", "draw a", "draw b", "pop composite g"]
    );
}

#[test]
fn a_group_blend_mode_composites_the_group_as_a_layer() {
    let bytes = build_doc(|fbb| {
        let a = rect(fbb, "a", 255, 1.0, BlendMode::Normal, None);
        let b = rect(fbb, "b", 255, 1.0, BlendMode::Normal, None);
        let g = group(fbb, "g", &["a", "b"], None, 1.0, BlendMode::Screen);
        vec![g, a, b]
    });
    let scene = scene_of(&bytes);

    assert_eq!(
        command(&scene, "b").layers[0].kind,
        RenderLayerKind::Composite {
            opacity: 1.0,
            blend_mode: RenderBlendMode::Screen
        }
    );
    // A Normal, opaque, unmasked group opens no layer at all.
    let plain = build_doc(|fbb| {
        let a = rect(fbb, "a", 255, 1.0, BlendMode::Normal, None);
        let g = group(fbb, "g", &["a"], None, 1.0, BlendMode::Normal);
        vec![g, a]
    });
    assert!(command(&scene_of(&plain), "a").layers.is_empty());
}

#[test]
fn nested_groups_stack_their_layers_outermost_first() {
    let bytes = build_doc(|fbb| {
        let a = rect(fbb, "a", 255, 1.0, BlendMode::Normal, None);
        let b = rect(fbb, "b", 255, 1.0, BlendMode::Normal, None);
        let inner = group(fbb, "inner", &["a"], None, 0.5, BlendMode::Multiply);
        let outer = group(fbb, "outer", &["inner", "b"], None, 0.8, BlendMode::Normal);
        vec![outer, inner, a, b]
    });
    let scene = scene_of(&bytes);

    assert_eq!(
        ops_of(&scene.commands),
        [
            "push composite outer",
            "push composite inner",
            "draw a",
            "pop composite inner",
            "draw b",
            "pop composite outer",
        ]
    );
}

// ---------------------------------------------------------------------------
// Soft masks
// ---------------------------------------------------------------------------

/// A semi-transparent mask clipped hard, and the editor fades its content by
/// the mask's alpha (`dstIn`). The content now sits in a mask layer, and the
/// mask artwork — with its alpha — is what the layer is multiplied by.
#[test]
fn a_semi_transparent_mask_masks_softly() {
    let bytes = build_doc(|fbb| {
        let mask = rect(fbb, "mask", 128, 1.0, BlendMode::Normal, None);
        let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, None);
        let g = group(fbb, "g", &["mask", "art"], Some("mask"), 1.0, BlendMode::Normal);
        vec![g, mask, art]
    });
    let scene = scene_of(&bytes);

    // The base stays visible and unmasked, as a clipping mask does.
    assert!(command(&scene, "mask").layers.is_empty());
    assert_eq!(
        command(&scene, "art").layers[0].kind,
        RenderLayerKind::Mask { mask: 0 }
    );
    assert_eq!(
        ops_of(&scene.commands),
        ["draw mask", "push mask g", "draw art", "pop mask g"]
    );

    assert_eq!(scene.masks.len(), 1);
    let mask = &scene.masks[0];
    assert_eq!((mask.group_id.as_str(), mask.mask_node_id.as_str()), ("g", "mask"));
    assert_eq!(mask.commands.len(), 1);
    assert_eq!(fill_alpha(&mask.commands[0].fills[0]), 128, "the mask keeps its alpha");
}

/// A group used as a mask produced no clip at all.
#[test]
fn a_group_masks_with_all_of_its_artwork() {
    let bytes = build_doc(|fbb| {
        let m1 = rect(fbb, "m1", 255, 1.0, BlendMode::Normal, None);
        let m2 = rect(fbb, "m2", 255, 1.0, BlendMode::Normal, None);
        let mask_group = group(fbb, "mask-group", &["m1", "m2"], None, 0.5, BlendMode::Normal);
        let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, None);
        let g = group(
            fbb,
            "g",
            &["mask-group", "art"],
            Some("mask-group"),
            1.0,
            BlendMode::Normal,
        );
        vec![g, mask_group, m1, m2, art]
    });
    let scene = scene_of(&bytes);

    let mask = &scene.masks[0];
    let ids: Vec<&str> = mask.commands.iter().map(|c| c.node_id.as_str()).collect();
    assert_eq!(ids, ["m1", "m2"]);
    // The mask group's own opacity rides along, relative to the mask.
    assert_eq!(
        ops_of(&mask.commands),
        [
            "push composite mask-group",
            "draw m1",
            "draw m2",
            "pop composite mask-group"
        ]
    );
    assert_eq!(
        command(&scene, "art").layers[0].kind,
        RenderLayerKind::Mask { mask: 0 }
    );
}

/// A text mask gave no clip: text has no outline to clip with. As a mask
/// layer it masks with its glyphs.
#[test]
fn a_text_node_masks_with_its_glyphs() {
    let font = inter_regular();
    let bytes = build_doc_with_font(&font, |fbb| {
        let label = text(fbb, "label");
        let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, None);
        let g = group(fbb, "g", &["label", "art"], Some("label"), 1.0, BlendMode::Normal);
        vec![g, label, art]
    });
    let scene = scene_of(&bytes);

    assert!(matches!(
        scene.masks[0].commands[0].shape,
        RenderShape::Text { .. }
    ));
    assert_eq!(
        command(&scene, "art").layers[0].kind,
        RenderLayerKind::Mask { mask: 0 }
    );
}

/// Nested clip groups mask with both masks, as the editor's nested layers do;
/// the opacity layer of a masked group sits outside its mask layer.
#[test]
fn nested_masks_and_a_faded_masked_group_nest_like_the_editor() {
    let bytes = build_doc(|fbb| {
        let outer_mask = rect(fbb, "outer-mask", 255, 1.0, BlendMode::Normal, None);
        let inner_mask = rect(fbb, "inner-mask", 255, 1.0, BlendMode::Normal, None);
        let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, None);
        let inner = group(
            fbb,
            "inner",
            &["inner-mask", "art"],
            Some("inner-mask"),
            1.0,
            BlendMode::Normal,
        );
        let outer = group(
            fbb,
            "outer",
            &["outer-mask", "inner"],
            Some("outer-mask"),
            0.5,
            BlendMode::Normal,
        );
        vec![outer, inner, outer_mask, inner_mask, art]
    });
    let scene = scene_of(&bytes);

    assert_eq!(
        ops_of(&scene.commands),
        [
            "push composite outer",
            "draw outer-mask",
            "push mask outer",
            "draw inner-mask",
            "push mask inner",
            "draw art",
            "pop mask inner",
            "pop mask outer",
            "pop composite outer",
        ]
    );
    // The inner mask's artwork is drawn inside the outer mask layer already
    // open, so it carries no layers of its own.
    let inner_mask = scene
        .masks
        .iter()
        .find(|mask| mask.group_id == "inner")
        .expect("inner mask");
    assert!(inner_mask.commands[0].layers.is_empty());
}

// ---------------------------------------------------------------------------
// Blur, inner shadows, compound-path effects
// ---------------------------------------------------------------------------

#[test]
fn a_blur_effect_reaches_the_command() {
    let bytes = build_doc(|fbb| {
        let effects = effects(fbb, Some(12.0), None);
        vec![rect(fbb, "glow", 255, 1.0, BlendMode::Normal, Some(effects))]
    });
    let scene = scene_of(&bytes);

    assert_eq!(command(&scene, "glow").blur, Some(12.0));
}

#[test]
fn an_inset_shadow_is_drawn_inside_rather_than_dropped() {
    let bytes = build_doc(|fbb| {
        let effects = effects(fbb, None, Some(true));
        vec![rect(fbb, "well", 255, 1.0, BlendMode::Normal, Some(effects))]
    });
    let scene = scene_of(&bytes);
    let well = command(&scene, "well");

    assert!(well.shadows.is_empty());
    assert_eq!(well.inner_shadows.len(), 1);
    assert!((well.inner_shadows[0].offset_x - 3.0).abs() < 1e-6);
}

/// `CompoundPath` had no `effects` in the schema, so a ring's shadow and blur
/// were lost on export and could not be drawn.
#[test]
fn a_compound_path_carries_its_shadow_and_blur() {
    let bytes = build_doc(|fbb| {
        let effects = effects(fbb, Some(6.0), Some(false));
        vec![ring(fbb, "ring", effects)]
    });
    let scene = scene_of(&bytes);
    let ring = command(&scene, "ring");

    assert_eq!(ring.shadows.len(), 1);
    assert_eq!(ring.blur, Some(6.0));
}

#[test]
fn the_blur_kernel_is_a_normalised_symmetric_gaussian() {
    let kernel = blur_kernel(4.0, 2.0);
    let total: f64 = kernel.iter().map(|s| s.2).sum();
    assert!((total - 1.0).abs() < 1e-9);
    assert!(kernel.len() > 9 && kernel.len() <= 121, "{} samples", kernel.len());
    // Centre weighs most; the kernel is symmetric.
    let centre = kernel.iter().find(|s| s.0 == 0.0 && s.1 == 0.0).unwrap().2;
    assert!(kernel.iter().all(|s| s.2 <= centre + 1e-12));
    let mean_x: f64 = kernel.iter().map(|s| s.0 * s.2).sum();
    assert!(mean_x.abs() < 1e-9);
    // Its variance per axis approximates sigma².
    let var_x: f64 = kernel.iter().map(|s| s.0 * s.0 * s.2).sum();
    assert!((var_x.sqrt() - 4.0).abs() < 0.6, "sigma {}", var_x.sqrt());

    // Under half a pixel the blur is invisible: one unshifted copy.
    assert_eq!(blur_kernel(0.2, 1.0), vec![(0.0, 0.0, 1.0)]);
    // A huge blur stays bounded.
    assert!(blur_kernel(500.0, 3.0).len() <= 121);
}

// ---------------------------------------------------------------------------
// Skew
// ---------------------------------------------------------------------------

/// Skew tracks were evaluated and thrown away: `RenderTransform` had none.
#[test]
fn skew_tracks_reach_the_transform_and_skew_a_groups_children() {
    let bytes = build_doc_with_tracks(
        |fbb| {
            let leaf = rect(fbb, "leaf", 255, 1.0, BlendMode::Normal, None);
            let child = rect(fbb, "child", 255, 1.0, BlendMode::Normal, None);
            let g = group(fbb, "g", &["child"], None, 1.0, BlendMode::Normal);
            vec![leaf, g, child]
        },
        &[
            ("leaf", AnimatedPropertyKind::SkewX, 0.5),
            ("leaf", AnimatedPropertyKind::SkewY, -0.25),
            ("g", AnimatedPropertyKind::SkewX, 0.5),
        ],
    );
    let scene = scene_of(&bytes);

    let leaf = command(&scene, "leaf");
    assert!((leaf.transform.skew_x - 0.5).abs() < 1e-6);
    assert!((leaf.transform.skew_y + 0.25).abs() < 1e-6);

    // The group's skew reaches the child through its parent matrix:
    // x' = x + tan(0.5)·y.
    let child = command(&scene, "child");
    let k = skew_affine(0.5, 0.0);
    for (got, want) in child.parent.iter().zip(k.iter()) {
        assert!((got - want).abs() < 1e-6, "parent {:?} vs {:?}", child.parent, k);
    }
    assert!((k[2] - 0.5f64.tan()).abs() < 1e-12);
}

// ---------------------------------------------------------------------------
// The vello encoding
// ---------------------------------------------------------------------------

#[cfg(feature = "vello-render")]
mod vello {
    use super::*;

    const BEGIN_CLIP: u32 = 0x49;
    const END_CLIP: u32 = 0x21;
    const BLUR_RECT: u32 = 0x2d4;

    fn tags(scene: &RenderScene) -> Vec<u32> {
        kineto_engine::render::build_vello_scene(scene)
            .encoding()
            .draw_tags
            .iter()
            .map(|tag| tag.0)
            .collect()
    }

    fn count(tags: &[u32], tag: u32) -> usize {
        tags.iter().filter(|t| **t == tag).count()
    }

    #[test]
    fn layers_masks_and_effects_encode_balanced() {
        let bytes = build_doc(|fbb| {
            let blur = effects(fbb, Some(8.0), None);
            let inset = effects(fbb, None, Some(true));
            let ring_fx = effects(fbb, Some(4.0), Some(false));
            let mask = rect(fbb, "mask", 128, 1.0, BlendMode::Normal, None);
            let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, Some(blur));
            let well = rect(fbb, "well", 255, 1.0, BlendMode::Normal, Some(inset));
            let ring = ring(fbb, "ring", ring_fx);
            let g = group(
                fbb,
                "g",
                &["mask", "art", "well", "ring"],
                Some("mask"),
                0.5,
                BlendMode::Multiply,
            );
            vec![g, mask, art, well, ring]
        });
        let tags = tags(&scene_of(&bytes));

        assert_eq!(count(&tags, BEGIN_CLIP), count(&tags, END_CLIP), "balanced layers");
        // composite + mask isolation + dstIn + inner-shadow clip + destOut +
        // the ring's sampled blur (isolation + one per sample) at least.
        assert!(count(&tags, BEGIN_CLIP) > 6, "{tags:?}");
        // The blurred rect is drawn analytically; the inset shadow and the
        // ring's drop shadow are blurred rects too.
        assert!(count(&tags, BLUR_RECT) >= 3, "{tags:?}");
    }

    #[test]
    fn a_blurred_path_is_summed_from_offset_copies() {
        let bytes = build_doc(|fbb| {
            let fx = effects(fbb, Some(8.0), None);
            vec![ring(fbb, "ring", fx)]
        });
        let tags = tags(&scene_of(&bytes));
        let samples = blur_kernel(4.0, 1.0).len();
        // One isolation layer plus one Plus layer per sample.
        assert_eq!(count(&tags, BEGIN_CLIP), samples + 1);
        assert_eq!(count(&tags, END_CLIP), samples + 1);
    }

    #[test]
    fn a_text_mask_and_a_skewed_node_encode() {
        let font = inter_regular();
        let bytes = build_doc_with_font(&font, |fbb| {
            let label = text(fbb, "label");
            let art = rect(fbb, "art", 255, 1.0, BlendMode::Normal, None);
            let g = group(fbb, "g", &["label", "art"], Some("label"), 1.0, BlendMode::Normal);
            vec![g, label, art]
        });
        let tags = tags(&scene_of(&bytes));
        // Mask isolation and the dstIn layer.
        assert_eq!(count(&tags, BEGIN_CLIP), 2);
        assert_eq!(count(&tags, END_CLIP), 2);
    }
}

// ---------------------------------------------------------------------------
// Fixture builders
// ---------------------------------------------------------------------------

fn build_doc(nodes: impl FnOnce(&mut Fbb<'static>) -> Vec<WIPOffset<Node<'static>>>) -> Vec<u8> {
    build(nodes, None, &[])
}

fn build_doc_with_font(
    font: &[u8],
    nodes: impl FnOnce(&mut Fbb<'static>) -> Vec<WIPOffset<Node<'static>>>,
) -> Vec<u8> {
    build(nodes, Some(font), &[])
}

fn build_doc_with_tracks(
    nodes: impl FnOnce(&mut Fbb<'static>) -> Vec<WIPOffset<Node<'static>>>,
    tracks: &[(&str, AnimatedPropertyKind, f32)],
) -> Vec<u8> {
    build(nodes, None, tracks)
}

fn build(
    nodes: impl FnOnce(&mut Fbb<'static>) -> Vec<WIPOffset<Node<'static>>>,
    font: Option<&[u8]>,
    tracks: &[(&str, AnimatedPropertyKind, f32)],
) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::with_capacity(1 << 20);
    let nodes = nodes(&mut fbb);
    let nodes = fbb.create_vector(&nodes);

    let fonts = font.map(|font| {
        let family = fbb.create_string("Inter");
        let data = fbb.create_vector(font);
        let face = FontFace::create(
            &mut fbb,
            &FontFaceArgs {
                family: Some(family),
                weight: 400,
                italic: false,
                data: Some(data),
            },
        );
        fbb.create_vector(&[face])
    });

    let animations = if tracks.is_empty() {
        None
    } else {
        let tracks: Vec<_> = tracks
            .iter()
            .enumerate()
            .map(|(index, (target, property, value))| {
                let keyframe_id = fbb.create_string(&format!("k{index}"));
                let keyframe = KFKeyframe::create(
                    &mut fbb,
                    &KFKeyframeArgs {
                        id: Some(keyframe_id),
                        time: 0.0,
                        scalar_value: *value,
                        interpolation: KeyframeInterpolationKind::Linear,
                        ..Default::default()
                    },
                );
                let keyframes = fbb.create_vector(&[keyframe]);
                let id = fbb.create_string(&format!("t{index}"));
                let target = fbb.create_string(target);
                KFTrack::create(
                    &mut fbb,
                    &KFTrackArgs {
                        id: Some(id),
                        target_node_id: Some(target),
                        property: *property,
                        keyframes: Some(keyframes),
                    },
                )
            })
            .collect();
        let tracks = fbb.create_vector(&tracks);
        let id = fbb.create_string("idle");
        let name = fbb.create_string("Idle");
        let animation = Animation::create(
            &mut fbb,
            &AnimationArgs {
                id: Some(id),
                name: Some(name),
                duration: 1.0,
                tracks: Some(tracks),
                ..Default::default()
            },
        );
        Some(fbb.create_vector(&[animation]))
    };

    let name = fbb.create_string("Effects Fixture");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            name: Some(name),
            canvas_width: 200.0,
            canvas_height: 120.0,
            nodes: Some(nodes),
            fonts,
            animations,
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn node<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    component_type: Component,
    component: WIPOffset<flatbuffers::UnionWIPOffset>,
    opacity: f32,
    blend_mode: BlendMode,
) -> WIPOffset<Node<'a>> {
    let transform = Transform::create(fbb, &TransformArgs::default());
    let id_offset = fbb.create_string(id);
    let name = fbb.create_string(id);
    Node::create(
        fbb,
        &NodeArgs {
            id: Some(id_offset),
            name: Some(name),
            component_type,
            component: Some(component),
            transform: Some(transform),
            visible: true,
            opacity,
            blend_mode,
            ..Default::default()
        },
    )
}

fn solid<'a>(fbb: &mut Fbb<'a>, alpha: u8) -> WIPOffset<FillV2<'a>> {
    let color = Color::new(200, 40, 40, alpha);
    let solid = SolidFill::create(
        fbb,
        &SolidFillArgs {
            color: Some(&color),
            opacity: 1.0,
        },
    );
    FillV2::create(
        fbb,
        &FillV2Args {
            kind_type: FillKind::SolidFill,
            kind: Some(solid.as_union_value()),
        },
    )
}

fn rect<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    alpha: u8,
    opacity: f32,
    blend_mode: BlendMode,
    effects: Option<Effects<'a>>,
) -> WIPOffset<Node<'a>> {
    let geometry = Rectangle::create(
        fbb,
        &RectangleArgs {
            width: 40.0,
            height: 30.0,
            corner_radius: 4.0,
        },
    );
    let fill = solid(fbb, alpha);
    let shape = Shape::create(
        fbb,
        &ShapeArgs {
            geometry_type: Geometry::Rectangle,
            geometry: Some(geometry.as_union_value()),
            fill_v2: Some(fill),
            effects,
            ..Default::default()
        },
    );
    node(fbb, id, Component::Shape, shape.as_union_value(), opacity, blend_mode)
}

fn group<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    children: &[&str],
    mask: Option<&str>,
    opacity: f32,
    blend_mode: BlendMode,
) -> WIPOffset<Node<'a>> {
    let children: Vec<_> = children.iter().map(|child| fbb.create_string(child)).collect();
    let child_ids = fbb.create_vector(&children);
    let mask = mask.map(|mask| fbb.create_string(mask));
    let group = Group::create(
        fbb,
        &GroupArgs {
            child_ids: Some(child_ids),
            mask_child_id: mask,
            solo_child_id: None,
        },
    );
    node(fbb, id, Component::Group, group.as_union_value(), opacity, blend_mode)
}

fn text<'a>(fbb: &mut Fbb<'a>, id: &str) -> WIPOffset<Node<'a>> {
    let content = fbb.create_string("Mask");
    let family = fbb.create_string("Inter");
    let colour = Color::new(255, 255, 255, 255);
    let text = Text::create(
        fbb,
        &TextArgs {
            content: Some(content),
            font_family: Some(family),
            font_size: 32.0,
            font_weight: 400,
            color: Some(&colour),
            width: 200.0,
            height: 40.0,
            ..Default::default()
        },
    );
    node(fbb, id, Component::Text, text.as_union_value(), 1.0, BlendMode::Normal)
}

/// A square ring: two contours, even-odd.
fn ring<'a>(fbb: &mut Fbb<'a>, id: &str, effects: Effects<'a>) -> WIPOffset<Node<'a>> {
    let outer = square(fbb, 0.0, 40.0);
    let inner = square(fbb, 10.0, 20.0);
    let contours = fbb.create_vector(&[outer, inner]);
    let fill = solid(fbb, 255);
    let path = CompoundPath::create(
        fbb,
        &CompoundPathArgs {
            contours: Some(contours),
            fill_rule: PathFillRule::EvenOdd,
            fill_v2: Some(fill),
            effects: Some(effects),
            ..Default::default()
        },
    );
    node(fbb, id, Component::CompoundPath, path.as_union_value(), 1.0, BlendMode::Normal)
}

fn square<'a>(fbb: &mut Fbb<'a>, at: f32, size: f32) -> WIPOffset<PathContour<'a>> {
    let corners = [(at, at), (at + size, at), (at + size, at + size), (at, at + size)];
    let points: Vec<_> = corners
        .iter()
        .map(|(x, y)| {
            PathNodeFBV2::create(
                fbb,
                &PathNodeFBV2Args {
                    anchor_x: *x,
                    anchor_y: *y,
                    ..Default::default()
                },
            )
        })
        .collect();
    let nodes_v2 = fbb.create_vector(&points);
    PathContour::create(
        fbb,
        &PathContourArgs {
            nodes_v2: Some(nodes_v2),
            closed: true,
            ..Default::default()
        },
    )
}

/// An effect list: an optional blur and an optional shadow (`Some(inset)`).
fn effects<'a>(fbb: &mut Fbb<'a>, blur: Option<f32>, shadow: Option<bool>) -> Effects<'a> {
    let mut entries = Vec::new();
    if let Some(inset) = shadow {
        let colour = Color::new(0, 0, 0, 255);
        let shadow = DropShadow::create(
            fbb,
            &DropShadowArgs {
                color: Some(&colour),
                opacity: 0.5,
                offset_x: 3.0,
                offset_y: 4.0,
                blur: 6.0,
                spread: 1.0,
                inset,
                enabled: true,
            },
        );
        entries.push(EffectEntry::create(
            fbb,
            &EffectEntryArgs {
                kind_type: EffectKind::DropShadow,
                kind: Some(shadow.as_union_value()),
            },
        ));
    }
    if let Some(amount) = blur {
        let blur = Blur::create(
            fbb,
            &BlurArgs {
                amount,
                enabled: true,
            },
        );
        entries.push(EffectEntry::create(
            fbb,
            &EffectEntryArgs {
                kind_type: EffectKind::Blur,
                kind: Some(blur.as_union_value()),
            },
        ));
    }
    fbb.create_vector(&entries)
}

fn inter_regular() -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fonts/Inter-Regular.ttf");
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("Inter Regular at {path:?}: {e}"))
}
