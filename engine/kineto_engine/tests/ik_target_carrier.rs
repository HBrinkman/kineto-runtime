use std::f32::consts::FRAC_PI_2;

use flatbuffers::FlatBufferBuilder;
use kineto_engine::format::generated::kineto::{
    finish_document_buffer, AnimatedPropertyKind as Property, Animation, AnimationArgs, Bone,
    BoneArgs, Component, Document, DocumentArgs, Group, GroupArgs, IkChain, IkChainArgs,
    IkSolverKind, IkTarget, IkTargetArgs, InputBinding, InputBindingArgs, InputKind, KFKeyframe,
    KFKeyframeArgs, KFTrack, KFTrackArgs, KeyframeInterpolationKind, ListenerEventKind, Node,
    NodeArgs, StateMachine, StateMachineArgs, StateMachineInput, StateMachineInputArgs,
};
use kineto_engine::player::{EvaluatedFrame, KinetoPlayer};

const CLIP_ID: &str = "turn-hips";
const TARGET_ID: &str = "foot-target";
const TOLERANCE: f64 = 0.001;

fn build_legacy_rig() -> Vec<u8> {
    build_rig(Rig::default())
}

#[derive(Default)]
struct Rig<'a> {
    world: Option<bool>,
    setup_rotation: f32,
    turn: Option<f32>,
    extra_tracks: &'a [(&'a str, Property, f32)],
    target_root: Option<&'a str>,
    thigh_parent: Option<&'a str>,
    thigh_x: f32,
    rig_group: Option<&'a str>,
    target_group: Option<&'a str>,
    nested_groups: bool,
    inputs: bool,
    follows_pointer: bool,
}

fn build_rig(rig: Rig<'_>) -> Vec<u8> {
    let mut fbb = FlatBufferBuilder::with_capacity(1024);
    let hips_id = fbb.create_string("hips");
    let thigh_id = fbb.create_string("thigh");
    let shin_id = fbb.create_string("shin");

    let rig_group = rig.rig_group.map(|id| fbb.create_string(id));
    let hips = Bone::create(
        &mut fbb,
        &BoneArgs {
            id: Some(hips_id),
            local_x: 100.0,
            local_y: 100.0,
            local_rotation: rig.setup_rotation,
            length: 20.0,
            group_id: rig_group,
            ..Default::default()
        },
    );
    let parent = rig
        .thigh_parent
        .map(|id| fbb.create_string(id))
        .unwrap_or(hips_id);
    let thigh = Bone::create(
        &mut fbb,
        &BoneArgs {
            id: Some(thigh_id),
            parent_id: Some(parent),
            local_x: rig.thigh_x,
            local_y: 20.0,
            length: 40.0,
            ..Default::default()
        },
    );
    let shin = Bone::create(
        &mut fbb,
        &BoneArgs {
            id: Some(shin_id),
            parent_id: Some(thigh_id),
            local_y: 40.0,
            length: 40.0,
            ..Default::default()
        },
    );
    let bones = fbb.create_vector(&[hips, thigh, shin]);

    let chain_id = fbb.create_string("leg-chain");
    let target_id = fbb.create_string(TARGET_ID);
    let chain = IkChain::create(
        &mut fbb,
        &IkChainArgs {
            id: Some(chain_id),
            root_bone_id: Some(thigh_id),
            effector_bone_id: Some(shin_id),
            target_id: Some(target_id),
            solver_kind: IkSolverKind::TwoBone,
            bend_direction: 1,
        },
    );
    let chains = fbb.create_vector(&[chain]);
    let target_root = rig
        .target_root
        .map(|id| fbb.create_string(id))
        .unwrap_or(thigh_id);
    let target_group = rig.target_group.map(|id| fbb.create_string(id));
    // Force the default only for the explicit false wire case.
    fbb.force_defaults(rig.world == Some(false));
    let target = IkTarget::create(
        &mut fbb,
        &IkTargetArgs {
            id: Some(target_id),
            chain_root_id: Some(target_root),
            position_x: 124.0,
            position_y: 152.0,
            world_space: rig.world.unwrap_or_default(),
            parent_id: target_group,
            extent_w: if rig.inputs || rig.target_group.is_some() {
                20.0
            } else {
                0.0
            },
            extent_h: if rig.inputs || rig.target_group.is_some() {
                10.0
            } else {
                0.0
            },
            interactive: rig.inputs,
            follows_pointer: rig.follows_pointer,
            ..Default::default()
        },
    );
    fbb.force_defaults(false);
    let targets = fbb.create_vector(&[target]);

    let turn = rig.turn.unwrap_or(FRAC_PI_2);
    let keys = [("start", 0.0, 0.0), ("turn", 1.0, turn)].map(|(id, time, rotation)| {
        let id = fbb.create_string(id);
        KFKeyframe::create(
            &mut fbb,
            &KFKeyframeArgs {
                id: Some(id),
                time,
                scalar_value: rotation,
                interpolation: KeyframeInterpolationKind::Linear,
                ..Default::default()
            },
        )
    });
    let keyframes = fbb.create_vector(&keys);
    let track_id = fbb.create_string("hips-rotation");
    let track = KFTrack::create(
        &mut fbb,
        &KFTrackArgs {
            id: Some(track_id),
            target_node_id: Some(hips_id),
            property: Property::BoneRotation,
            keyframes: Some(keyframes),
        },
    );
    let mut tracks = vec![track];
    for (index, &(subject, property, value)) in rig.extra_tracks.iter().enumerate() {
        let subject = fbb.create_string(subject);
        let key_id = fbb.create_string(&format!("key-{index}"));
        let key = KFKeyframe::create(
            &mut fbb,
            &KFKeyframeArgs {
                id: Some(key_id),
                time: 1.0,
                scalar_value: value,
                ..Default::default()
            },
        );
        let keyframes = fbb.create_vector(&[key]);
        let id = fbb.create_string(&format!("track-{index}"));
        tracks.push(KFTrack::create(
            &mut fbb,
            &KFTrackArgs {
                id: Some(id),
                target_node_id: Some(subject),
                property,
                keyframes: Some(keyframes),
            },
        ));
    }
    let tracks = fbb.create_vector(&tracks);
    let clip_id = fbb.create_string(CLIP_ID);
    let clip = Animation::create(
        &mut fbb,
        &AnimationArgs {
            id: Some(clip_id),
            name: Some(clip_id),
            duration: 2.0,
            tracks: Some(tracks),
            ..Default::default()
        },
    );
    let animations = fbb.create_vector(&[clip]);

    let mut groups = Vec::new();
    for name in [rig.rig_group, rig.target_group].into_iter().flatten() {
        if !groups.is_empty() && Some(name) == rig.rig_group {
            continue;
        }
        let id = fbb.create_string(name);
        let child_ids = if rig.nested_groups && Some(name) == rig.rig_group {
            Some(fbb.create_vector(&[target_group.unwrap()]))
        } else {
            None
        };
        let group = Group::create(
            &mut fbb,
            &GroupArgs {
                child_ids,
                ..Default::default()
            },
        );
        groups.push(Node::create(
            &mut fbb,
            &NodeArgs {
                id: Some(id),
                name: Some(id),
                component_type: Component::Group,
                component: Some(group.as_union_value()),
                ..Default::default()
            },
        ));
    }
    let nodes = (!groups.is_empty()).then(|| fbb.create_vector(&groups));
    let (state_machines, input_bindings) = if rig.inputs {
        let input_id = fbb.create_string("horizontal");
        let input = StateMachineInput::create(
            &mut fbb,
            &StateMachineInputArgs {
                id: Some(input_id),
                name: Some(input_id),
                kind: InputKind::Number,
                default_number_value: 0.75,
                ..Default::default()
            },
        );
        let inputs = fbb.create_vector(&[input]);
        let machine_id = fbb.create_string("controls");
        let machine = StateMachine::create(
            &mut fbb,
            &StateMachineArgs {
                id: Some(machine_id),
                name: Some(machine_id),
                inputs: Some(inputs),
                ..Default::default()
            },
        );
        let binding_id = fbb.create_string("bind-x");
        let binding = InputBinding::create(
            &mut fbb,
            &InputBindingArgs {
                id: Some(binding_id),
                input_id: Some(input_id),
                subject_id: Some(target_id),
                property: Property::IkTargetPositionX,
                ..Default::default()
            },
        );
        (
            Some(fbb.create_vector(&[machine])),
            Some(fbb.create_vector(&[binding])),
        )
    } else {
        (None, None)
    };
    let name = fbb.create_string("Synthetic leg rig");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            version: if rig.extra_tracks.iter().any(|(_, property, _)| {
                matches!(*property, Property::BonePositionX | Property::BonePositionY)
            }) {
                2
            } else {
                1
            },
            name: Some(name),
            nodes,
            state_machines,
            input_bindings,
            bones: Some(bones),
            ik_chains: Some(chains),
            ik_targets: Some(targets),
            animations: Some(animations),
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn assert_point(label: &str, time: f64, expected: [f64; 2], actual: [f64; 2]) {
    let message = format!("{label} at t={time:.3}s: expected {expected:.3?}, actual {actual:.3?}");
    println!("{message}");
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(got, want)| got.is_finite() && (got - want).abs() <= TOLERANCE),
        "{message} (tolerance {TOLERANCE} per axis)"
    );
}

fn assert_target(frame: &EvaluatedFrame, expected: [f64; 2]) {
    let target = frame
        .ik_targets
        .iter()
        .find(|target| target.id == TARGET_ID)
        .expect("evaluated frame should contain the leg target");
    assert_point(
        "IK target",
        frame.current_time,
        expected,
        [target.position.x, target.position.y],
    );
}

#[test]
fn legacy_ik_target_keeps_its_authored_position_at_rest() {
    let bytes = build_legacy_rig();
    assert_eq!(&bytes[4..8], b"KRTM");
    let mut player = KinetoPlayer::load(bytes).expect("synthetic rig should load");
    assert_eq!(player.document().expect("rig should parse").version(), 1);
    let frame = player.play().expect("rest pose should evaluate");
    assert_eq!(frame.active_animation_id.as_deref(), Some(CLIP_ID));
    assert_eq!(frame.current_time, 0.0);
    let thigh = frame.fk.get("thigh").expect("thigh FK should evaluate");
    assert_point(
        "thigh base",
        frame.current_time,
        [100.0, 120.0],
        [thigh[12], thigh[13]],
    );
    assert_target(&frame, [124.0, 152.0]);
}

#[test]
fn legacy_ik_target_follows_the_posed_parent() {
    let mut player = KinetoPlayer::load(build_legacy_rig()).expect("synthetic rig should load");
    player
        .select_animation(CLIP_ID)
        .expect("clip should select");
    let frame = player.seek(1.0).expect("turned pose should evaluate");
    assert_eq!(frame.active_animation_id.as_deref(), Some(CLIP_ID));
    assert_eq!(frame.current_time, 1.0);
    let thigh = frame.fk.get("thigh").expect("thigh FK should evaluate");
    assert_point(
        "thigh base",
        frame.current_time,
        [80.0, 100.0],
        [thigh[12], thigh[13]],
    );

    // The target's authored offset from the hips is (24, 52). Turning the hips
    // a quarter turn maps it to (-52, 24), then the hips' origin is added back.
    assert_target(&frame, [48.0, 124.0]);
    assert_shin_tip(&frame, [48.0, 124.0]);
}

#[test]
fn solved_shin_tip_reaches_the_stationary_target_at_rest() {
    let mut player = KinetoPlayer::load(build_legacy_rig()).expect("synthetic rig should load");
    let frame = player.play().expect("rest pose should evaluate");
    assert_eq!(frame.current_time, 0.0);
    let thigh = frame.fk.get("thigh").expect("thigh FK should evaluate");
    assert_point(
        "thigh base",
        frame.current_time,
        [100.0, 120.0],
        [thigh[12], thigh[13]],
    );
    assert_target(&frame, [124.0, 152.0]);

    // At rest the target is 40 units away, within reach of two 40-unit links.
    // Read the solved tip from the shin's local +Y axis and world origin.
    let shin = frame.fk.get("shin").expect("shin FK should evaluate");
    assert_point(
        "solved shin tip",
        frame.current_time,
        [124.0, 152.0],
        [shin[12] + 40.0 * shin[4], shin[13] + 40.0 * shin[5]],
    );
}

fn assert_shin_tip(frame: &EvaluatedFrame, expected: [f64; 2]) {
    let shin = frame.fk["shin"];
    assert_point(
        "solved shin tip",
        frame.current_time,
        expected,
        [shin[12] + 40.0 * shin[4], shin[13] + 40.0 * shin[5]],
    );
}

fn turned(rig: Rig<'_>) -> EvaluatedFrame {
    let mut player = KinetoPlayer::load(build_rig(rig)).unwrap();
    player.select_animation(CLIP_ID).unwrap();
    player.seek(1.0).unwrap()
}

#[test]
fn target_space_is_an_optional_trailing_wire_flag() {
    assert_eq!(IkTarget::VT_FOLLOW_FEEL, 24);
    assert_eq!(IkTarget::VT_WORLD_SPACE, 26);
    for world in [None, Some(false), Some(true)] {
        let bytes = build_rig(Rig {
            world,
            ..Default::default()
        });
        let doc = kineto_engine::format::load(&bytes).unwrap();
        let target = doc.ik_targets().unwrap().get(0);
        assert_eq!(
            target._tab.vtable().get(IkTarget::VT_WORLD_SPACE) != 0,
            world.is_some()
        );
        assert_eq!(target.world_space(), world.unwrap_or(false));
        assert_eq!(target.chain_root_id(), "thigh");
        assert_eq!(doc.version(), 1);
    }
}

#[test]
fn existing_kvkd_rig_defaults_to_following_the_rig() {
    let bytes = include_bytes!("fixtures/rig_parity.kvk");
    assert_eq!(&bytes[4..8], b"KVKD");
    let doc = kineto_engine::format::load(bytes).unwrap();
    let target = doc
        .ik_targets()
        .unwrap()
        .iter()
        .find(|t| t.id() == "look-target")
        .unwrap();
    assert_eq!(target._tab.vtable().get(IkTarget::VT_WORLD_SPACE), 0);
    assert!(!target.world_space());
}

#[test]
fn explicit_false_carries_and_world_stays_planted() {
    for (world, expected) in [(true, [124.0, 152.0]), (false, [48.0, 124.0])] {
        let frame = turned(Rig {
            world: Some(world),
            ..Default::default()
        });
        assert_target(&frame, expected);
        assert_shin_tip(&frame, expected);
    }
}

#[test]
fn reverse_turn_and_repeated_seeks_start_from_setup() {
    let mut player = KinetoPlayer::load(build_rig(Rig {
        turn: Some(-FRAC_PI_2),
        ..Default::default()
    }))
    .unwrap();
    player.select_animation(CLIP_ID).unwrap();
    for (time, expected) in [
        (1.0, [152.0, 76.0]),
        (1.0, [152.0, 76.0]),
        (0.0, [124.0, 152.0]),
        (1.0, [152.0, 76.0]),
    ] {
        let frame = player.seek(time).unwrap();
        assert_target(&frame, expected);
        assert_shin_tip(&frame, expected);
    }
}

#[test]
fn a_rotated_setup_is_inverted_before_applying_the_pose() {
    let frame = turned(Rig {
        setup_rotation: FRAC_PI_2,
        turn: Some(0.0),
        ..Default::default()
    });
    // At setup the thigh starts at (80,100). Unturn its (44,52) offset.
    assert_target(&frame, [152.0, 76.0]);
    assert_shin_tip(&frame, [152.0, 76.0]);
}

#[test]
fn keyed_axes_move_before_the_parent_turn_and_ignore_chain_rotation() {
    let frame = turned(Rig {
        extra_tracks: &[
            (TARGET_ID, Property::IkTargetPositionX, 116.0),
            (TARGET_ID, Property::IkTargetPositionY, 144.0),
            ("thigh", Property::BoneRotation, 0.7),
        ],
        ..Default::default()
    });
    assert_target(&frame, [56.0, 116.0]);
    assert_shin_tip(&frame, [56.0, 116.0]);
}

#[test]
fn a_keyed_v2_joint_and_parent_translation_move_the_carrier_origin() {
    let frame = turned(Rig {
        extra_tracks: &[
            ("hips", Property::BonePositionX, 110.0),
            ("hips", Property::BonePositionY, 95.0),
            ("thigh", Property::BonePositionX, 4.0),
            ("thigh", Property::BonePositionY, 27.0),
        ],
        ..Default::default()
    });
    let thigh = frame.fk["thigh"];
    assert_point("joint", 1.0, [83.0, 99.0], [thigh[12], thigh[13]]);
    assert_target(&frame, [51.0, 123.0]);
    assert_shin_tip(&frame, [51.0, 123.0]);
}

#[test]
fn length_change_moves_only_a_tip_connected_joint() {
    for (x, y, target_y) in [(0.0, 132.0, 164.0), (3.0, 120.0, 152.0)] {
        let frame = turned(Rig {
            turn: Some(0.0),
            thigh_x: x,
            extra_tracks: &[("hips", Property::BoneLength, 32.0)],
            ..Default::default()
        });
        let thigh = frame.fk["thigh"];
        assert_point(
            "joint",
            1.0,
            [100.0 + f64::from(x), y],
            [thigh[12], thigh[13]],
        );
        assert_target(&frame, [124.0, target_y]);
        assert_shin_tip(&frame, [124.0, target_y]);
    }
}

#[test]
fn missing_root_missing_parent_and_root_level_targets_have_no_bone_delta() {
    for rig in [
        Rig {
            target_root: Some("absent"),
            ..Default::default()
        },
        Rig {
            thigh_parent: Some("absent"),
            ..Default::default()
        },
        Rig {
            target_root: Some("hips"),
            ..Default::default()
        },
    ] {
        assert_target(&turned(rig), [124.0, 152.0]);
    }
}

#[test]
fn groups_add_independent_motion_once_and_world_ignores_both_carriers() {
    for (group, world, expected) in [
        (None, false, [58.0, 124.0]),
        (Some("rig"), false, [58.0, 124.0]),
        (Some("controls"), false, [58.0, 131.0]),
        (Some("controls"), true, [124.0, 152.0]),
    ] {
        let frame = turned(Rig {
            rig_group: Some("rig"),
            target_group: group,
            world: Some(world),
            extra_tracks: &[
                ("rig", Property::PositionX, 10.0),
                ("controls", Property::PositionY, 7.0),
            ],
            ..Default::default()
        });
        assert_target(&frame, expected);
        assert_shin_tip(&frame, expected);
    }
}

#[test]
fn a_nested_group_adds_only_its_own_motion_to_the_carried_target() {
    let frame = turned(Rig {
        rig_group: Some("rig"),
        target_group: Some("controls"),
        nested_groups: true,
        extra_tracks: &[
            ("rig", Property::PositionX, 10.0),
            ("controls", Property::PositionY, 7.0),
        ],
        ..Default::default()
    });
    assert_target(&frame, [58.0, 131.0]);
    assert_shin_tip(&frame, [58.0, 131.0]);
}

#[test]
fn group_only_motion_scales_the_target_and_extent() {
    let frame = turned(Rig {
        target_root: Some("absent"),
        target_group: Some("controls"),
        extra_tracks: &[
            ("controls", Property::ScaleX, 2.0),
            ("controls", Property::ScaleY, 0.5),
        ],
        ..Default::default()
    });
    assert_target(&frame, [248.0, 76.0]);
    assert_eq!(frame.ik_targets[0].extent, (40.0, 5.0));
}

fn assert_goal_and_tip(frame: &EvaluatedFrame, expected: [f64; 2]) {
    assert_target(frame, expected);
    assert_shin_tip(frame, expected);
}

#[test]
fn shared_scale_moves_the_goal_and_extent_once_with_a_real_chain() {
    let frame = turned(Rig {
        turn: Some(0.0),
        rig_group: Some("rig"),
        target_group: Some("rig"),
        extra_tracks: &[
            ("rig", Property::ScaleX, 1.25),
            ("rig", Property::ScaleY, 1.25),
        ],
        ..Default::default()
    });
    assert_eq!(frame.ik_targets[0].extent, (25.0, 12.5));
    assert_goal_and_tip(&frame, [155.0, 190.0]);
}

#[test]
fn shared_scale_also_scales_the_nested_controls_translation() {
    let frame = turned(Rig {
        turn: Some(0.0),
        rig_group: Some("rig"),
        target_group: Some("controls"),
        nested_groups: true,
        extra_tracks: &[
            ("rig", Property::ScaleX, 1.25),
            ("rig", Property::ScaleY, 1.25),
            ("controls", Property::PositionY, 7.0),
        ],
        ..Default::default()
    });
    assert_eq!(frame.ik_targets[0].extent, (25.0, 12.5));
    assert_goal_and_tip(&frame, [155.0, 198.75]);
}

#[test]
fn shared_rotation_and_nonuniform_scale_apply_after_the_bone_turn() {
    let frame = turned(Rig {
        turn: Some(-FRAC_PI_2),
        rig_group: Some("rig"),
        target_group: Some("rig"),
        extra_tracks: &[
            ("rig", Property::ScaleX, 1.25),
            ("rig", Property::ScaleY, 0.75),
            ("rig", Property::Rotation, FRAC_PI_2),
        ],
        ..Default::default()
    });
    // The hips turn first to (152, 76). Scale to (190, 57), then rotate.
    assert_goal_and_tip(&frame, [-57.0, 190.0]);
    let (w, h) = frame.ik_targets[0].extent;
    assert_point("target extent", frame.current_time, [25.0, 7.5], [w, h]);
}

fn assert_snap_gesture(player: &mut KinetoPlayer, released: [f64; 2]) {
    player
        .pointer_event(ListenerEventKind::PointerDown, 110.0, 140.0)
        .unwrap();
    assert_goal_and_tip(&player.advance(1.0).unwrap(), [110.0, 140.0]);
    player.pointer_moved(115.0, 135.0).unwrap();
    assert_goal_and_tip(&player.advance(0.016).unwrap(), [115.0, 135.0]);
    player
        .pointer_event(ListenerEventKind::PointerUp, 115.0, 135.0)
        .unwrap();
    assert_goal_and_tip(&player.advance(0.016).unwrap(), released);
}

#[test]
fn live_snap_uses_document_points_during_a_parent_turn() {
    let mut player = KinetoPlayer::load(build_rig(Rig {
        follows_pointer: true,
        ..Default::default()
    }))
    .unwrap();
    player.play().unwrap();
    assert_snap_gesture(&mut player, [48.0, 124.0]);
}

#[test]
fn binding_beats_key_then_live_input_wins_until_release() {
    let key = [(TARGET_ID, Property::IkTargetPositionX, 116.0)];
    let keyed = turned(Rig {
        extra_tracks: &key,
        ..Default::default()
    });
    assert_goal_and_tip(&keyed, [48.0, 116.0]);
    let mut player = KinetoPlayer::load(build_rig(Rig {
        inputs: true,
        follows_pointer: true,
        extra_tracks: &key,
        ..Default::default()
    }))
    .unwrap();
    player.select_animation(CLIP_ID).unwrap();
    // The bound X is 129 in the authored 114..134 interval.
    assert_goal_and_tip(&player.seek(1.0).unwrap(), [48.0, 129.0]);
    assert_eq!(
        player.hit_test_targets(124.0, 152.0).unwrap().as_deref(),
        Some(TARGET_ID)
    );
    assert_eq!(player.hit_test_targets(48.0, 129.0).unwrap(), None);
    assert_snap_gesture(&mut player, [48.0, 129.0]);
}
