//! Follows Rig and World IK targets pose where the editor puts them
//! (issue #336). The table is written by the editor's own frame evaluation in
//! `test/tool/ik_carrier_parity_fixture_test.dart`.

use kineto_engine::player::{EvaluatedFrame, KinetoPlayer};

const FIXTURE: &[u8] = include_bytes!("fixtures/ik_carrier_parity.kvk");
const TABLE: &str = include_str!("../../../test/fixtures/constraints/ik_carrier_parity.txt");

/// Keyframes travel as f32 and the table holds four decimals; this is a
/// hundredth of a pixel over a 600 pixel canvas.
const TOLERANCE: f64 = 0.01;

#[test]
fn targets_and_bones_match_the_editor() {
    let mut player = KinetoPlayer::load(FIXTURE.to_vec()).expect("fixture loads");
    let mut frame: Option<EvaluatedFrame> = None;
    let mut checked = 0;

    for line in TABLE.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts[0] == "time" {
            frame = Some(player.seek(parts[1].parse().unwrap()).expect("frame"));
            continue;
        }
        let frame = frame.as_ref().expect("a time line comes first");
        let want: Vec<f64> = parts[2..].iter().map(|v| v.parse().unwrap()).collect();
        let got = if parts[0] == "target" {
            let target = frame.ik_targets.iter().find(|t| t.id == parts[1]).unwrap();
            vec![target.position.x, target.position.y]
        } else {
            let m = &frame.fk[parts[1]];
            vec![m[0], m[1], m[4], m[5], m[12], m[13]]
        };
        for (g, w) in got.iter().zip(&want) {
            assert!(
                (g - w).abs() < TOLERANCE,
                "at {}: got {got:?}, the editor has {line}",
                frame.current_time
            );
        }
        checked += 1;
    }
    assert_eq!(checked, 16 * 10);
}
