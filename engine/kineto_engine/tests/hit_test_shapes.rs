//! Every node kind the editor lets the author pick as a listener subject can
//! be tapped on device, not only rectangles and ellipses; a tap on a child
//! also reaches a listener on its group.

use kineto_engine::format::generated::kineto::{
    finish_document_buffer, Component, CompoundPath, CompoundPathArgs, Document, DocumentArgs,
    Group, GroupArgs, Image, ImageArgs, ListenerActionKind, ListenerEventKind, Node, NodeArgs,
    Path, PathArgs, PathContour, PathContourArgs, PathFillRule, PathNodeFBV2, PathNodeFBV2Args,
    SMListener, SMListenerArgs, SMState, SMStateArgs, StateMachine, StateMachineArgs, Text,
    TextArgs, Transform, TransformArgs,
};
use kineto_engine::player::KinetoPlayer;

type Fbb<'a> = flatbuffers::FlatBufferBuilder<'a>;

fn contour_points<'a>(
    fbb: &mut Fbb<'a>,
    points: &[(f32, f32)],
) -> flatbuffers::WIPOffset<flatbuffers::Vector<'a, flatbuffers::ForwardsUOffset<PathNodeFBV2<'a>>>>
{
    let nodes: Vec<_> = points
        .iter()
        .map(|&(x, y)| {
            PathNodeFBV2::create(
                fbb,
                &PathNodeFBV2Args {
                    anchor_x: x,
                    anchor_y: y,
                    ..Default::default()
                },
            )
        })
        .collect();
    fbb.create_vector(&nodes)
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

fn path<'a>(
    fbb: &mut Fbb<'a>,
    id: &str,
    x: f32,
    y: f32,
    points: &[(f32, f32)],
    closed: bool,
) -> flatbuffers::WIPOffset<Node<'a>> {
    let nodes = contour_points(fbb, points);
    let path = Path::create(
        fbb,
        &PathArgs {
            nodes_v2: Some(nodes),
            closed,
            ..Default::default()
        },
    );
    node(fbb, id, x, y, Component::Path, path.as_union_value())
}

/// The document, top to bottom:
/// - `triangle`: a closed path, (0,0) (100,0) (0,100);
/// - `line`: an open, unstroked path from (0,300) to (100,300);
/// - `ring`: an even-odd compound path, square 200..300 with a hole 230..270;
/// - `label`: text with a 120×40 box at (300,0);
/// - `photo`: a 50×50 image at (0,200);
/// - `button`: a group at (400,200) holding `icon`, a closed square path
///   0..40. One listener on `button`, one on `label`;
/// - `badge`: a closed square path 0..10 at (400,200), drawn over `button`.
fn build_doc() -> Vec<u8> {
    let mut fbb = Fbb::with_capacity(4096);

    let triangle = path(
        &mut fbb,
        "triangle",
        0.0,
        0.0,
        &[(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)],
        true,
    );
    let line = path(
        &mut fbb,
        "line",
        0.0,
        300.0,
        &[(0.0, 0.0), (100.0, 0.0)],
        false,
    );

    let outer_pts = contour_points(
        &mut fbb,
        &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)],
    );
    let outer = PathContour::create(
        &mut fbb,
        &PathContourArgs {
            nodes_v2: Some(outer_pts),
            closed: true,
            ..Default::default()
        },
    );
    let inner_pts = contour_points(
        &mut fbb,
        &[(30.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)],
    );
    let inner = PathContour::create(
        &mut fbb,
        &PathContourArgs {
            nodes_v2: Some(inner_pts),
            closed: true,
            ..Default::default()
        },
    );
    let contours = fbb.create_vector(&[outer, inner]);
    let compound = CompoundPath::create(
        &mut fbb,
        &CompoundPathArgs {
            contours: Some(contours),
            fill_rule: PathFillRule::EvenOdd,
            ..Default::default()
        },
    );
    let ring = node(
        &mut fbb,
        "ring",
        200.0,
        200.0,
        Component::CompoundPath,
        compound.as_union_value(),
    );

    let content = fbb.create_string("Tap me");
    let family = fbb.create_string("Inter");
    let text = Text::create(
        &mut fbb,
        &TextArgs {
            content: Some(content),
            font_family: Some(family),
            font_size: 24.0,
            width: 120.0,
            height: 40.0,
            ..Default::default()
        },
    );
    let label = node(
        &mut fbb,
        "label",
        300.0,
        0.0,
        Component::Text,
        text.as_union_value(),
    );

    let image = Image::create(
        &mut fbb,
        &ImageArgs {
            width: 50.0,
            height: 50.0,
            png_data: None,
        },
    );
    let photo = node(
        &mut fbb,
        "photo",
        0.0,
        200.0,
        Component::Image,
        image.as_union_value(),
    );

    let icon = path(
        &mut fbb,
        "icon",
        0.0,
        0.0,
        &[(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)],
        true,
    );
    let member = fbb.create_string("icon");
    let members = fbb.create_vector(&[member]);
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

    let badge = path(
        &mut fbb,
        "badge",
        400.0,
        200.0,
        &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)],
        true,
    );

    let nodes = fbb.create_vector(&[triangle, line, ring, label, photo, button, icon, badge]);

    let mut listeners = Vec::new();
    for (id, subject) in [("tap-button", "button"), ("tap-label", "label")] {
        let id = fbb.create_string(id);
        let subject = fbb.create_string(subject);
        listeners.push(SMListener::create(
            &mut fbb,
            &SMListenerArgs {
                id: Some(id),
                subject_id: Some(subject),
                input_id: None,
                event: ListenerEventKind::PointerDown,
                action: ListenerActionKind::SetBoolean,
                bool_value: true,
                number_value: 0.0,
                audio_event_id: None,
            },
        ));
    }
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

    let doc_name = fbb.create_string("hit test");
    let document = Document::create(
        &mut fbb,
        &DocumentArgs {
            name: Some(doc_name),
            canvas_width: 800.0,
            canvas_height: 600.0,
            nodes: Some(nodes),
            state_machines: Some(machines),
            ..Default::default()
        },
    );
    finish_document_buffer(&mut fbb, document);
    fbb.finished_data().to_vec()
}

fn hit(player: &KinetoPlayer, x: f64, y: f64) -> Option<String> {
    player
        .hit_test_document_point(x, y)
        .expect("valid document")
        .map(|target| target.node_id)
}

fn player() -> KinetoPlayer {
    KinetoPlayer::load(build_doc()).expect("loads")
}

#[test]
fn a_closed_path_is_tappable_inside_and_not_outside() {
    let player = player();
    assert_eq!(hit(&player, 20.0, 20.0).as_deref(), Some("triangle"));
    // Inside the bounding box, outside the triangle.
    assert_eq!(hit(&player, 80.0, 80.0), None);
}

#[test]
fn an_open_unstroked_path_is_tappable_along_its_line() {
    let player = player();
    assert_eq!(hit(&player, 50.0, 302.0).as_deref(), Some("line"));
    assert_eq!(hit(&player, 50.0, 320.0), None);
}

#[test]
fn an_even_odd_hole_in_a_compound_path_is_not_tappable() {
    let player = player();
    assert_eq!(hit(&player, 210.0, 210.0).as_deref(), Some("ring"));
    assert_eq!(hit(&player, 250.0, 250.0), None);
}

#[test]
fn text_and_images_are_tappable_over_their_box() {
    let player = player();
    assert_eq!(hit(&player, 350.0, 20.0).as_deref(), Some("label"));
    assert_eq!(hit(&player, 25.0, 225.0).as_deref(), Some("photo"));
    assert_eq!(hit(&player, 60.0, 260.0), None);
}

#[test]
fn a_tap_on_a_child_fires_the_listener_on_its_group() {
    let mut player = player();
    let fired = player
        .pointer_event(ListenerEventKind::PointerDown, 420.0, 220.0)
        .expect("valid document");
    assert_eq!(fired, vec!["tap-button".to_owned()]);
    // The child itself is what was hit.
    assert_eq!(hit(&player, 420.0, 220.0).as_deref(), Some("icon"));
}

#[test]
fn a_tap_on_text_fires_its_listener() {
    let mut player = player();
    let fired = player
        .pointer_event(ListenerEventKind::PointerDown, 330.0, 10.0)
        .expect("valid document");
    assert_eq!(fired, vec!["tap-label".to_owned()]);
}

/// A label or an icon drawn over a button has no listener of its own, and
/// must not swallow the tap meant for the button under it.
#[test]
fn a_tap_passes_through_artwork_nobody_listens_to() {
    let mut player = player();
    assert_eq!(hit(&player, 405.0, 205.0).as_deref(), Some("badge"));
    let fired = player
        .pointer_event(ListenerEventKind::PointerDown, 405.0, 205.0)
        .expect("valid document");
    assert_eq!(fired, vec!["tap-button".to_owned()]);
}
