//! Files that used to crash or freeze whatever opened them.
//!
//! Each test builds the damage by hand. A file is either refused at load, with a
//! reason, or plays; what it never does is panic, overflow the stack or fail to
//! return. `tests/mutated_files.rs` looks for the ones nobody thought of.

use std::path::{Path, PathBuf};

use flatbuffers::{FlatBufferBuilder, UnionWIPOffset, WIPOffset};
use kineto_engine::format::generated::kineto as k;
use kineto_engine::format::LoadError;
use kineto_engine::player::KinetoPlayer;
use kineto_engine::render::{build_render_scene, RenderScene};

type Fbb = FlatBufferBuilder<'static>;

#[derive(Default)]
struct Doc {
    fbb: Fbb,
    nodes: Vec<WIPOffset<k::Node<'static>>>,
    bones: Vec<WIPOffset<k::Bone<'static>>>,
    constraints: Vec<WIPOffset<k::Constraint<'static>>>,
    animations: Vec<WIPOffset<k::Animation<'static>>>,
    fonts: Vec<WIPOffset<k::FontFace<'static>>>,
}

struct Rect {
    width: f32,
    height: f32,
    dashes: Vec<f32>,
    trim_end: f32,
    corner_radius: f32,
}

const RECT: Rect =
    Rect { width: 50.0, height: 50.0, dashes: Vec::new(), trim_end: 1.0, corner_radius: 0.0 };

impl Doc {
    fn node(&mut self, id: &str, kind: k::Component, component: WIPOffset<UnionWIPOffset>) {
        let transform = k::Transform::create(&mut self.fbb, &k::TransformArgs::default());
        let id = self.fbb.create_string(id);
        let node = k::Node::create(
            &mut self.fbb,
            &k::NodeArgs {
                id: Some(id),
                name: Some(id),
                component_type: kind,
                component: Some(component),
                transform: Some(transform),
                ..Default::default()
            },
        );
        self.nodes.push(node);
    }

    fn rect(&mut self, id: &str, rect: Rect) {
        let geometry = k::Rectangle::create(
            &mut self.fbb,
            &k::RectangleArgs {
                width: rect.width,
                height: rect.height,
                corner_radius: rect.corner_radius,
            },
        );
        let color = k::Color::new(1, 2, 3, 255);
        let solid = k::SolidFill::create(
            &mut self.fbb,
            &k::SolidFillArgs { color: Some(&color), opacity: 1.0 },
        );
        let fill = k::FillV2::create(
            &mut self.fbb,
            &k::FillV2Args {
                kind_type: k::FillKind::SolidFill,
                kind: Some(solid.as_union_value()),
            },
        );
        let dashes = self.fbb.create_vector(&rect.dashes);
        let stroke = k::Stroke::create(
            &mut self.fbb,
            &k::StrokeArgs {
                color: Some(&color),
                width: 2.0,
                dash_array: Some(dashes),
                trim_end: rect.trim_end,
                ..Default::default()
            },
        );
        let shape = k::Shape::create(
            &mut self.fbb,
            &k::ShapeArgs {
                geometry_type: k::Geometry::Rectangle,
                geometry: Some(geometry.as_union_value()),
                fill_v2: Some(fill),
                stroke: Some(stroke),
                ..Default::default()
            },
        );
        self.node(id, k::Component::Shape, shape.as_union_value());
    }

    fn group(&mut self, id: &str, children: &[&str], mask: Option<&str>) {
        let children: Vec<_> = children.iter().map(|id| self.fbb.create_string(id)).collect();
        let child_ids = self.fbb.create_vector(&children);
        let mask_child_id = mask.map(|id| self.fbb.create_string(id));
        let group = k::Group::create(
            &mut self.fbb,
            &k::GroupArgs {
                child_ids: Some(child_ids),
                mask_child_id,
                solo_child_id: None,
            },
        );
        self.node(id, k::Component::Group, group.as_union_value());
    }

    fn image(&mut self, id: &str, png: &[u8]) {
        let png = self.fbb.create_vector(png);
        let image = k::Image::create(
            &mut self.fbb,
            &k::ImageArgs { width: 10.0, height: 10.0, png_data: Some(png) },
        );
        self.node(id, k::Component::Image, image.as_union_value());
    }

    fn text(&mut self, id: &str, content: &str) {
        let content = self.fbb.create_string(content);
        let family = self.fbb.create_string("Test");
        let text = k::Text::create(
            &mut self.fbb,
            &k::TextArgs {
                content: Some(content),
                font_family: Some(family),
                width: 100.0,
                height: 20.0,
                ..Default::default()
            },
        );
        self.node(id, k::Component::Text, text.as_union_value());
    }

    fn font(&mut self, data: &[u8]) {
        let family = self.fbb.create_string("Test");
        let data = self.fbb.create_vector(data);
        let font = k::FontFace::create(
            &mut self.fbb,
            &k::FontFaceArgs { family: Some(family), data: Some(data), ..Default::default() },
        );
        self.fonts.push(font);
    }

    fn bone(&mut self, id: &str, parent: Option<&str>, rotation: (f32, f32)) {
        let id = self.fbb.create_string(id);
        let parent_id = parent.map(|id| self.fbb.create_string(id));
        let bone = k::Bone::create(
            &mut self.fbb,
            &k::BoneArgs {
                id: Some(id),
                parent_id,
                min_rotation: rotation.0,
                max_rotation: rotation.1,
                ..Default::default()
            },
        );
        self.bones.push(bone);
    }

    fn distance(&mut self, id: &str, constrained: &str, source: &str, range: (f32, f32)) {
        let id = self.fbb.create_string(id);
        let constrained_id = self.fbb.create_string(constrained);
        let source_id = self.fbb.create_string(source);
        let constraint = k::Constraint::create(
            &mut self.fbb,
            &k::ConstraintArgs {
                id: Some(id),
                kind: k::ConstraintKind::Distance,
                constrained_id: Some(constrained_id),
                source_id: Some(source_id),
                min_distance: range.0,
                max_distance: range.1,
                ..Default::default()
            },
        );
        self.constraints.push(constraint);
    }

    /// A clip that moves `target` along x through `keys` of (time, value).
    fn clip(&mut self, target: &str, duration: f32, mode: k::LoopMode, keys: &[(f32, f32)]) {
        let keys: Vec<_> = keys
            .iter()
            .map(|(time, value)| {
                let id = self.fbb.create_string("key");
                k::KFKeyframe::create(
                    &mut self.fbb,
                    &k::KFKeyframeArgs {
                        id: Some(id),
                        time: *time,
                        scalar_value: *value,
                        ..Default::default()
                    },
                )
            })
            .collect();
        let keyframes = self.fbb.create_vector(&keys);
        let id = self.fbb.create_string("clip");
        let target = self.fbb.create_string(target);
        let track = k::KFTrack::create(
            &mut self.fbb,
            &k::KFTrackArgs {
                id: Some(id),
                target_node_id: Some(target),
                property: k::AnimatedPropertyKind::PositionX,
                keyframes: Some(keyframes),
            },
        );
        let tracks = self.fbb.create_vector(&[track]);
        let clip = k::Animation::create(
            &mut self.fbb,
            &k::AnimationArgs {
                id: Some(id),
                name: Some(id),
                duration,
                tracks: Some(tracks),
                loop_: mode != k::LoopMode::OneShot,
                loop_mode: mode,
                ..Default::default()
            },
        );
        self.animations.push(clip);
    }

    fn finish(mut self) -> Vec<u8> {
        let fbb = &mut self.fbb;
        let name = fbb.create_string("Damaged");
        let nodes = fbb.create_vector(&self.nodes);
        let bones = fbb.create_vector(&self.bones);
        let constraints = fbb.create_vector(&self.constraints);
        let animations = fbb.create_vector(&self.animations);
        let fonts = fbb.create_vector(&self.fonts);
        let document = k::Document::create(
            fbb,
            &k::DocumentArgs {
                name: Some(name),
                nodes: Some(nodes),
                bones: Some(bones),
                constraints: Some(constraints),
                animations: Some(animations),
                fonts: Some(fonts),
                ..Default::default()
            },
        );
        k::finish_document_buffer(fbb, document);
        fbb.finished_data().to_vec()
    }
}

/// Why `bytes` was refused as damaged.
fn refusal(bytes: Vec<u8>) -> String {
    match KinetoPlayer::load(bytes) {
        Err(LoadError::Invalid(reason)) => reason,
        Err(other) => panic!("refused for another reason: {other}"),
        Ok(_) => panic!("the file was accepted"),
    }
}

/// Plays a few frames, the way a host does, and returns the last scene.
fn play(bytes: Vec<u8>) -> RenderScene {
    let mut player = KinetoPlayer::load(bytes).expect("the file should load");
    player.play().expect("play");
    for dt in [0.0, 0.016, 1.0, 10_000.0] {
        player.advance(dt).expect("advance");
    }
    let frame = player.current_frame().expect("frame");
    build_render_scene(player.document().expect("document"), &frame)
}

#[test]
fn a_bone_that_is_its_own_ancestor_is_refused() {
    let mut doc = Doc::default();
    doc.bone("a", Some("b"), (-3.0, 3.0));
    doc.bone("b", Some("a"), (-3.0, 3.0));
    assert!(refusal(doc.finish()).contains("its own ancestor"));
}

/// The solver recursed once per bone, so a long chain overflowed the stack.
#[test]
fn a_very_long_bone_chain_plays_on_a_small_stack() {
    let mut doc = Doc::default();
    let ids: Vec<String> = (0..20_000).map(|i| format!("b{i}")).collect();
    for i in (0..ids.len()).rev() {
        let parent = i.checked_sub(1).map(|i| ids[i].as_str());
        doc.bone(&ids[i], parent, (-3.0, 3.0));
    }
    let bytes = doc.finish();
    std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(move || play(bytes))
        .unwrap()
        .join()
        .expect("the chain should solve");
}

#[test]
fn limits_the_wrong_way_round_are_refused() {
    let mut doc = Doc::default();
    doc.bone("a", None, (1.0, -1.0));
    assert!(refusal(doc.finish()).contains("minimum rotation"));

    let mut doc = Doc::default();
    doc.rect("a", RECT);
    doc.rect("b", RECT);
    doc.distance("c", "a", "b", (100.0, 1.0));
    assert!(refusal(doc.finish()).contains("minimum distance"));
}

#[test]
fn numbers_that_are_not_numbers_are_refused() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
        let mut doc = Doc::default();
        doc.rect("a", Rect { width: bad, ..RECT });
        assert!(refusal(doc.finish()).contains("width"), "{bad}");

        let mut doc = Doc::default();
        doc.rect("a", RECT);
        doc.clip("a", 1.0, k::LoopMode::Loop, &[(0.0, 0.0), (bad, 1.0)]);
        assert!(refusal(doc.finish()).contains("time"), "{bad}");
    }
}

#[test]
fn odd_durations_and_unordered_keys_play() {
    let modes = [k::LoopMode::OneShot, k::LoopMode::Loop, k::LoopMode::PingPong];
    for mode in modes {
        for duration in [-5.0, 0.0, 1e-30, 1.0] {
            let mut doc = Doc::default();
            doc.rect("a", RECT);
            doc.clip("a", duration, mode, &[(0.9, 1.0), (0.1, 5.0), (0.1, 3.0), (-4.0, 2.0)]);
            play(doc.finish());
        }
    }
}

#[test]
fn a_host_that_passes_nonsense_times_and_points_is_survived() {
    let modes = [k::LoopMode::OneShot, k::LoopMode::Loop, k::LoopMode::PingPong];
    for mode in modes {
        let mut doc = Doc::default();
        doc.rect("a", RECT);
        doc.clip("a", 1.0, mode, &[(0.0, 0.0), (1.0, 1.0)]);
        let mut player = KinetoPlayer::load(doc.finish()).unwrap();
        player.play().unwrap();
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, -1.0] {
            player.advance(bad).unwrap();
            player.pointer_moved(bad, bad).unwrap();
            player.hit_test_document_point(bad, bad).unwrap();
        }
        // It still plays afterwards.
        let frame = player.advance(0.25).unwrap();
        assert!(frame.node_overrides["a"].scalar("positionX").unwrap().is_finite());
    }
}

/// `levels` masked groups, each the mask of the one around it. Every level is
/// drawn as artwork and as a mask, so the work doubles each time.
fn nested_masks(levels: usize) -> Vec<u8> {
    let mut doc = Doc::default();
    doc.rect("g0", RECT);
    for level in 1..=levels {
        let (inner, art) = (format!("g{}", level - 1), format!("a{level}"));
        doc.rect(&art, RECT);
        doc.group(&format!("g{level}"), &[&inner, &art], Some(&inner));
    }
    doc.finish()
}

#[test]
fn masks_inside_masks_draw_up_to_a_limit() {
    assert_eq!(play(nested_masks(8)).masks.len(), 8);
    assert!(refusal(nested_masks(28)).contains("masks"));
}

#[test]
fn groups_nested_without_end_are_refused() {
    let mut doc = Doc::default();
    doc.rect("g0", RECT);
    for level in 1..=5_000 {
        doc.group(&format!("g{level}"), &[&format!("g{}", level - 1)], None);
    }
    assert!(refusal(doc.finish()).contains("deep"));

    let mut doc = Doc::default();
    doc.group("a", &["b"], None);
    doc.group("b", &["a"], None);
    assert!(refusal(doc.finish()).contains("contains itself"));
}

#[test]
fn groups_that_share_their_children_are_refused() {
    let mut doc = Doc::default();
    let ids: Vec<String> = (0..200).map(|i| format!("r{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    for id in &ids {
        doc.rect(id, RECT);
    }
    for i in 0..200 {
        doc.group(&format!("g{i}"), &ids, None);
    }
    assert!(refusal(doc.finish()).contains("children"));
}

/// Forty bytes that claim to be a 16 GB image.
#[test]
fn a_png_that_claims_an_enormous_size_is_refused() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(65_535u32.to_be_bytes());
    png.extend(65_535u32.to_be_bytes());
    png.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut doc = Doc::default();
    doc.image("photo", &png);
    assert!(refusal(doc.finish()).contains("too large"));
}

#[test]
fn a_png_that_is_no_png_draws_nothing() {
    let mut doc = Doc::default();
    doc.image("photo", b"not a png");
    doc.rect("a", RECT);
    let ids: Vec<_> = play(doc.finish()).commands.into_iter().map(|c| c.node_id).collect();
    assert_eq!(ids, ["a"]);
}

/// Curve code does not return on numbers this large, and animation can produce
/// them from a file whose own numbers pass.
#[test]
fn a_node_far_beyond_any_artboard_is_not_drawn() {
    let mut doc = Doc::default();
    doc.rect("huge", Rect { width: 1e11, trim_end: 0.5, ..RECT });
    doc.rect("thrown", RECT);
    doc.clip("thrown", 1.0, k::LoopMode::OneShot, &[(0.0, 1e11), (1.0, 1e11)]);
    // A pill drawn with "as round as possible" is not damage.
    doc.rect("fine", Rect { corner_radius: 1e9, ..RECT });
    let ids: Vec<_> = play(doc.finish()).commands.into_iter().map(|c| c.node_id).collect();
    assert_eq!(ids, ["fine"]);
}

#[test]
fn a_dash_pattern_that_cannot_be_drawn_becomes_a_solid_line() {
    let dashes = |pattern: &[f32]| {
        let mut doc = Doc::default();
        doc.rect("a", Rect { dashes: pattern.to_vec(), ..RECT });
        play(doc.finish()).commands[0].stroke.as_ref().unwrap().dash_array.clone()
    };
    assert_eq!(dashes(&[4.0, 2.0]), [4.0, 2.0]);
    assert_eq!(dashes(&[0.0, 0.0]), [0.0; 0]);
    assert_eq!(dashes(&[-4.0, 6.0]), [0.0; 0]);
    assert_eq!(dashes(&[1e-6, 1e-6]), [0.0; 0]);
}

#[test]
fn all_dashes_of_a_frame_share_a_limit() {
    let mut doc = Doc::default();
    for i in 0..100 {
        // 40,000 dashes each: fine alone, not a hundred times over.
        doc.rect(&format!("r{i}"), Rect { dashes: vec![0.005, 0.005], ..RECT });
    }
    let dashed = play(doc.finish())
        .commands
        .iter()
        .filter(|c| !c.stroke.as_ref().unwrap().dash_array.is_empty())
        .count();
    assert_eq!(dashed, 6);
}

/// Sorting constraints compared every id with every other on each pass, so a
/// ring of a thousand took minutes per frame.
#[test]
fn a_ring_of_constraints_settles() {
    let mut doc = Doc::default();
    let ids: Vec<String> = (0..1_000).map(|i| format!("r{i}")).collect();
    for id in &ids {
        doc.rect(id, RECT);
    }
    for (i, id) in ids.iter().enumerate() {
        doc.distance(&format!("c{i}"), id, &ids[(i + 1) % ids.len()], (0.0, 10.0));
    }
    play(doc.finish());
}

/// A GSUB table with one ligature lookup whose subtables, sets and ligatures
/// all point at the same few bytes.
fn font_with_overlapping_ligatures() -> Vec<u8> {
    let mut gsub: Vec<u8> = Vec::new();
    let put = |out: &mut Vec<u8>, values: &[u16]| {
        for value in values {
            out.extend(value.to_be_bytes());
        }
    };
    // Header: version 1.0, script list, feature list, lookup list.
    put(&mut gsub, &[1, 0, 10, 12, 14]);
    put(&mut gsub, &[0]); // no scripts
    put(&mut gsub, &[0]); // no features
    put(&mut gsub, &[1, 4]); // one lookup, 4 bytes on
    let subtables = 2_000u16;
    let subtable_at = 6 + 2 * subtables;
    put(&mut gsub, &[4, 0, subtables]); // ligature lookup
    put(&mut gsub, &vec![subtable_at; usize::from(subtables)]);
    let sets = 2_000u16;
    let set_at = 6 + 2 * sets;
    put(&mut gsub, &[1, set_at, sets]); // format, coverage, set count
    put(&mut gsub, &vec![set_at; usize::from(sets)]);
    put(&mut gsub, &[2_000]); // ligatures in the one set
    put(&mut gsub, &vec![2; 2_000]);

    let mut font: Vec<u8> = Vec::new();
    font.extend(0x0001_0000u32.to_be_bytes());
    put(&mut font, &[1, 16, 0, 0]);
    font.extend(b"GSUB");
    font.extend(0u32.to_be_bytes());
    font.extend(28u32.to_be_bytes());
    font.extend((gsub.len() as u32).to_be_bytes());
    font.extend(gsub);
    font
}

#[test]
fn a_font_whose_tables_overlap_is_refused() {
    let mut doc = Doc::default();
    doc.font(&font_with_overlapping_ligatures());
    doc.text("t", "office");
    assert!(refusal(doc.finish()).contains("font"));
}

#[test]
fn a_font_that_is_no_font_draws_no_text() {
    let mut doc = Doc::default();
    doc.font(b"not a font");
    doc.text("t", "office");
    play(doc.finish());
}

fn documents(under: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(under).into_iter().flatten().flatten() {
        let path = entry.path();
        // Links are not followed: a built Flutter example links to its plugin,
        // and the plugin holds the example.
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            documents(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "kvk") {
            found.push(path);
        }
    }
}

/// The checks must not refuse anything the exporter writes.
#[test]
fn every_document_in_the_repository_still_plays() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    documents(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"), &mut found);
    for folder in ["assets", "artifacts/onboarding_poc", "runtimes", "packages", "examples"] {
        documents(&root.join(folder), &mut found);
    }
    assert!(found.len() >= 20, "only {} documents found", found.len());
    for path in found {
        let bytes = std::fs::read(&path).unwrap();
        if let Err(error) = KinetoPlayer::load(bytes.clone()) {
            panic!("{}: {error}", path.display());
        }
        play(bytes);
    }
}
