//! Pointer Enter and Exit are edges of a hover set the engine keeps: Enter
//! when the pointer starts being over a subject (or a group around it), Exit
//! when it stops — including when a touch lifts or the pointer leaves the
//! view, wherever that happens.

use kineto_engine::format::generated::kineto::{
    finish_document_buffer, Component, Document, DocumentArgs, Group, GroupArgs, IkTarget,
    IkTargetArgs, ListenerActionKind, ListenerEventKind, Node, NodeArgs, Path, PathArgs,
    PathNodeFBV2, PathNodeFBV2Args, SMListener, SMListenerArgs, SMState, SMStateArgs,
    StateMachine, StateMachineArgs, Transform, TransformArgs,
};
use kineto_engine::player::KinetoPlayer;

type Fbb<'a> = flatbuffers::FlatBufferBuilder<'a>;

/// A closed 40×40 square path node at (x, y).
fn square<'a>(fbb: &mut Fbb<'a>, id: &str, x: f32, y: f32) -> flatbuffers::WIPOffset<Node<'a>> {
    let points: Vec<_> = [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)]
        .iter()
        .map(|&(ax, ay)| {
            PathNodeFBV2::create(
                fbb,
                &PathNodeFBV2Args {
                    anchor_x: ax,
                    anchor_y: ay,
                    ..Default::default()
                },
            )
        })
        .collect();
    let points = fbb.create_vector(&points);
    let path = Path::create(
        fbb,
        &PathArgs {
            nodes_v2: Some(points),
            closed: true,
            ..Default::default()
        },
    );
    node(fbb, id, x, y, Component::Path, path.as_union_value())
}

fn node<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    x: f32,
    y: f32,
    component_type: Component,
    component: flatbuffers::WIPOffset<flatbuffers::UnionWIPOffset>,
) -> flatbuffers::WIPOffset<Node<'a>> {
    let id = fbb.create_string(id);
    let name = fbb.create_string("node");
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
    Node::create(
        fbb,
        &NodeArgs {
            id: Some(id),
            name: Some(name),
            transform: Some(transform),
            visible: true,
            opacity: 1.0,
            component_type,
            component: Some(component),
            ..Default::default()
        },
    )
}

/// - `button`: a group at (400,200) holding `icon` (400..440 × 200..240) and
///   `badge` (460..500 × 200..240);
/// - `pad`: an interactive target, 100×100 centred on (200,400).
///
/// Every subject has an Enter and an Exit listener (`enter-<id>`,
/// `exit-<id>`); `button` also has `down-button` and `up-button`.
fn build_doc() -> Vec<u8> {
    let mut fbb = Fbb::with_capacity(4096);

    let icon = square(&mut fbb, "icon", 0.0, 0.0);
    let badge = square(&mut fbb, "badge", 60.0, 0.0);
    let members = ["icon", "badge"].map(|id| fbb.create_string(id));
    let members = fbb.create_vector(&members);
    let group = Group::create(
        &mut fbb,
        &GroupArgs {
            child_ids: Some(members),
            mask_child_id: None,
            solo_child_id: None,
        },
    );
    let button = node(
        &mut fbb,
        "button",
        400.0,
        200.0,
        Component::Group,
        group.as_union_value(),
    );
    let nodes = fbb.create_vector(&[button, icon, badge]);

    let pad_id = fbb.create_string("pad");
    let chain_root = fbb.create_string("root");
    let pad = IkTarget::create(
        &mut fbb,
        &IkTargetArgs {
            id: Some(pad_id),
            chain_root_id: Some(chain_root),
            position_x: 200.0,
            position_y: 400.0,
            extent_w: 100.0,
            extent_h: 100.0,
            interactive: true,
            ..Default::default()
        },
    );
    let targets = fbb.create_vector(&[pad]);

    let mut specs: Vec<(String, &str, ListenerEventKind)> = Vec::new();
    for subject in ["button", "icon", "badge", "pad"] {
        specs.push((format!("enter-{subject}"), subject, ListenerEventKind::PointerEnter));
        specs.push((format!("exit-{subject}"), subject, ListenerEventKind::PointerExit));
    }
    specs.push(("down-button".into(), "button", ListenerEventKind::PointerDown));
    specs.push(("up-button".into(), "button", ListenerEventKind::PointerUp));
    let listeners: Vec<_> = specs
        .iter()
        .map(|(id, subject, event)| {
            let id = fbb.create_string(id);
            let subject = fbb.create_string(subject);
            SMListener::create(
                &mut fbb,
                &SMListenerArgs {
                    id: Some(id),
                    subject_id: Some(subject),
                    input_id: None,
                    event: *event,
                    action: ListenerActionKind::SetBoolean,
                    bool_value: true,
                    number_value: 0.0,
                    audio_event_id: None,
                },
            )
        })
        .collect();
    let listeners = fbb.create_vector(&listeners);

    let state_id = fbb.create_string("idle");
    let state_name = fbb.create_string("idle");
    let clip_id = fbb.create_string("");
    let state = SMState::create(
        &mut fbb,
        &SMStateArgs {
            id: Some(state_id),
            name: Some(state_name),
            clip_id: Some(clip_id),
            ..Default::default()
        },
    );
    let states = fbb.create_vector(&[state]);
    let machine_id = fbb.create_string("machine");
    let machine_name = fbb.create_string("machine");
    let initial = fbb.create_string("idle");
    let machine = StateMachine::create(
        &mut fbb,
        &StateMachineArgs {
            id: Some(machine_id),
            name: Some(machine_name),
            initial_state_id: Some(initial),
            states: Some(states),
            listeners: Some(listeners),
            ..Default::default()
        },
    );
    let machines = fbb.create_vector(&[machine]);

    let doc_name = fbb.create_string("hover");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            name: Some(doc_name),
            canvas_width: 800.0,
            canvas_height: 600.0,
            nodes: Some(nodes),
            ik_targets: Some(targets),
            state_machines: Some(machines),
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn player() -> KinetoPlayer {
    let mut player = KinetoPlayer::load(build_doc()).expect("loads");
    player.advance(0.0).expect("advance");
    player
}

// Listeners fire in document order within one event, so the helpers compare
// what fired as a set.

fn moved(player: &mut KinetoPlayer, x: f64, y: f64) -> Vec<String> {
    let mut fired = player.pointer_moved(x, y).expect("valid document");
    fired.sort();
    fired
}

fn event(player: &mut KinetoPlayer, kind: ListenerEventKind, x: f64, y: f64) -> Vec<String> {
    let mut fired = player.pointer_event(kind, x, y).expect("valid document");
    fired.sort();
    fired
}

fn ids(names: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    ids.sort();
    ids
}

#[test]
fn moving_onto_a_child_enters_it_and_its_group() {
    let mut player = player();
    assert!(moved(&mut player, 10.0, 10.0).is_empty());
    assert_eq!(
        moved(&mut player, 410.0, 210.0),
        ids(&["enter-icon", "enter-button"])
    );
    // Still over the same things: no edge, nothing fires.
    assert!(moved(&mut player, 430.0, 230.0).is_empty());
}

#[test]
fn moving_between_siblings_keeps_the_group_hovered() {
    let mut player = player();
    moved(&mut player, 410.0, 210.0);
    // Straight from one child to the other: the group was never left.
    assert_eq!(
        moved(&mut player, 470.0, 210.0),
        ids(&["exit-icon", "enter-badge"])
    );
}

#[test]
fn the_gap_between_children_is_outside_the_group() {
    let mut player = player();
    moved(&mut player, 410.0, 210.0);
    // A group's own hit is only its children, so the gap leaves it too.
    assert_eq!(
        moved(&mut player, 450.0, 210.0),
        ids(&["exit-icon", "exit-button"])
    );
    assert_eq!(
        moved(&mut player, 470.0, 210.0),
        ids(&["enter-badge", "enter-button"])
    );
    assert!(moved(&mut player, 480.0, 220.0).is_empty());
}

#[test]
fn moving_off_exits_what_was_left_even_though_nothing_is_under_the_pointer() {
    let mut player = player();
    moved(&mut player, 470.0, 210.0);
    assert_eq!(
        moved(&mut player, 700.0, 500.0),
        ids(&["exit-badge", "exit-button"])
    );
    assert!(moved(&mut player, 710.0, 500.0).is_empty());
}

#[test]
fn an_interactive_target_is_entered_and_exited() {
    let mut player = player();
    assert_eq!(moved(&mut player, 200.0, 400.0), ids(&["enter-pad"]));
    assert!(moved(&mut player, 240.0, 440.0).is_empty());
    assert_eq!(moved(&mut player, 260.0, 400.0), ids(&["exit-pad"]));
}

#[test]
fn an_exit_event_exits_everything_hovered_wherever_it_lands() {
    // The old bug: Exit hit tested where the pointer is now, which is
    // exactly where the subject it is leaving is not.
    let mut player = player();
    moved(&mut player, 410.0, 210.0);
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerExit, 790.0, 590.0),
        ids(&["exit-icon", "exit-button"])
    );
    assert!(event(&mut player, ListenerEventKind::PointerExit, 790.0, 590.0).is_empty());
}

#[test]
fn a_touch_enters_on_down_and_a_lift_ends_the_hover() {
    let mut player = player();
    // A finger that lands on the button has entered it, then pressed it.
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerDown, 410.0, 210.0),
        ids(&["enter-icon", "enter-button", "down-button"])
    );
    // Up keeps the hover (a mouse released over a button is still over it)...
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerUp, 410.0, 210.0),
        ids(&["up-button"])
    );
    // ...and the lift that follows it on a touch screen ends it.
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerExit, 410.0, 210.0),
        ids(&["exit-icon", "exit-button"])
    );
    // The next tap is a fresh entry, not a continuation.
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerDown, 410.0, 210.0),
        ids(&["enter-icon", "enter-button", "down-button"])
    );
}

#[test]
fn a_press_while_hovering_does_not_enter_again() {
    let mut player = player();
    moved(&mut player, 410.0, 210.0);
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerDown, 410.0, 210.0),
        ids(&["down-button"])
    );
}

#[test]
fn a_drag_out_of_a_pressed_subject_exits_it() {
    let mut player = player();
    event(&mut player, ListenerEventKind::PointerDown, 410.0, 210.0);
    assert_eq!(
        moved(&mut player, 200.0, 400.0),
        ids(&["exit-icon", "exit-button", "enter-pad"])
    );
}

#[test]
fn an_enter_event_is_a_move_to_its_point() {
    let mut player = player();
    assert_eq!(
        event(&mut player, ListenerEventKind::PointerEnter, 410.0, 210.0),
        ids(&["enter-icon", "enter-button"])
    );
    assert!(event(&mut player, ListenerEventKind::PointerEnter, 420.0, 210.0).is_empty());
}

/// The Swift package tests drive this same document through the C ABI. Run
/// with `KINETO_WRITE_FIXTURES=1` after changing `build_doc` to rewrite it.
#[test]
fn the_swift_fixture_is_this_document() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../runtimes/swift/KinetoRuntime/Tests/KinetoRuntimeTests/Fixtures/hover.kvk");
    if std::env::var_os("KINETO_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, build_doc()).expect("write fixture");
    }
    let on_disk = std::fs::read(&path).expect("fixture exists");
    assert_eq!(on_disk, build_doc(), "rewrite with KINETO_WRITE_FIXTURES=1");
}
