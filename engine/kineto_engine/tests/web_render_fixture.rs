//! Runtime parity plan, part A: the document the web runtime's pixel check
//! renders (`runtimes/parity/run_web_pixels.mjs`).
//!
//! Built here, from the schema, so the fixture cannot drift from what the
//! engine reads; the checked-in copy at
//! `runtimes/parity/fixtures/web_render.kvk` must match byte for byte.
//! Regenerate it with `KINETO_WRITE_FIXTURES=1 cargo test --test
//! web_render_fixture`.
//!
//! Layout (600 × 200 document units, drawn 1:1 on a 600 × 200 canvas):
//!
//! | x       | y 0..100                          | y 100..200                         |
//! |---------|-----------------------------------|------------------------------------|
//! | 0..100  | linear gradient red → blue (pad)  | text "Kin" (Inter, white)          |
//! | 100..200| linear gradient, reflect, half    | text continues                     |
//! | 200..300| 2×2 PNG: red, green / blue, clear | yellow rect, cyan multiply on right|
//! | 300..400| mask: white 50 wide, green masked | white rect, black drop shadow, red dashed stroke |
//! | 400..500| even-odd ring, outside stroke trimmed to its first half | rounded rect, radius 30, inset shadow |
//! | 500..600| radial gradient, repeat, r = 25   | white rect blurred (sigma 4)       |

use flatbuffers::{FlatBufferBuilder, WIPOffset};
use kineto_engine::format;
use kineto_engine::format::generated::kineto::{
    finish_document_buffer, BlendMode, Blur, BlurArgs, Color, Component, CompoundPath, CompoundPathArgs,
    Document, DocumentArgs, DropShadow, DropShadowArgs, EffectEntry, EffectEntryArgs,
    EffectKind, FillKind, FillV2, FillV2Args, FontFace, FontFaceArgs, Geometry, GradientStop,
    GradientStopArgs, Group, GroupArgs, Image, ImageArgs, LinearGradientFill,
    LinearGradientFillArgs, Node, NodeArgs, PathContour, PathContourArgs, PathFillRule,
    PathNodeFBV2, PathNodeFBV2Args, RadialGradientFill, RadialGradientFillArgs, Rectangle,
    RectangleArgs, Shape, ShapeArgs, SolidFill, SolidFillArgs, SpreadMethod, Stroke, StrokeAlign,
    StrokeArgs, Text, TextArgs, Transform, TransformArgs,
};
use kineto_engine::player::KinetoPlayer;
use kineto_engine::render::{
    build_render_scene, RenderBlendMode, RenderLayerKind, RenderPaint, RenderShape,
};

type Fbb<'a> = FlatBufferBuilder<'a>;

fn fixture_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../runtimes/parity/fixtures/web_render.kvk")
}

#[test]
fn the_checked_in_web_render_fixture_is_current() {
    let bytes = build();
    let path = fixture_path();
    if std::env::var_os("KINETO_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
    }
    let checked_in = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path:?}: {e}; regenerate with KINETO_WRITE_FIXTURES=1"));
    assert!(
        checked_in == bytes,
        "{path:?} is stale; regenerate with KINETO_WRITE_FIXTURES=1"
    );
}

#[test]
fn the_web_render_fixture_carries_every_feature_the_pixel_check_reads() {
    let bytes = build();
    let document = format::load(&bytes).expect("document should parse");
    let mut player = KinetoPlayer::load(bytes.clone()).expect("player should load");
    let frame = player.play().expect("frame should evaluate");
    let scene = build_render_scene(document, &frame);
    let command = |id: &str| {
        scene
            .commands
            .iter()
            .find(|c| c.node_id == id)
            .unwrap_or_else(|| panic!("no command for {id}"))
    };

    assert!(matches!(command("grad").fills[0], RenderPaint::LinearGradient { .. }));
    assert!(matches!(command("pic").shape, RenderShape::Image { pixel_width: 2, .. }));
    assert!(matches!(command("label").shape, RenderShape::Text { ref glyphs, .. } if glyphs.len() == 3));
    assert_eq!(command("art").layers[0].kind, RenderLayerKind::Mask { mask: 0 });
    assert_eq!(command("cyan").blend_mode, RenderBlendMode::Multiply);
    assert_eq!(command("card").shadows.len(), 1);
    assert_eq!(command("card").stroke.as_ref().unwrap().dash_array, vec![10.0, 10.0]);
    assert!(matches!(command("ring").shape, RenderShape::Path { even_odd: true, .. }));
    assert_eq!(command("ring").stroke.as_ref().unwrap().trim_end, 0.5);
    assert_eq!(command("round").inner_shadows.len(), 1);
    assert!(matches!(
        command("radial").fills[0],
        RenderPaint::RadialGradient { spread: kineto_engine::render::RenderSpread::Repeat, .. }
    ));
    assert_eq!(command("soft").blur, Some(8.0));
    assert!(matches!(
        command("round").shape,
        RenderShape::Rectangle { corner_radius, .. } if corner_radius == 30.0
    ));
}

fn build() -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::with_capacity(1 << 20);
    let red = Color::new(255, 0, 0, 255);
    let blue = Color::new(0, 0, 255, 255);
    let white = Color::new(255, 255, 255, 255);

    let grad = {
        let fill = linear(&mut fbb, red, blue, 1.0, SpreadMethod::Pad);
        let shape = rect_shape(&mut fbb, 100.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "grad", 0.0, 0.0, Component::Shape, shape, BlendMode::Normal)
    };
    let reflect = {
        let fill = linear(&mut fbb, red, blue, 0.5, SpreadMethod::Reflect);
        let shape = rect_shape(&mut fbb, 100.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "reflect", 100.0, 0.0, Component::Shape, shape, BlendMode::Normal)
    };
    let pic = {
        let png = png_2x2();
        let data = fbb.create_vector(&png);
        let image = Image::create(
            &mut fbb,
            &ImageArgs {
                width: 100.0,
                height: 100.0,
                png_data: Some(data),
            },
        );
        node(&mut fbb, "pic", 200.0, 0.0, Component::Image, image.as_union_value(), BlendMode::Normal)
    };
    let mask = {
        let fill = solid(&mut fbb, white);
        let shape = rect_shape(&mut fbb, 50.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "mask", 300.0, 0.0, Component::Shape, shape, BlendMode::Normal)
    };
    let art = {
        let fill = solid(&mut fbb, Color::new(0, 255, 0, 255));
        let shape = rect_shape(&mut fbb, 100.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "art", 300.0, 0.0, Component::Shape, shape, BlendMode::Normal)
    };
    let masked = {
        let children: Vec<_> = ["mask", "art"].iter().map(|c| fbb.create_string(c)).collect();
        let child_ids = fbb.create_vector(&children);
        let mask_id = fbb.create_string("mask");
        let group = Group::create(
            &mut fbb,
            &GroupArgs {
                child_ids: Some(child_ids),
                mask_child_id: Some(mask_id),
                solo_child_id: None,
            },
        );
        node(&mut fbb, "masked", 0.0, 0.0, Component::Group, group.as_union_value(), BlendMode::Normal)
    };
    let ring = {
        let outer = square(&mut fbb, 400.0, 10.0, 80.0);
        let inner = square(&mut fbb, 420.0, 30.0, 40.0);
        let contours = fbb.create_vector(&[outer, inner]);
        let fill = solid(&mut fbb, white);
        let green = Color::new(0, 255, 0, 255);
        let stroke = Stroke::create(
            &mut fbb,
            &StrokeArgs {
                color: Some(&green),
                width: 4.0,
                align: StrokeAlign::Outside,
                trim_start: 0.0,
                trim_end: 0.5,
                ..Default::default()
            },
        );
        let path = CompoundPath::create(
            &mut fbb,
            &CompoundPathArgs {
                contours: Some(contours),
                fill_rule: PathFillRule::EvenOdd,
                fill_v2: Some(fill),
                stroke: Some(stroke),
                ..Default::default()
            },
        );
        node(&mut fbb, "ring", 0.0, 0.0, Component::CompoundPath, path.as_union_value(), BlendMode::Normal)
    };
    let label = {
        let content = fbb.create_string("Kin");
        let family = fbb.create_string("Inter");
        let text = Text::create(
            &mut fbb,
            &TextArgs {
                content: Some(content),
                font_family: Some(family),
                font_size: 80.0,
                font_weight: 400,
                color: Some(&white),
                width: 200.0,
                height: 100.0,
                ..Default::default()
            },
        );
        node(&mut fbb, "label", 0.0, 100.0, Component::Text, text.as_union_value(), BlendMode::Normal)
    };
    let yellow = {
        let fill = solid(&mut fbb, Color::new(255, 255, 0, 255));
        let shape = rect_shape(&mut fbb, 100.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "yellow", 200.0, 100.0, Component::Shape, shape, BlendMode::Normal)
    };
    let cyan = {
        let fill = solid(&mut fbb, Color::new(0, 255, 255, 255));
        let shape = rect_shape(&mut fbb, 50.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "cyan", 250.0, 100.0, Component::Shape, shape, BlendMode::Multiply)
    };
    let card = {
        let fill = solid(&mut fbb, white);
        let dashes = fbb.create_vector(&[10.0f32, 10.0]);
        let stroke = Stroke::create(
            &mut fbb,
            &StrokeArgs {
                color: Some(&red),
                width: 4.0,
                dash_array: Some(dashes),
                ..Default::default()
            },
        );
        let black = Color::new(0, 0, 0, 255);
        let shadow = DropShadow::create(
            &mut fbb,
            &DropShadowArgs {
                color: Some(&black),
                opacity: 1.0,
                offset_x: 10.0,
                offset_y: 10.0,
                blur: 0.0,
                spread: 0.0,
                inset: false,
                enabled: true,
            },
        );
        let entry = EffectEntry::create(
            &mut fbb,
            &EffectEntryArgs {
                kind_type: EffectKind::DropShadow,
                kind: Some(shadow.as_union_value()),
            },
        );
        let effects = fbb.create_vector(&[entry]);
        let shape = rect_shape(&mut fbb, 60.0, 60.0, 0.0, vec![fill], Some(stroke), Some(effects));
        node(&mut fbb, "card", 320.0, 120.0, Component::Shape, shape, BlendMode::Normal)
    };
    let round = {
        let fill = solid(&mut fbb, white);
        let black = Color::new(0, 0, 0, 255);
        let shadow = DropShadow::create(
            &mut fbb,
            &DropShadowArgs {
                color: Some(&black),
                opacity: 1.0,
                offset_x: 6.0,
                offset_y: 0.0,
                blur: 4.0,
                spread: 0.0,
                inset: true,
                enabled: true,
            },
        );
        let entry = EffectEntry::create(
            &mut fbb,
            &EffectEntryArgs {
                kind_type: EffectKind::DropShadow,
                kind: Some(shadow.as_union_value()),
            },
        );
        let effects = fbb.create_vector(&[entry]);
        let shape = rect_shape(&mut fbb, 80.0, 80.0, 30.0, vec![fill], None, Some(effects));
        node(&mut fbb, "round", 410.0, 110.0, Component::Shape, shape, BlendMode::Normal)
    };
    let radial = {
        let stop0 = GradientStop::create(
            &mut fbb,
            &GradientStopArgs {
                offset: 0.0,
                color: Some(&red),
                opacity: 1.0,
            },
        );
        let stop1 = GradientStop::create(
            &mut fbb,
            &GradientStopArgs {
                offset: 1.0,
                color: Some(&blue),
                opacity: 1.0,
            },
        );
        let stops = fbb.create_vector(&[stop0, stop1]);
        let gradient = RadialGradientFill::create(
            &mut fbb,
            &RadialGradientFillArgs {
                stops: Some(stops),
                cx: 0.5,
                cy: 0.5,
                fx: 0.5,
                fy: 0.5,
                r: 0.25,
                spread: SpreadMethod::Repeat,
                ..Default::default()
            },
        );
        let fill = FillV2::create(
            &mut fbb,
            &FillV2Args {
                kind_type: FillKind::RadialGradientFill,
                kind: Some(gradient.as_union_value()),
            },
        );
        let shape = rect_shape(&mut fbb, 100.0, 100.0, 0.0, vec![fill], None, None);
        node(&mut fbb, "radial", 500.0, 0.0, Component::Shape, shape, BlendMode::Normal)
    };
    let soft = {
        let fill = solid(&mut fbb, white);
        let blur = Blur::create(
            &mut fbb,
            &BlurArgs {
                amount: 8.0,
                enabled: true,
            },
        );
        let entry = EffectEntry::create(
            &mut fbb,
            &EffectEntryArgs {
                kind_type: EffectKind::Blur,
                kind: Some(blur.as_union_value()),
            },
        );
        let effects = fbb.create_vector(&[entry]);
        let shape = rect_shape(&mut fbb, 60.0, 60.0, 0.0, vec![fill], None, Some(effects));
        node(&mut fbb, "soft", 520.0, 120.0, Component::Shape, shape, BlendMode::Normal)
    };

    let nodes = fbb.create_vector(&[
        grad, reflect, pic, masked, mask, art, ring, label, yellow, cyan, card, round, radial,
        soft,
    ]);
    let font = inter_regular();
    let family = fbb.create_string("Inter");
    let data = fbb.create_vector(&font);
    let face = FontFace::create(
        &mut fbb,
        &FontFaceArgs {
            family: Some(family),
            weight: 400,
            italic: false,
            data: Some(data),
        },
    );
    let fonts = fbb.create_vector(&[face]);
    let name = fbb.create_string("Web Render Fixture");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            name: Some(name),
            canvas_width: 600.0,
            canvas_height: 200.0,
            nodes: Some(nodes),
            fonts: Some(fonts),
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn node<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    x: f32,
    y: f32,
    component_type: Component,
    component: WIPOffset<flatbuffers::UnionWIPOffset>,
    blend_mode: BlendMode,
) -> WIPOffset<Node<'a>> {
    let transform = Transform::create(
        fbb,
        &TransformArgs {
            x,
            y,
            ..Default::default()
        },
    );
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
            opacity: 1.0,
            blend_mode,
            ..Default::default()
        },
    )
}

fn rect_shape<'a>(
    fbb: &mut Fbb<'a>,
    width: f32,
    height: f32,
    corner_radius: f32,
    fills: Vec<WIPOffset<FillV2<'a>>>,
    stroke: Option<WIPOffset<Stroke<'a>>>,
    effects: Option<WIPOffset<flatbuffers::Vector<'a, flatbuffers::ForwardsUOffset<EffectEntry<'a>>>>>,
) -> WIPOffset<flatbuffers::UnionWIPOffset> {
    let geometry = Rectangle::create(
        fbb,
        &RectangleArgs {
            width,
            height,
            corner_radius,
        },
    );
    let fills = fbb.create_vector(&fills);
    Shape::create(
        fbb,
        &ShapeArgs {
            geometry_type: Geometry::Rectangle,
            geometry: Some(geometry.as_union_value()),
            fills_v2: Some(fills),
            stroke,
            effects,
            ..Default::default()
        },
    )
    .as_union_value()
}

fn solid<'a>(fbb: &mut Fbb<'a>, color: Color) -> WIPOffset<FillV2<'a>> {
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

/// Left to right across the box, ending at `end` (a fraction of the width).
fn linear<'a>(
    fbb: &mut Fbb<'a>,
    from: Color,
    to: Color,
    end: f32,
    spread: SpreadMethod,
) -> WIPOffset<FillV2<'a>> {
    let stop0 = GradientStop::create(
        fbb,
        &GradientStopArgs {
            offset: 0.0,
            color: Some(&from),
            opacity: 1.0,
        },
    );
    let stop1 = GradientStop::create(
        fbb,
        &GradientStopArgs {
            offset: 1.0,
            color: Some(&to),
            opacity: 1.0,
        },
    );
    let stops = fbb.create_vector(&[stop0, stop1]);
    let linear = LinearGradientFill::create(
        fbb,
        &LinearGradientFillArgs {
            stops: Some(stops),
            p0x: 0.0,
            p0y: 0.5,
            p1x: end,
            p1y: 0.5,
            spread,
            ..Default::default()
        },
    );
    FillV2::create(
        fbb,
        &FillV2Args {
            kind_type: FillKind::LinearGradientFill,
            kind: Some(linear.as_union_value()),
        },
    )
}

fn square<'a>(fbb: &mut Fbb<'a>, x: f32, y: f32, size: f32) -> WIPOffset<PathContour<'a>> {
    let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)];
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

/// Red, green / blue, transparent.
fn png_2x2() -> Vec<u8> {
    let pixels: [u8; 16] = [
        255, 0, 0, 255, 0, 255, 0, 255, //
        0, 0, 255, 255, 0, 0, 0, 0,
    ];
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
    out
}

fn inter_regular() -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fonts/Inter-Regular.ttf");
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("Inter Regular at {path:?}: {e}"))
}
