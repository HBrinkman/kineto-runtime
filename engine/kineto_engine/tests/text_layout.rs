//! Runtime parity part E: shaping (kerning, ligatures), Justify and text on a
//! path, held against the editor's layout rules.

use kineto_engine::format;
use kineto_engine::format::generated::kineto::{
    finish_document_buffer, Color, Component, Document, DocumentArgs, FontFace, FontFaceArgs,
    Node, NodeArgs, Path, PathArgs, PathNodeFBV2, PathNodeFBV2Args, Text, TextAlign, TextArgs,
    Transform, TransformArgs,
};
use kineto_engine::player::KinetoPlayer;
use kineto_engine::render::text_layout::{self, Align, BoxStyle};
use kineto_engine::render::{build_render_scene, RenderShape};
use skrifa::{prelude::*, MetadataProvider};

fn assert_close(actual: f64, expected: f64, epsilon: f64) {
    assert!(
        (actual - expected).abs() <= epsilon,
        "expected {actual} to be within {epsilon} of {expected}"
    );
}

fn inter_regular() -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fonts/Inter-Regular.ttf");
    std::fs::read(&path).unwrap_or_else(|e| panic!("Inter Regular at {path:?}: {e}"))
}

/// The unshaped advance of one character: what the runtime summed before.
fn plain_advance(font: &FontRef<'_>, ch: char, size: f64) -> f64 {
    let id = font.charmap().map(ch).expect("glyph");
    font.glyph_metrics(Size::new(size as f32), LocationRef::default())
        .advance_width(id)
        .expect("advance") as f64
}

fn ascent(font: &FontRef<'_>, size: f64) -> f64 {
    font.metrics(Size::new(size as f32), LocationRef::default()).ascent as f64
}

fn style(size: f64, align: Align, width: f64) -> BoxStyle {
    BoxStyle {
        size,
        ascent: 0.0,
        line_height: size * 1.2,
        letter_spacing: 0.0,
        align,
        width,
        wrap: width,
    }
}

/// Flutter shapes with HarfBuzz, so a kerned pair like "AV" sits closer than
/// the two advances summed. The runtime summed them.
#[test]
fn kerning_pulls_a_kerned_pair_together() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let glyphs = text_layout::layout_box(&font, &shaper, "AV", style(100.0, Align::Left, 0.0));
    assert_eq!(glyphs.len(), 2);
    let unkerned = plain_advance(&font, 'A', 100.0);
    assert!(
        glyphs[1].x < unkerned - 1.0,
        "V should be kerned under A: {} vs unkerned {unkerned}",
        glyphs[1].x
    );

    // A pair the font does not kern keeps the plain advance.
    let plain = text_layout::layout_box(&font, &shaper, "HH", style(100.0, Align::Left, 0.0));
    assert_close(plain[1].x, plain_advance(&font, 'H', 100.0), 1e-3);
}

/// Standard ligatures and contextual forms are applied by default; whatever
/// the font substitutes, the shaped run is what the runtime draws.
#[test]
fn shaping_applies_the_fonts_substitutions() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    // Inter's `calt` turns the hyphen between capitals into a raised form.
    let shaped = text_layout::shape(&font, &shaper, "A-A", 40.0);
    let plain_hyphen = font.charmap().map('-').expect("hyphen").to_u32();
    assert_eq!(shaped.len(), 3);
    assert_ne!(
        shaped[1].id, plain_hyphen,
        "the contextual alternate should replace the plain hyphen"
    );
}

/// `TextAlign.justify`: every soft-wrapped line is stretched to the box by
/// widening its word gaps; the paragraph's last line stays left-aligned.
#[test]
fn justify_stretches_wrapped_lines_and_leaves_the_last_one_left() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let size = 20.0;
    let width = 120.0;
    let content = "HH HH HH HH HH HH";
    let justified =
        text_layout::layout_box(&font, &shaper, content, style(size, Align::Justify, width));
    let left = text_layout::layout_box(&font, &shaper, content, style(size, Align::Left, width));

    // Same glyphs, same lines: justify only moves them sideways.
    assert_eq!(justified.len(), left.len());
    let lines: Vec<f64> = {
        let mut ys: Vec<f64> = left.iter().map(|glyph| glyph.y).collect();
        ys.dedup();
        ys
    };
    assert!(lines.len() >= 2, "the text should wrap at {width}");

    let h = plain_advance(&font, 'H', size);
    for (index, y) in lines.iter().enumerate() {
        let on_line: Vec<_> = justified.iter().filter(|glyph| glyph.y == *y).collect();
        let left_line: Vec<_> = left.iter().filter(|glyph| glyph.y == *y).collect();
        assert_close(on_line[0].x, 0.0, 1e-9);
        let right_edge = on_line.last().unwrap().x + h;
        if index + 1 < lines.len() {
            assert_close(right_edge, width, 1e-6);
        } else {
            for (a, b) in on_line.iter().zip(&left_line) {
                assert_close(a.x, b.x, 1e-9);
            }
        }
    }

    // Left alignment wraps at the same place but leaves the ragged edge.
    let first_left_edge = left.iter().filter(|g| g.y == lines[0]).last().unwrap().x + h;
    assert!(first_left_edge < width - 1.0);
}

/// Text with a single line, or no box, is unchanged by Justify.
#[test]
fn justify_without_a_wrap_is_left() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let a = text_layout::layout_box(&font, &shaper, "Hi there", style(20.0, Align::Justify, 400.0));
    let b = text_layout::layout_box(&font, &shaper, "Hi there", style(20.0, Align::Left, 400.0));
    assert_eq!(a, b);
}

/// The editor's text on a path: each character advances by
/// `max(width, 0.35 em)` and is centred on the path at
/// `offset + cursor + advance / 2`, 2 units off the path, turned to the
/// tangent.
#[test]
fn glyphs_follow_a_straight_path_like_the_editor() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let size = 20.0;
    let asc = ascent(&font, size);
    let polyline = [(10.0, 50.0), (210.0, 50.0)];
    let glyphs = text_layout::layout_on_path(
        &font, &shaper, "Ai", size, asc, 20.0, false, &polyline,
    );
    assert_eq!(glyphs.len(), 2);

    let a = plain_advance(&font, 'A', size).max(size * 0.35);
    let i = plain_advance(&font, 'i', size).max(size * 0.35);
    // `i` is narrower than 0.35 em, so it takes the minimum advance.
    assert_close(i, size * 0.35, 1e-9);

    // Centre of A at 10 + 20 + a/2; its box starts half an advance back.
    assert_close(glyphs[0].x, 10.0 + 20.0, 1e-6);
    // Left of travel is up in a y-down space: 2 units above the line.
    assert_close(glyphs[0].y, 48.0 + asc - size, 1e-6);
    assert_close(glyphs[0].rotation, 0.0, 1e-12);
    assert_close(glyphs[1].x, 10.0 + 20.0 + a, 1e-6);

    // Flipped: 2 units below instead.
    let flipped = text_layout::layout_on_path(
        &font, &shaper, "Ai", size, asc, 20.0, true, &polyline,
    );
    assert_close(flipped[0].y - glyphs[0].y, 4.0, 1e-6);
}

/// A glyph past the end of the path is clamped to the end point, and the
/// cursor stops once it has run off the path — the editor's loop exactly.
#[test]
fn text_running_off_the_path_stops_like_the_editor() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let size = 20.0;
    let polyline = [(0.0, 0.0), (30.0, 0.0)];
    let glyphs = text_layout::layout_on_path(
        &font, &shaper, "HHHHHH", size, 0.0, 0.0, false, &polyline,
    );
    let h = plain_advance(&font, 'H', size);
    // Cursor after k glyphs is k*h; the loop breaks once it exceeds 30.
    let expected = (30.0 / h).floor() as usize + 1;
    assert_eq!(glyphs.len(), expected);
}

/// End to end: the exported `path_id` places the glyphs along the path node's
/// world-space curve, turned to its tangent, in world space.
#[test]
fn a_text_node_on_a_vertical_path_draws_rotated_glyphs_in_world_space() {
    let font_data = inter_regular();
    let bytes = build_path_text_doc(&font_data, "AB", 20.0, 10.0, false);
    let document = format::load(&bytes).expect("document should parse");
    let mut player = KinetoPlayer::load(bytes.clone()).expect("player should load");
    let frame = player.play().expect("frame should evaluate");

    let scene = build_render_scene(document, &frame);
    let command = scene
        .commands
        .iter()
        .find(|command| command.node_id == "label")
        .expect("the text draws");
    assert_eq!(command.parent, kineto_engine::hierarchy::IDENTITY);
    assert_close(command.transform.x, 0.0, 1e-12);
    let RenderShape::Text { glyphs, .. } = &command.shape else {
        panic!("expected text");
    };
    assert_eq!(glyphs.len(), 2);

    let font = FontRef::new(&font_data).expect("font");
    let size = 20.0;
    let asc = ascent(&font, size);
    let a = plain_advance(&font, 'A', size).max(size * 0.35);
    // The path runs straight down x = 100 from y = 20 (node at (100, 20)).
    // Tangent (0, 1): angle π/2. The editor's normal is (-ty, tx) = (-1, 0),
    // scaled by -2 when not flipped, so the baseline point sits at x = 102.
    let centre_y = 20.0 + 10.0 + a / 2.0;
    let (lx, ly) = (-a / 2.0, asc - size);
    // Rotating (lx, ly) by π/2 gives (-ly, lx).
    assert_close(glyphs[0].x, 102.0 - ly, 1e-6);
    assert_close(glyphs[0].y, centre_y + lx, 1e-6);
    assert_close(glyphs[0].rotation, std::f64::consts::FRAC_PI_2, 1e-9);
    assert!(glyphs[1].y > glyphs[0].y, "B follows A down the path");
}

/// A `path_id` that names no path falls back to box text, as in the editor.
#[test]
fn a_missing_path_falls_back_to_box_text() {
    let font_data = inter_regular();
    let bytes = build_path_text_doc(&font_data, "AB", 20.0, 10.0, true);
    let document = format::load(&bytes).expect("document should parse");
    let mut player = KinetoPlayer::load(bytes.clone()).expect("player should load");
    let frame = player.play().expect("frame should evaluate");
    let scene = build_render_scene(document, &frame);
    let command = scene
        .commands
        .iter()
        .find(|command| command.node_id == "label")
        .expect("the text draws");
    let RenderShape::Text { glyphs, .. } = &command.shape else {
        panic!("expected text");
    };
    assert_close(glyphs[0].x, 0.0, 1e-9);
    assert_close(glyphs[0].rotation, 0.0, 1e-12);
    assert_close(command.transform.x, 5.0, 1e-9);
}

fn build_path_text_doc(
    font: &[u8],
    content: &str,
    size: f32,
    offset: f32,
    dangling: bool,
) -> Vec<u8> {
    let mut fbb = flatbuffers::FlatBufferBuilder::with_capacity(1 << 20);

    let points: Vec<_> = [(0.0f32, 0.0f32), (0.0, 200.0)]
        .iter()
        .map(|&(x, y)| {
            PathNodeFBV2::create(
                &mut fbb,
                &PathNodeFBV2Args {
                    anchor_x: x,
                    anchor_y: y,
                    ..Default::default()
                },
            )
        })
        .collect();
    let points = fbb.create_vector(&points);
    let path = Path::create(
        &mut fbb,
        &PathArgs {
            nodes_v2: Some(points),
            closed: false,
            ..Default::default()
        },
    );
    let path_node = node(&mut fbb, "rail", 100.0, 20.0, Component::Path, path.as_union_value());

    let content = fbb.create_string(content);
    let family = fbb.create_string("Inter");
    let path_id = fbb.create_string(if dangling { "nowhere" } else { "rail" });
    let colour = Color::new(255, 255, 255, 255);
    let text = Text::create(
        &mut fbb,
        &TextArgs {
            content: Some(content),
            font_family: Some(family),
            font_size: size,
            font_weight: 400,
            color: Some(&colour),
            align: TextAlign::Left,
            width: 200.0,
            height: 40.0,
            path_id: Some(path_id),
            path_offset: offset,
            path_flip: false,
            ..Default::default()
        },
    );
    let text_node = node(&mut fbb, "label", 5.0, 7.0, Component::Text, text.as_union_value());
    let nodes = fbb.create_vector(&[path_node, text_node]);

    let face_family = fbb.create_string("Inter");
    let data = fbb.create_vector(font);
    let face = FontFace::create(
        &mut fbb,
        &FontFaceArgs {
            family: Some(face_family),
            weight: 400,
            italic: false,
            data: Some(data),
        },
    );
    let faces = fbb.create_vector(&[face]);
    let name = fbb.create_string("Path Text Fixture");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            name: Some(name),
            canvas_width: 300.0,
            canvas_height: 300.0,
            nodes: Some(nodes),
            fonts: Some(faces),
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn node<'a>(
    fbb: &mut flatbuffers::FlatBufferBuilder<'a>,
    id: &'static str,
    x: f32,
    y: f32,
    component_type: Component,
    component: flatbuffers::WIPOffset<flatbuffers::UnionWIPOffset>,
) -> flatbuffers::WIPOffset<Node<'a>> {
    let transform = Transform::create(
        fbb,
        &TransformArgs {
            x,
            y,
            scale_x: 1.0,
            scale_y: 1.0,
            ..Default::default()
        },
    );
    let id = fbb.create_string(id);
    Node::create(
        fbb,
        &NodeArgs {
            id: Some(id),
            name: Some(id),
            component_type,
            component: Some(component),
            transform: Some(transform),
            visible: true,
            opacity: 1.0,
            ..Default::default()
        },
    )
}

/// An auto-sized box is as wide as its text was when it was measured. Text
/// that an animation makes wider than that stays on its line.
#[test]
fn only_a_wrap_width_breaks_a_line() {
    let data = inter_regular();
    let font = FontRef::new(&data).expect("font");
    let shaper = harfrust::ShaperData::new(&font);
    let auto = BoxStyle {
        wrap: 0.0,
        ..style(20.0, Align::Left, 30.0)
    };
    let glyphs = text_layout::layout_box(&font, &shaper, "Hi there", auto);
    assert!(glyphs.iter().all(|glyph| glyph.y == glyphs[0].y));
    let fixed = text_layout::layout_box(
        &font,
        &shaper,
        "Hi there",
        style(20.0, Align::Left, 30.0),
    );
    assert!(fixed.last().unwrap().y > fixed[0].y);
}
