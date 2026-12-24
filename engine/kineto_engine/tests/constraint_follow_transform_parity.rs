//! Follow Path and Transform constraint parity (runtime parity plan, part D).
//!
//! The editor solves both kinds (`constraint_solver.dart`) and writes the
//! poses it reaches into `test/fixtures/constraints/
//! follow_transform_constraints.txt`. This reads the same `.kvk`, runs the
//! runtime's solver on artwork and on the rig, and requires the two to agree.
//!
//! Regenerate both fixtures with
//! `KINETO_UPDATE_FIXTURES=1 flutter test test/tool/constraint_follow_transform_fixture_test.dart`.

use std::collections::HashMap;

use kineto_engine::animation::timeline_eval::PropertyValue;
use kineto_engine::animation::NodeOverrides;
use kineto_engine::bones::constraints::{solve_bone_constraints, solve_shape_constraints};
use kineto_engine::bones::fk_solver::{bones_from_document, solve_fk};

const EXPECTED: &str =
    include_str!("../../../test/fixtures/constraints/follow_transform_constraints.txt");
const KVK: &[u8] = include_bytes!("fixtures/constraint_follow_transform.kvk");

#[derive(Debug)]
struct Pose {
    kind: String,
    id: String,
    x: f64,
    y: f64,
    rotation: f64,
    scale_x: f64,
    scale_y: f64,
}

fn expected() -> Vec<Pose> {
    EXPECTED
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let n = |i: usize| parts[i].parse::<f64>().unwrap();
            Pose {
                kind: parts[0].to_owned(),
                id: parts[1].to_owned(),
                x: n(2),
                y: n(3),
                rotation: n(4),
                scale_x: n(5),
                scale_y: n(6),
            }
        })
        .collect()
}

fn assert_pose(want: &Pose, got: (f64, f64, f64, f64, f64)) {
    // A tenth of a pixel: f32 storage in the package, nothing an eye sees.
    let tolerance = 0.1;
    assert!(
        (got.0 - want.x).abs() < tolerance && (got.1 - want.y).abs() < tolerance,
        "{} {}: runtime ({:.4}, {:.4}) != editor ({:.4}, {:.4})",
        want.kind,
        want.id,
        got.0,
        got.1,
        want.x,
        want.y
    );
    assert!(
        (got.2 - want.rotation).abs() < 1e-3,
        "{} {}: rotation {:.4} != {:.4}",
        want.kind,
        want.id,
        got.2,
        want.rotation
    );
    assert!(
        (got.3 - want.scale_x).abs() < 1e-3 && (got.4 - want.scale_y).abs() < 1e-3,
        "{} {}: scale ({:.4}, {:.4}) != ({:.4}, {:.4})",
        want.kind,
        want.id,
        got.3,
        got.4,
        want.scale_x,
        want.scale_y
    );
}

#[test]
fn shapes_follow_paths_and_copy_transforms_where_the_editor_puts_them() {
    let document = kineto_engine::format::load(KVK).unwrap();
    let solved = solve_shape_constraints(&document, &HashMap::new(), &HashMap::new());

    let nodes: Vec<_> = expected()
        .into_iter()
        .filter(|p| p.kind == "node")
        .collect();
    assert_eq!(nodes.len(), 7, "the fixture table lost rows");
    for want in &nodes {
        let got = solved
            .get(&want.id)
            .unwrap_or_else(|| panic!("the runtime posed nothing for {}", want.id));
        assert_pose(want, (got.x, got.y, got.rotation, got.scale_x, got.scale_y));
    }
}

#[test]
fn bones_follow_paths_and_copy_transforms_where_the_editor_puts_them() {
    let document = kineto_engine::format::load(KVK).unwrap();
    let mut fk = solve_fk(&bones_from_document(&document));
    solve_bone_constraints(&document, &mut fk, &HashMap::new(), &HashMap::new());

    let bones: Vec<_> = expected()
        .into_iter()
        .filter(|p| p.kind == "bone")
        .collect();
    assert_eq!(bones.len(), 2, "the fixture table lost rows");
    for want in &bones {
        let m = fk
            .get(&want.id)
            .unwrap_or_else(|| panic!("no bone {}", want.id));
        let got = (
            m[12],
            m[13],
            m[1].atan2(m[0]),
            (m[0] * m[0] + m[1] * m[1]).sqrt(),
            (m[4] * m[4] + m[5] * m[5]).sqrt(),
        );
        assert_pose(want, got);
    }
}

/// An animated path carries its rider: the path's world transform is read
/// this frame, not from the file.
#[test]
fn a_moving_path_carries_its_rider() {
    let document = kineto_engine::format::load(KVK).unwrap();
    let still = solve_shape_constraints(&document, &HashMap::new(), &HashMap::new());

    let mut moved: HashMap<String, NodeOverrides> = HashMap::new();
    moved
        .entry("track".to_string())
        .or_default()
        .values
        .insert("positionX", PropertyValue::Scalar(130.0));
    let carried = solve_shape_constraints(&document, &HashMap::new(), &moved);

    let dx = carried["rider"].x - still["rider"].x;
    assert!((dx - 30.0).abs() < 1e-6, "rider moved {dx}, path moved 30");
}

/// Strength and offset are animatable on the constrained object, as for Aim.
#[test]
fn strength_and_offset_tracks_drive_a_follow_path() {
    let document = kineto_engine::format::load(KVK).unwrap();

    let mut weak: HashMap<String, NodeOverrides> = HashMap::new();
    weak.entry("rider".to_string())
        .or_default()
        .values
        .insert("constraintStrength", PropertyValue::Scalar(0.0));
    let none = solve_shape_constraints(&document, &HashMap::new(), &weak);
    assert!((none["rider"].x - 50.0).abs() < 1e-6);
    assert!((none["rider"].y - 50.0).abs() < 1e-6);
    assert!(none["rider"].rotation.abs() < 1e-9);

    // Offset 0 is the path's first anchor, which is the path's origin.
    let mut start: HashMap<String, NodeOverrides> = HashMap::new();
    start
        .entry("rider".to_string())
        .or_default()
        .values
        .insert("constraintOffset", PropertyValue::Scalar(0.0));
    let at_start = solve_shape_constraints(&document, &HashMap::new(), &start);
    // The rider is a 20x20 box placed by its centre.
    let rider = at_start["rider"];
    let centre = (
        rider.x + 10.0 * rider.rotation.cos() - 10.0 * rider.rotation.sin(),
        rider.y + 10.0 * rider.rotation.sin() + 10.0 * rider.rotation.cos(),
    );
    assert!(
        (centre.0 - 100.0).abs() < 1e-3 && (centre.1 - 200.0).abs() < 1e-3,
        "offset 0 should sit on the path's first anchor, got {centre:?}"
    );
}
