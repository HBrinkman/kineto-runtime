//! Transitions land on the editor's own numbers (issues #382, #391, #392).
//!
//! Replays `transition_parity.kvk` against the table the Logic preview wrote
//! (`test/tool/transition_parity_fixture_test.dart`): same frames, same host
//! input, at 30, 60 and 120 fps.

use std::collections::BTreeMap;

use kineto_engine::player::KinetoPlayer;

const FIXTURE: &[u8] = include_bytes!("fixtures/transition_parity.kvk");
const TABLE: &str = include_str!("../../../test/fixtures/layers/transition_parity.txt");
const MACHINE: &str = "sm";

/// Durations and key times travel as f32; positions run to a few hundred.
const TOLERANCE: f64 = 1e-3;

#[test]
fn every_frame_matches_the_editors_preview() {
    let mut player: Option<(KinetoPlayer, f64)> = None;
    let mut checked = 0;

    for line in TABLE.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts[0] == "run" {
            let mut fresh = KinetoPlayer::load(FIXTURE.to_vec()).expect("fixture loads");
            fresh.play().expect("plays");
            player = Some((fresh, 1.0 / parts[1].parse::<f64>().unwrap()));
            continue;
        }
        let (player, dt) = player.as_mut().expect("a run line comes first");
        match parts[0] {
            "number" => player
                .set_number(MACHINE, parts[1], parts[2].parse().unwrap())
                .expect("number input"),
            "trigger" => player.set_trigger(MACHINE, parts[1]).expect("trigger input"),
            "frame" => {
                let frame = player.advance(*dt).expect("frame");
                let at = format!("dt {dt:.5} {line}");
                assert_eq!(player.active_state(MACHINE), Some(parts[2]), "{at}");
                if let Some(running) = player.active_transition(MACHINE) {
                    assert_eq!(running, parts[3], "{at}");
                }
                let (_, pose) = line.split_once(" : ").expect("pose column");
                let want: BTreeMap<&str, f64> = pose
                    .split_whitespace()
                    .map(|pair| pair.split_once('=').expect("key=value"))
                    .map(|(key, value)| (key, value.parse().unwrap()))
                    .collect();
                let got = &frame.node_overrides["box"];
                let mut keys: Vec<&str> = got.values.keys().copied().collect();
                keys.sort_unstable();
                assert_eq!(keys, want.keys().copied().collect::<Vec<_>>(), "{at}");
                for (key, value) in want {
                    let actual = got.scalar(key).unwrap();
                    assert!(
                        (actual - value).abs() < TOLERANCE,
                        "{key} is {actual}, the editor has {value}: {at}"
                    );
                }
                checked += 1;
            }
            other => panic!("unknown row {other}"),
        }
    }
    assert!(checked > 900, "only {checked} frames checked");
}
