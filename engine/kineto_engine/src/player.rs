use std::sync::Arc;
use std::collections::{HashMap, HashSet};

use crate::animation::blend::{blend_ordered, mix_samples, LayerSample};
use crate::animation::rest_values::rest_values_for;
use crate::animation::{evaluate_animation, static_property_key, NodeOverrides, PropertyValue};
use crate::bindings::apply_bindings;
use crate::render::assets::AssetCache;
use crate::bones::fk_solver::hold;
use crate::bones::ik_evaluator::evaluate_skeletal_from_fk;
use crate::bones::{
    bones_from_document, ik_chains_from_document, ik_targets_from_document, solve_fk, Matrix4,
    Point2, RuntimeBone, RuntimeIkTarget,
};
use crate::format;
use crate::hierarchy::{
    apply_point, group_carry_deltas, invert, multiply, parent_map, Affine, IDENTITY,
};
use crate::state_machine::blend_states::weights_for_state;
use crate::state_machine::{
    layers_of, LayerGraph, SmEvalState, SmEvaluator, SmInputValues, TransitionManager,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TapTarget {
    pub node_id: String,
    pub node_name: String,
}

enum ListenerWrite {
    Bool(String, bool),
    /// Input id plus its authored default, captured while the document is in
    /// scope. The flip itself happens at apply time against the live value —
    /// two toggles on one input in one event must compound, not cancel.
    ToggleBool(String, bool),
    Number(String, f64),
    Trigger(String),
}

#[derive(Debug)]
pub struct EvaluatedFrame {
    pub current_time: f64,
    pub active_animation_id: Option<String>,
    pub node_overrides: HashMap<String, NodeOverrides>,
    pub fk: HashMap<String, Matrix4>,
    /// World positions used by IK and constraints. Input travel boxes stay
    /// centered on the authored positions in the document.
    pub ik_targets: Vec<RuntimeIkTarget>,
}

#[derive(Debug, Clone)]
struct MachineRuntimeState {
    /// The base layer's evaluation state, which is also what the pre-layers
    /// API (`active_state`, `active_transition`, `transition_progress`)
    /// reports.
    eval_state: SmEvalState,
    /// Every other layer's own state, keyed by layer id.
    ///
    /// Each carries its own elapsed seconds, so a Face layer sitting in a
    /// two-second state and a Mouth layer flicking between short ones keep
    /// independent clocks — the whole point of layers being independent
    /// systems rather than one graph.
    layer_states: HashMap<String, SmEvalState>,
    input_values: SmInputValues,
}

impl MachineRuntimeState {
    fn new() -> Self {
        Self {
            eval_state: SmEvalState::default(),
            layer_states: HashMap::new(),
            input_values: SmInputValues::default(),
        }
    }

    fn state_of(&self, graph: &LayerGraph<'_>) -> SmEvalState {
        if graph.is_base() {
            self.eval_state.clone()
        } else {
            self.layer_states
                .get(&graph.id())
                .cloned()
                .unwrap_or_default()
        }
    }

    fn set_state_of(&mut self, graph: &LayerGraph<'_>, state: SmEvalState) {
        if graph.is_base() {
            self.eval_state = state;
        } else {
            self.layer_states.insert(graph.id(), state);
        }
    }
}

/// Rust-only runtime player for M7.7.
///
/// The player owns `.kvk` bytes and reparses the FlatBuffer zero-copy for each
/// tick. That keeps the API simple while the FFI/rendering layers are still
/// under construction.
#[derive(Debug, Clone)]
pub struct KinetoPlayer {
    /// Verified by `load` and never written to again; `document` relies on it.
    bytes: Vec<u8>,
    /// The images and fonts in `bytes`, opened when first drawn.
    assets: Arc<AssetCache>,
    active_animation_id: Option<String>,
    /// Where each pointer-following target is being asked to go, and how fast
    /// it is currently travelling. Empty until a pointer event names one.
    follow_desired: HashMap<String, (f64, f64)>,
    follow_position: HashMap<String, (f64, f64)>,
    follow_velocity: HashMap<String, (f64, f64)>,
    current_time: f64,
    /// Ping-pong playback direction: `1` forward, `-1` backward. Meaningless
    /// for other loop modes. Tracked explicitly rather than re-derived from
    /// `current_time` each tick — deriving it from the bounced time alone
    /// loses cycle parity and freezes the clip at its end under real
    /// per-frame ticking.
    direction: i8,
    play_state: PlayState,
    machines: HashMap<String, MachineRuntimeState>,
    /// Sounds fired since the host last collected them.
    ///
    /// The engine has no audio device and a `.kvk` carries no sound files, so
    /// firing a sound means *telling the host*. Buffered rather than returned
    /// from `advance`, because a listener fires one outside any tick.
    fired_audio_event_ids: Vec<String>,
    /// The subjects the pointer is over right now: the hit subject and every
    /// group around it, innermost first. Pointer Enter and Exit are edges of
    /// this set, so the engine has to remember it — hit testing where the
    /// pointer is *now* can never find the subject it just left.
    hovered: Vec<String>,
}

impl KinetoPlayer {
    /// Opens a `.kvk`, refusing one that is malformed, that needs a newer
    /// runtime, or that asks for something no document can mean
    /// ([`format::validate`]).
    pub fn load(bytes: impl Into<Vec<u8>>) -> Result<Self, format::LoadError> {
        let bytes = bytes.into();
        let document = format::load(&bytes)?;
        // Before `validate`: a newer file may hold values this engine would
        // call damaged.
        if document.version() > format::NEWEST_READABLE_VERSION {
            return Err(format::LoadError::NewerVersion(document.version()));
        }
        format::validate(&document)?;
        let mut machines = HashMap::new();
        for machine in document.state_machines().unwrap_or_default() {
            machines.insert(machine.id().to_owned(), MachineRuntimeState::new());
        }

        Ok(Self {
            bytes,
            assets: Arc::default(),
            fired_audio_event_ids: Vec::new(),
            hovered: Vec::new(),
            active_animation_id: None,
            follow_desired: HashMap::new(),
            follow_position: HashMap::new(),
            follow_velocity: HashMap::new(),
            current_time: 0.0,
            direction: 1,
            play_state: PlayState::Stopped,
            machines,
        })
    }

    pub fn current_time(&self) -> f64 {
        self.current_time
    }

    pub fn play_state(&self) -> PlayState {
        self.play_state
    }

    pub fn play(&mut self) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        if self.active_animation_id.is_none() {
            let doc = self.document()?;
            let animations = doc.animations().unwrap_or_default();
            if !animations.is_empty() {
                self.active_animation_id = Some(animations.get(0).id().to_owned());
            }
        }
        self.play_state = PlayState::Playing;
        self.evaluate_frame()
    }

    pub fn pause(&mut self) {
        self.play_state = PlayState::Paused;
    }

    pub fn stop(&mut self) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        self.play_state = PlayState::Stopped;
        self.current_time = 0.0;
        self.direction = 1;
        self.evaluate_frame()
    }

    pub fn seek(&mut self, time: f64) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        self.current_time = seconds(time);
        // Scrubbing always resumes forward — see Dart Playback.seek.
        self.direction = 1;
        self.evaluate_frame()
    }

    pub fn select_animation(
        &mut self,
        animation_id: &str,
    ) -> Result<(), format::InvalidFlatbuffer> {
        let doc = self.document()?;
        if doc
            .animations()
            .unwrap_or_default()
            .iter()
            .any(|animation| animation.id() == animation_id)
        {
            self.active_animation_id = Some(animation_id.to_owned());
            self.current_time = 0.0;
            self.direction = 1;
        }
        Ok(())
    }

    pub fn advance(&mut self, dt: f64) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        let delta = seconds(dt);
        self.chase_following_targets(delta);
        self.advance_state_machines(delta)?;

        if self.play_state == PlayState::Playing {
            if let Some((duration, loop_mode)) = self.active_animation_timing()? {
                match loop_mode {
                    format::LoopMode::PingPong => self.advance_ping_pong(delta, duration),
                    _ => {
                        self.current_time += delta;
                        self.clamp_or_loop(duration, loop_mode);
                    }
                }
            }
        }

        self.evaluate_frame()
    }

    pub fn set_bool(
        &mut self,
        state_machine_id: &str,
        input_name: &str,
        value: bool,
    ) -> Result<(), String> {
        let input_id = self.find_input_id(state_machine_id, input_name, format::InputKind::Bool)?;
        let machine = self
            .machines
            .get_mut(state_machine_id)
            .ok_or_else(|| format!("Unknown state machine id \"{state_machine_id}\""))?;
        machine.input_values = machine.input_values.clone().set_bool(input_id, value);
        Ok(())
    }

    /// Sets a number input, in the units its author chose.
    ///
    /// The value is kept as given: blend states compare it with thresholds that can
    /// lie anywhere. A property binding reads `0..1` and clamps to that, so raw
    /// pointer coordinates pin the property rather than fling the rig off-canvas.
    pub fn set_number(
        &mut self,
        state_machine_id: &str,
        input_name: &str,
        value: f64,
    ) -> Result<(), String> {
        let input_id =
            self.find_input_id(state_machine_id, input_name, format::InputKind::Number)?;
        let machine = self
            .machines
            .get_mut(state_machine_id)
            .ok_or_else(|| format!("Unknown state machine id \"{state_machine_id}\""))?;
        // Not a number reads as zero, as it already did where it is clamped.
        let value = if value.is_nan() { 0.0 } else { value.clamp(-1e9, 1e9) };
        machine.input_values = machine.input_values.clone().set_number(input_id, value);
        Ok(())
    }

    pub fn set_trigger(&mut self, state_machine_id: &str, input_name: &str) -> Result<(), String> {
        let input_id =
            self.find_input_id(state_machine_id, input_name, format::InputKind::Trigger)?;
        let machine = self
            .machines
            .get_mut(state_machine_id)
            .ok_or_else(|| format!("Unknown state machine id \"{state_machine_id}\""))?;
        machine.input_values = machine.input_values.clone().queue_trigger(input_id);
        Ok(())
    }

    pub fn active_state(&self, state_machine_id: &str) -> Option<&str> {
        self.machines
            .get(state_machine_id)
            .and_then(|machine| machine.eval_state.active_state_id.as_deref())
    }

    pub fn active_transition(&self, state_machine_id: &str) -> Option<&str> {
        self.machines
            .get(state_machine_id)
            .and_then(|machine| machine.eval_state.active_transition_id.as_deref())
    }

    /// [`Self::transition_progress`] for a host: 0 without a transition, and an
    /// error for a machine the document does not have.
    pub fn checked_transition_progress(&self, state_machine_id: &str) -> Result<f64, String> {
        if !self.machines.contains_key(state_machine_id) {
            return Err(format!("Unknown state machine id \"{state_machine_id}\""));
        }
        Ok(self.transition_progress(state_machine_id).unwrap_or(0.0))
    }

    pub fn transition_progress(&self, state_machine_id: &str) -> Option<f64> {
        let machine_state = self.machines.get(state_machine_id)?;
        let transition_id = machine_state.eval_state.active_transition_id.as_deref()?;
        let document = self.document().ok()?;
        let machine = document
            .state_machines()
            .unwrap_or_default()
            .iter()
            .find(|machine| machine.id() == state_machine_id)?;
        let transition = machine
            .transitions()
            .unwrap_or_default()
            .iter()
            .find(|transition| transition.id() == transition_id)?;
        Some(TransitionManager::progress(
            &machine_state.eval_state,
            transition,
        ))
    }

    /// The interactive target under a point, if any.
    ///
    /// Targets are checked before artwork: a hit area is deliberately drawn
    /// over the thing it covers, and it is usually larger, so answering with
    /// the drawing underneath would make the region useless.
    pub fn hit_test_targets(
        &self,
        x: f64,
        y: f64,
    ) -> Result<Option<String>, format::InvalidFlatbuffer> {
        // Authored positions, matching the editor
        // (`preview_pointer_drive.dart:193`) and the travel box
        // `apply_bindings` maps into. The evaluated position is where the
        // target currently sits *inside* that box — reading it here made a
        // bound target untouchable, because with its input at rest the target
        // sits against one edge and the box appeared to move with it.
        let document = self.document()?;
        for target in document.ik_targets().unwrap_or_default().iter() {
            if !target.interactive() {
                continue;
            }
            let (half_w, half_h) = (
                target.extent_w() as f64 / 2.0,
                target.extent_h() as f64 / 2.0,
            );
            if half_w <= 0.0 || half_h <= 0.0 {
                continue;
            }
            let (cx, cy) = (target.position_x() as f64, target.position_y() as f64);
            if (x - cx).abs() <= half_w && (y - cy).abs() <= half_h {
                return Ok(Some(target.id().to_owned()));
            }
        }
        Ok(None)
    }

    /// Delivers a pointer event at a document point to whatever listens there.
    ///
    /// This is the whole point of listeners: a tap drives an input without the
    /// host knowing which input, or that there is a state machine at all.
    /// Returns the ids of the listeners that fired.
    ///
    /// Enter and Exit are edges of the hover set the engine keeps, not hit
    /// tests at the event's point (the point an Exit arrives at is, by
    /// definition, no longer over the subject it leaves):
    ///
    /// - `PointerDown` first moves the hover to the point — firing Exit for
    ///   what it left and Enter for what it reached — then fires Down there.
    ///   A finger that lands on a button has entered it.
    /// - `PointerUp` fires Up where the pointer is; the hover stays, because a
    ///   mouse button released over a button is still over it.
    /// - `PointerEnter` is "the pointer arrived here": the same as a move.
    /// - `PointerExit` is "the pointer is gone" — a touch lifted, or a mouse
    ///   left the view. Everything hovered fires Exit and the set empties, so
    ///   a hover effect never sticks after the finger that caused it lifts.
    ///
    /// Moves between those go through [`Self::pointer_moved`].
    pub fn pointer_event(
        &mut self,
        event: format::ListenerEventKind,
        x: f64,
        y: f64,
    ) -> Result<Vec<String>, format::InvalidFlatbuffer> {
        let subjects = self.subjects_at(x, y)?;
        // Pointer-driven number inputs take the cursor's normalised position,
        // whether or not it landed on anything. The editor drives them from
        // the canvas box (`preview_pointer_drive.dart:255-266`); the runtime
        // had no source field at all, so a document with a pointer-driven
        // input sat still unless the host app knew to feed it.
        self.drive_pointer_inputs(x, y)?;
        self.drive_target_extent_bindings(x, y)?;

        // A lifted or cancelled finger is "the pointer is no longer down":
        // every following target reverts to its authored position at once
        // rather than easing back, because `TargetFollowScope` has no reading
        // for "keep chasing the last spot" (`preview_pointer_drive.dart:124`).
        //
        // Holding the last position instead is what made the animation appear
        // to freeze after a tap: the follow wins over the keyframes, so a
        // target left parked there never moved again.
        if event == format::ListenerEventKind::PointerUp
            || event == format::ListenerEventKind::PointerExit
        {
            self.follow_desired.clear();
            self.follow_position.clear();
            self.follow_velocity.clear();
        } else {
            self.aim_following_targets(x, y)?;
        }

        match event {
            format::ListenerEventKind::PointerExit => {
                let left = std::mem::take(&mut self.hovered);
                self.fire_listeners(&left, format::ListenerEventKind::PointerExit)
            }
            format::ListenerEventKind::PointerEnter => self.move_hover(subjects),
            format::ListenerEventKind::PointerDown => {
                let mut fired = self.move_hover(subjects.clone())?;
                fired.extend(self.fire_listeners(&subjects, event)?);
                Ok(fired)
            }
            _ => self.fire_listeners(&subjects, event),
        }
    }

    /// What the pointer is over at a document point: the hit subject, then
    /// every group around it, innermost first. Empty over nothing.
    ///
    /// Artwork nobody listens to is transparent to the pointer: a label or an
    /// icon drawn over a button leaves the button tappable. So the subject is
    /// the topmost hit that has a listener, on itself or on a group around it.
    ///
    /// A tap on a node is also a tap on every group around it: a listener on
    /// a group fires for any of its children, which is how a whole character
    /// or a button made of several shapes is made tappable — and hovering a
    /// child is hovering its group.
    fn subjects_at(&self, x: f64, y: f64) -> Result<Vec<String>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        let parents = crate::hierarchy::parent_map(&document);
        let with_groups = |subject: String| {
            let mut subjects = vec![subject];
            while let Some(parent) = parents.get(subjects.last().expect("non-empty")) {
                if subjects.contains(parent) {
                    break; // a malformed cycle
                }
                subjects.push(parent.clone());
            }
            subjects
        };
        if let Some(target_id) = self.hit_test_targets(x, y)? {
            return Ok(with_groups(target_id));
        }
        let listened: HashSet<&str> = document
            .state_machines()
            .unwrap_or_default()
            .iter()
            .flat_map(|machine| machine.listeners().unwrap_or_default())
            .map(|listener| listener.subject_id())
            .collect();
        if listened.is_empty() {
            return Ok(Vec::new());
        }
        let frame = self.evaluate_frame()?;
        let scene = crate::render::build_hit_scene(document, &frame, &self.assets);
        Ok(scene
            .commands
            .iter()
            .rev()
            .filter(|command| crate::render::hit_test::command_contains(command, x, y))
            .map(|command| with_groups(command.node_id.clone()))
            .find(|subjects| subjects.iter().any(|id| listened.contains(id.as_str())))
            .unwrap_or_default())
    }

    /// Moves the hover set to `subjects`: Exit for every subject the pointer
    /// left, then Enter for every one it reached. Moving within a subject —
    /// or from a child to its sibling inside the same group — fires nothing
    /// for what it is still over.
    fn move_hover(
        &mut self,
        subjects: Vec<String>,
    ) -> Result<Vec<String>, format::InvalidFlatbuffer> {
        let left: Vec<String> = self
            .hovered
            .iter()
            .filter(|s| !subjects.contains(s))
            .cloned()
            .collect();
        let entered: Vec<String> = subjects
            .iter()
            .filter(|s| !self.hovered.contains(s))
            .cloned()
            .collect();
        self.hovered = subjects;
        let mut fired = self.fire_listeners(&left, format::ListenerEventKind::PointerExit)?;
        fired.extend(self.fire_listeners(&entered, format::ListenerEventKind::PointerEnter)?);
        Ok(fired)
    }

    /// Runs every listener for `event` whose subject is one of `subjects`.
    fn fire_listeners(
        &mut self,
        subjects: &[String],
        event: format::ListenerEventKind,
    ) -> Result<Vec<String>, format::InvalidFlatbuffer> {
        if subjects.is_empty() {
            return Ok(Vec::new());
        }
        let document = self.document()?;
        let mut fired = Vec::new();
        let mut writes: Vec<(String, ListenerWrite)> = Vec::new();
        let mut audio: Vec<String> = Vec::new();

        for machine in document.state_machines().unwrap_or_default() {
            for listener in machine.listeners().unwrap_or_default() {
                if !subjects.iter().any(|s| s == listener.subject_id())
                    || listener.event() != event
                {
                    continue;
                }
                fired.push(listener.id().to_owned());

                // A `PlayAudio` listener writes no input at all:
                // it names a sound, which is reported to the host rather than
                // played here.
                if listener.action() == format::ListenerActionKind::PlayAudio {
                    if let Some(event_id) = listener.audio_event_id() {
                        audio.push(event_id.to_owned());
                    }
                    continue;
                }

                // Read the action first, then the input:
                // `input_id` is optional in the schema, and a listener that
                // names none is malformed rather than meaningful.
                let Some(input_id) = listener.input_id() else {
                    continue;
                };

                writes.push((
                    machine.id().to_owned(),
                    match listener.action() {
                        format::ListenerActionKind::SetBoolean => {
                            ListenerWrite::Bool(input_id.to_owned(), listener.bool_value())
                        }
                        format::ListenerActionKind::SetNumber => {
                            ListenerWrite::Number(input_id.to_owned(), listener.number_value() as f64)
                        }
                        format::ListenerActionKind::ToggleBoolean => ListenerWrite::ToggleBool(
                            input_id.to_owned(),
                            find_machine_input(machine, input_id)
                                .map(|input| input.default_bool_value())
                                .unwrap_or(false),
                        ),
                        format::ListenerActionKind::FireTrigger => {
                            ListenerWrite::Trigger(input_id.to_owned())
                        }
                        _ => continue,
                    },
                ));
            }
        }

        for (machine_id, write) in writes {
            let machine = self
                .machines
                .entry(machine_id)
                .or_insert_with(MachineRuntimeState::new);
            // Listeners address inputs by id, unlike the host API, which
            // addresses them by name: the ids are what the document stores.
            machine.input_values = match write {
                ListenerWrite::Bool(input_id, value) => {
                    machine.input_values.clone().set_bool(input_id, value)
                }
                ListenerWrite::ToggleBool(input_id, default_value) => {
                    let was = machine.input_values.bool_value(&input_id, default_value);
                    machine.input_values.clone().set_bool(input_id, !was)
                }
                ListenerWrite::Number(input_id, value) => {
                    machine.input_values.clone().set_number(input_id, value)
                }
                ListenerWrite::Trigger(input_id) => {
                    machine.input_values.clone().queue_trigger(input_id)
                }
            };
        }

        self.queue_fired_audio(audio);
        Ok(fired)
    }

    /// Takes the sounds fired since the last call, in the order they fired.
    ///
    /// Draining, not peeking: each firing must reach the host exactly once,
    /// and a host that polls every frame would otherwise replay the whole
    /// history. Never de-duplicated — the same sound twice is two firings,
    /// which is what a double-tap is.
    pub fn take_fired_audio_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.fired_audio_event_ids)
    }

    /// Keeps the latest firings for a host that takes them. One that never does,
    /// because it plays no sound, must not collect them for as long as it runs.
    fn queue_fired_audio(&mut self, fired: Vec<String>) {
        let queue = &mut self.fired_audio_event_ids;
        queue.extend(fired);
        queue.drain(..queue.len().saturating_sub(MAX_QUEUED_SOUNDS));
    }

    /// What the timeline's audio should be doing right now.
    ///
    /// One entry per audio clip that is audible at the current playhead, as
    /// `(track_id, asset_id, file_name, source_position_seconds, volume)`.
    /// `source_position` is the point *inside the file* that should be
    /// sounding, so a host can start a player there and keep it in step.
    ///
    /// The engine plays nothing and a `.kvk` carries no audio bytes: this is
    /// the runtime saying which file, where, and how loud, and the host
    /// deciding what to do about it.
    ///
    /// The timing rule is the editor's, unchanged: a clip occupies
    /// `[start_time, start_time + duration)`; `offset` is the in-point inside
    /// the asset; material past the end of the asset is silence rather than a
    /// stretched tail; a looping clip repeats `[offset, asset_duration)`.
    ///
    /// Which clips count follows what is on screen (runtime parity plan,
    /// part G):
    ///
    ///  * every enabled layer of every machine contributes the clip its
    ///    active state plays, on that state's own clock — so a state machine
    ///    that plays a clip plays its soundtrack too, not only the clip the
    ///    host selected;
    ///  * a blend state contributes each member clip, its volume scaled by
    ///    the member's weight, and a running transition crossfades the source
    ///    state's clips out and the destination's in;
    ///  * the host-selected clip, on the player's own playhead, sounds only
    ///    while no machine's base layer is posing the artboard — the same
    ///    precedence the pose follows;
    ///  * a ping-pong clip's way back is silent, as in the editor's preview
    ///    and the MP4 export: audio has no honest backwards;
    ///  * one entry per track: when two layers play the same clip, the lower
    ///    layer's clock wins.
    pub fn active_audio_clips(
        &self,
    ) -> Result<Vec<(String, String, String, f64, f64)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        let tracks = document.audio_tracks().unwrap_or_default();
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        let animations = document.animations().unwrap_or_default();

        // (clip id, time inside the clip, gain), in priority order.
        let mut sources: Vec<(String, f64, f64)> = Vec::new();
        let base_posed = self.machine_audio_sources(&document, &mut sources);
        if !base_posed {
            if let Some(clip_id) = self.active_animation_id.as_deref() {
                let reversed = self.direction < 0
                    && animations
                        .iter()
                        .find(|animation| animation.id() == clip_id)
                        .is_some_and(|animation| {
                            animation.loop_mode() == format::LoopMode::PingPong
                        });
                if !reversed {
                    sources.push((clip_id.to_owned(), self.current_time, 1.0));
                }
            }
        }
        if sources.is_empty() {
            return Ok(Vec::new());
        }

        let assets: HashMap<&str, (&str, f64)> = document
            .audio_assets()
            .unwrap_or_default()
            .iter()
            .map(|asset| {
                (
                    asset.id(),
                    (asset.name(), asset.duration() as f64),
                )
            })
            .collect();

        let mut seen: HashSet<&str> = HashSet::new();
        let mut audible = Vec::new();
        for (clip_id, time, gain) in &sources {
            for track in tracks.iter() {
                if track.mute() || track.clip_id() != clip_id || seen.contains(track.id()) {
                    continue;
                }
                let Some(&(file_name, asset_duration)) = assets.get(track.asset_id()) else {
                    // A clip whose asset never travelled: nothing to name, so
                    // nothing to say.
                    continue;
                };
                let Some(source_position) = track_source_position(&track, asset_duration, *time)
                else {
                    continue;
                };
                seen.insert(track.id());
                audible.push((
                    track.id().to_owned(),
                    track.asset_id().to_owned(),
                    file_name.to_owned(),
                    source_position,
                    ((track.volume() as f64) * gain).clamp(0.0, 1.0),
                ));
            }
        }
        Ok(audible)
    }

    /// The clips every machine's layers are playing, as
    /// `(clip_id, time_in_clip, gain)`, appended to `sources` in stack order.
    ///
    /// Returns whether any machine's base layer resolved to a clip the
    /// document carries — the condition under which the pose ignores the
    /// host-selected clip, and so the soundtrack does too.
    fn machine_audio_sources(
        &self,
        document: &format::Document<'_>,
        sources: &mut Vec<(String, f64, f64)>,
    ) -> bool {
        let animations = document.animations().unwrap_or_default();
        let numbers = self.number_values();
        let lookup = |id: &str| numbers.get(id).copied();
        let mut base_posed = false;

        for machine in document.state_machines().unwrap_or_default() {
            let Some(runtime) = self.machines.get(machine.id()) else {
                continue;
            };
            for graph in layers_of(machine) {
                if !graph.enabled() {
                    continue;
                }
                let state = runtime.state_of(&graph);
                // A layer that has never advanced is not running: nothing has
                // started its clock, so nothing sounds yet.
                let Some(active_id) = state.active_state_id.as_deref() else {
                    continue;
                };

                // (state id, elapsed seconds in it, gain)
                let mut holders: Vec<(&str, f64, f64)> = Vec::new();
                let transition = state
                    .active_transition_id
                    .as_deref()
                    .and_then(|id| graph.find_transition(id));
                match transition {
                    Some(transition) => {
                        let progress =
                            TransitionManager::eased_progress(&state, transition).clamp(0.0, 1.0);
                        holders.push((
                            transition.from_state_id(),
                            state.source_state_elapsed_seconds,
                            1.0 - progress,
                        ));
                        holders.push((
                            transition.to_state_id(),
                            state.destination_state_elapsed_seconds,
                            progress,
                        ));
                    }
                    None => holders.push((active_id, state.source_state_elapsed_seconds, 1.0)),
                }

                for (state_id, elapsed, gain) in holders {
                    let Some(sm_state) = graph.find_state(state_id) else {
                        continue;
                    };
                    for entry in weights_for_state(sm_state, &lookup) {
                        let weight = entry.weight * gain;
                        let Some(animation) =
                            animations.iter().find(|a| a.id() == entry.clip_id)
                        else {
                            continue;
                        };
                        if graph.is_base() {
                            base_posed = true;
                        }
                        if weight <= 0.0 {
                            continue;
                        }
                        let Some(time) = audible_clip_time(&animation, elapsed) else {
                            continue;
                        };
                        sources.push((entry.clip_id, time, weight));
                    }
                }
            }
        }
        base_posed
    }

    /// Every audio file the document refers to, as
    /// `(asset_id, file_name, duration_seconds)`.
    ///
    /// The catalogue a host needs to *ask for* files: a `.kvk` names the audio
    /// it wants and carries none of it, so a reference app has to be able to
    /// say "this document needs calm-inspiring-technologie.mp3" before
    /// anything is bound.
    ///
    /// Covers timeline tracks and machine sounds alike — both resolve through
    /// the same assets.
    pub fn audio_assets(&self) -> Result<Vec<(String, String, f64)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(document
            .audio_assets()
            .unwrap_or_default()
            .iter()
            .map(|asset| {
                (
                    asset.id().to_owned(),
                    asset.name().to_owned(),
                    asset.duration() as f64,
                )
            })
            .collect())
    }

    /// The document's state machines, as `(id, name)`.
    ///
    /// Introspection for a host that has to *show* a document rather than
    /// drive a known one — a reference app's machine picker.
    pub fn state_machines(&self) -> Result<Vec<(String, String)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(document
            .state_machines()
            .unwrap_or_default()
            .iter()
            .map(|machine| (machine.id().to_owned(), machine.name().to_owned()))
            .collect())
    }

    /// One machine's inputs, as `(id, name, kind, default_bool, default_number)`.
    ///
    /// `kind` is the schema ordinal: 0 bool, 1 trigger, 2 number. Empty when
    /// no machine carries `machine_id`, which is the same answer as a machine
    /// with no inputs — a host renders both as "nothing to drive".
    pub fn machine_inputs(
        &self,
        machine_id: &str,
    ) -> Result<Vec<(String, String, u8, bool, f64)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        for machine in document.state_machines().unwrap_or_default() {
            if machine.id() != machine_id {
                continue;
            }
            return Ok(machine
                .inputs()
                .unwrap_or_default()
                .iter()
                .map(|input| {
                    (
                        input.id().to_owned(),
                        input.name().to_owned(),
                        input.kind().0 as u8,
                        input.default_bool_value(),
                        input.default_number_value() as f64,
                    )
                })
                .collect());
        }
        Ok(Vec::new())
    }

    /// The document's animation clips, as `(id, name, duration_seconds)`.
    pub fn animations(&self) -> Result<Vec<(String, String, f64)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(document
            .animations()
            .unwrap_or_default()
            .iter()
            .map(|clip| {
                (
                    clip.id().to_owned(),
                    clip.name().to_owned(),
                    clip.duration() as f64,
                )
            })
            .collect())
    }

    /// The document's audio events, as `(id, name, source_name)`.
    ///
    /// A `.kvk` carries no sound files, so this is how a host maps a reported
    /// firing onto whatever audio it ships.
    pub fn audio_events(
        &self,
    ) -> Result<Vec<(String, String, Option<String>)>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(document
            .audio_events()
            .unwrap_or_default()
            .iter()
            .map(|event| {
                (
                    event.id().to_owned(),
                    event.name().to_owned(),
                    event.source_name().map(|name| name.to_owned()),
                )
            })
            .collect())
    }

    pub fn hit_test_document_point(
        &self,
        x: f64,
        y: f64,
    ) -> Result<Option<TapTarget>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        // Hit-test the pose on screen, not the authored one: the drawn
        // geometry of this frame (deformed, morphed, composed through every
        // group and attachment), front to back in its paint order.
        // Every node kind the renderer draws can be hit, not only
        // rectangles and ellipses.
        let frame = self.evaluate_frame()?;
        let scene = crate::render::build_hit_scene(document, &frame, &self.assets);
        Ok(scene
            .commands
            .iter()
            .rev()
            .find(|command| crate::render::hit_test::command_contains(command, x, y))
            .map(|command| TapTarget {
                node_id: command.node_id.clone(),
                node_name: command.node_name.clone(),
            }))
    }

    pub fn current_frame(&self) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        self.evaluate_frame()
    }

    /// What `frame` looks like, for a renderer. Images and fonts are opened the
    /// first time they are drawn and kept.
    pub fn render_scene(
        &self,
        frame: &EvaluatedFrame,
    ) -> Result<crate::render::RenderScene, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(crate::render::build_render_scene_with(document, frame, &self.assets))
    }

    pub fn document(&self) -> Result<format::Document<'_>, format::InvalidFlatbuffer> {
        // SAFETY: `load` verified these bytes, and nothing changes them.
        Ok(unsafe { format::reopen(&self.bytes) })
    }

    fn advance_state_machines(&mut self, delta: f64) -> Result<(), format::InvalidFlatbuffer> {
        let document = self.document()?;
        let mut next = self.machines.clone();
        let mut fired_audio: Vec<String> = Vec::new();
        for machine in document.state_machines().unwrap_or_default() {
            let state = next
                .entry(machine.id().to_owned())
                .or_insert_with(MachineRuntimeState::new);
            // Every layer advances against the same input snapshot and the
            // same dt, in stack order, so a trigger one layer consumes is
            // still visible to the layers above it this frame. Consumption is
            // collected after the whole machine has advanced, never mid-loop.
            let snapshot = state.input_values.clone();
            let mut cleared = snapshot.clear_triggers();
            for graph in layers_of(machine) {
                if !graph.enabled() {
                    continue;
                }
                let result =
                    SmEvaluator::advance_layer(graph, &state.state_of(&graph), &snapshot, delta);
                state.set_state_of(&graph, result.state);
                fired_audio.extend(result.fired_audio_event_ids);
                // Any layer's non-trigger writes are already in `snapshot`;
                // only the trigger clearing needs merging back.
                cleared = result.input_values;
            }
            state.input_values = cleared;
        }
        self.machines = next;
        self.queue_fired_audio(fired_audio);
        Ok(())
    }

    /// Folds every enabled layer above the base into `base_overrides`, in
    /// stack order, through the shared value-level seam.
    ///
    /// Each layer contributes only the properties its own active clip
    /// animates, sampled at that layer's own elapsed seconds and wrapped into
    /// the clip's duration, so layers of different lengths stay in phase with
    /// their own loop. Later layers win where two of them animate the same
    /// property; everything else falls through to the layers below and, in the
    /// end, to the document's rest pose.
    fn apply_layer_poses(
        &self,
        document: &format::Document<'_>,
        base_overrides: HashMap<String, NodeOverrides>,
    ) -> HashMap<String, NodeOverrides> {
        let numbers = self.number_values();
        let mut samples = Vec::new();
        for machine in document.state_machines().unwrap_or_default() {
            let Some(runtime) = self.machines.get(machine.id()) else {
                continue;
            };
            let clocks: HashMap<String, SmEvalState> = layers_of(machine)
                .iter()
                .filter(|graph| !graph.is_base())
                .map(|graph| (graph.id(), runtime.state_of(graph)))
                .filter(|(_, state)| state.active_state_id.is_some())
                .collect();
            samples.extend(layer_samples(
                document,
                machine,
                &clocks,
                &HashSet::new(),
                &numbers,
            ));
        }
        fold_layer_samples(document, base_overrides, samples)
    }

    fn evaluate_frame(&self) -> Result<EvaluatedFrame, format::InvalidFlatbuffer> {
        let document = self.document()?;
        let active_animation = self.active_animation_at(document);
        // A transition crossfades, rather than cutting. `eased_progress` has
        // existed since the transition manager was written and its only caller
        // was a test: the runtime kept the *source* state active for the whole
        // duration and switched at the end, so every transition was a hard cut
        // on device while the editor faded.
        let mut node_overrides = match self.transition_pose(&document) {
            Some(pose) => pose,
            None => match self.blend_pose(&document) {
                Some(pose) => pose,
                None => active_animation
                    .map(|(animation, time)| evaluate_animation(&animation, time))
                    .unwrap_or_default(),
            },
        };
        // Layers above the base fold in on top, each sampled at its own clock.
        // The base layer keeps taking `current_time` — it is the
        // clock `seek`, the loop mode and the host API all operate on — so a
        // document with no extra layers produces byte-for-byte the pose it
        // always did and never reaches the fold at all.
        node_overrides = self.apply_layer_poses(&document, node_overrides);
        // Merged over the clip's own overrides: a bound property beats a
        // keyframed one on the same property.
        apply_bindings(&document, &self.number_values(), &mut node_overrides);

        let mut bones = bones_from_document(&document);
        let mut stretches = HashMap::new();
        for bone in &mut bones {
            let Some(overrides) = node_overrides.get(&bone.id) else {
                continue;
            };
            if let Some(rotation) = overrides.scalar("boneRotation") {
                bone.local_rotation = rotation;
            }
            // Stretch. This used to export as BoneRotation — the "closest
            // analogue" — which not only failed to stretch the bone but
            // *overwrote* any real rotation track on it, because overrides are
            // keyed by property.
            if let Some(length) = overrides.scalar("boneLength") {
                let original = bone.length;
                bone.length = length.max(0.0);
                let change = bone.length - original;
                if change.abs() > 1e-9 {
                    stretches.insert(bone.id.clone(), (original, change));
                }
            }
            // A keyed joint move, in the space of `local_x/y`.
            // Only the posed bone moves: the bind pose skinning measures
            // against is solved from the file, so the artwork the bone
            // carries follows the joint — as `bonesForFrame` does in Dart.
            if let Some(x) = overrides.scalar("bonePositionX") {
                bone.local_position.x = x;
            }
            if let Some(y) = overrides.scalar("bonePositionY") {
                bone.local_position.y = y;
            }
        }

        // A connected joint follows the change in its parent's length.
        // Test the setup coordinates so keyed joint offsets remain additive.
        if !stretches.is_empty() {
            for (bone, setup) in bones.iter_mut().zip(document.bones().unwrap_or_default()) {
                let Some(&(length, change)) = setup.parent_id().and_then(|id| stretches.get(id))
                else {
                    continue;
                };
                if setup.local_x().abs() < 0.5 && (f64::from(setup.local_y()) - length).abs() < 0.5
                {
                    bone.local_position.y += change;
                }
            }
        }

        let mut targets = ik_targets_from_document(&document);
        for target in &mut targets {
            if let Some(overrides) = node_overrides.get(&target.id) {
                if let Some(x) = overrides.scalar("ikTargetPositionX") {
                    target.position.x = x;
                }
                if let Some(y) = overrides.scalar("ikTargetPositionY") {
                    target.position.y = y;
                }
            }
        }

        // A group carries the targets inside it, the way it carries the
        // artwork inside it. Applied after the keyframes, which
        // are authored in the same space as the stored position, and before
        // the solve, which reads world space.
        let carries = group_carry_deltas(&document, &node_overrides);
        let mut roots_before_groups = HashMap::new();
        if !carries.is_empty() {
            // A group carries the rig rooted in it, too: root bones only,
            // because FK carries their children off them.
            for bone in &mut bones {
                let Some(group_id) = bone.group_id.as_deref() else {
                    continue;
                };
                if bone.parent_id.is_some() {
                    continue;
                }
                let Some(delta) = carries.get(group_id) else {
                    continue;
                };
                roots_before_groups
                    .insert(bone.id.clone(), (bone.local_position, bone.local_rotation));
                let (x, y) = apply_point(*delta, bone.local_position.x, bone.local_position.y);
                bone.local_position.x = x;
                bone.local_position.y = y;
                bone.local_rotation += delta[1].atan2(delta[0]);
            }
        }
        let initial_fk = solve_fk(&bones);
        if !node_overrides.is_empty() {
            carry_targets(
                &document,
                &bones,
                &initial_fk,
                &carries,
                &roots_before_groups,
                &mut targets,
            );
        }
        // A live follow point is already in document space. It wins over
        // the carried key or binding for both IK and downstream constraints.
        if !self.follow_position.is_empty() {
            for target in &mut targets {
                if let Some(&point) = self.follow_position.get(&target.id) {
                    (target.position.x, target.position.y) = point;
                }
            }
        }
        let chains = ik_chains_from_document(&document);
        let mut fk = evaluate_skeletal_from_fk(&bones, &chains, &targets, initial_fk);

        // Constraints run last, on the posed targets: an iris follows the
        // target *after* the timeline has moved it. Their result
        // is written back as node overrides, which is how the rest of the
        // pipeline — renderer included — already reads a posed node.
        let target_positions: HashMap<String, (f64, f64)> = targets
            .iter()
            .map(|target| {
                (
                    target.id.clone(),
                    (target.position.x, target.position.y),
                )
            })
            .collect();
        // Bones first, right after FK and IK, as the editor's skeletal solve
        // does; then shapes, which may follow a bone.
        crate::bones::constraints::solve_bone_constraints(
            &document,
            &mut fk,
            &target_positions,
            &node_overrides,
        );
        let posed = crate::bones::constraints::solve_shape_constraints_with_bones(
            &document,
            &target_positions,
            &node_overrides,
            &fk,
        );
        let mut node_overrides = node_overrides;
        for (node_id, pose) in posed {
            let entry = node_overrides.entry(node_id).or_default();
            use crate::animation::PropertyValue;
            entry.values.insert("positionX", PropertyValue::Scalar(pose.x));
            entry.values.insert("positionY", PropertyValue::Scalar(pose.y));
            entry
                .values
                .insert("rotation", PropertyValue::Scalar(pose.rotation));
            entry
                .values
                .insert("scaleX", PropertyValue::Scalar(pose.scale_x));
            entry
                .values
                .insert("scaleY", PropertyValue::Scalar(pose.scale_y));
        }

        Ok(EvaluatedFrame {
            current_time: self.current_time,
            active_animation_id: active_animation
                .map(|(animation, _)| animation.id().to_owned()),
            node_overrides,
            fk,
            ik_targets: targets,
        })
    }

    /// Every machine's number inputs in one map, plus the declared defaults
    /// for inputs nobody has set. Bindings address inputs by id and do not
    /// care which machine declared one, and a document that ships a default
    /// should look the same on frame zero as it does after the host echoes
    /// that default back.
    fn number_values(&self) -> HashMap<String, f64> {
        let mut values = HashMap::new();
        if let Ok(document) = self.document() {
            for machine in document.state_machines().unwrap_or_default() {
                for input in machine.inputs().unwrap_or_default() {
                    if input.kind() == format::InputKind::Number {
                        values.insert(input.id().to_owned(), input.default_number_value() as f64);
                    }
                }
            }
        }
        for machine in self.machines.values() {
            for (input_id, value) in &machine.input_values.number_values {
                values.insert(input_id.clone(), value.0);
            }
        }
        values
    }

    fn active_animation(&self) -> Result<Option<format::Animation<'_>>, format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(self.active_animation_from(document))
    }

    fn active_animation_timing(
        &self,
    ) -> Result<Option<(f64, format::LoopMode)>, format::InvalidFlatbuffer> {
        Ok(self
            .active_animation()?
            .map(|animation| (animation.duration() as f64, animation.loop_mode())))
    }

    /// The clip to pose from, and the time to sample it at.
    ///
    /// A machine-driven clip runs on its state's clock; everything else runs
    /// on the player's own playhead, which is what `seek` and the loop mode
    /// operate on.
    fn active_animation_at<'a>(
        &self,
        document: format::Document<'a>,
    ) -> Option<(format::Animation<'a>, f64)> {
        let animations = document.animations().unwrap_or_default();
        if let Some((id, elapsed)) = self.active_clip_from_state_machine(document) {
            if let Some(animation) = animations.iter().find(|animation| animation.id() == id) {
                let time = looped_time(&animation, elapsed);
                return Some((animation, time));
            }
        }
        self.active_animation_from(document)
            .map(|animation| (animation, self.current_time))
    }

    fn active_animation_from<'a>(
        &self,
        document: format::Document<'a>,
    ) -> Option<format::Animation<'a>> {
        let animations = document.animations().unwrap_or_default();
        if animations.is_empty() {
            return None;
        }

        if let Some(id) = self.active_clip_id_from_state_machine(document) {
            if let Some(animation) = animations.iter().find(|animation| animation.id() == id) {
                return Some(animation);
            }
        }

        if let Some(id) = self.active_animation_id.as_deref() {
            if let Some(animation) = animations.iter().find(|animation| animation.id() == id) {
                return Some(animation);
            }
        }

        Some(animations.get(0))
    }

    /// Delivers a pointer *move* — a drag, not a tap.
    ///
    /// Deliberately not a `ListenerEventKind`: the editor has no Move
    /// listener, and inventing one in the runtime's copy of that enum would
    /// put the two out of step. A move is continuous input, not a discrete
    /// event, so it drives the things that read the pointer continuously and
    /// fires no listeners at all.
    ///
    /// Without this a following target only updated on tap, so "look at my
    /// finger" meant "look where I last tapped".
    ///
    /// The only listeners a move fires are Pointer Enter and Exit, as the
    /// pointer crosses a subject's edge (see [`Self::pointer_event`]); a mouse
    /// hovering without a button down is a move too. Returns their ids.
    pub fn pointer_moved(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<Vec<String>, format::InvalidFlatbuffer> {
        self.drive_pointer_inputs(x, y)?;
        self.drive_target_extent_bindings(x, y)?;
        self.aim_following_targets(x, y)?;
        let subjects = self.subjects_at(x, y)?;
        self.move_hover(subjects)
    }

    /// A point on the drawable, in document space.
    ///
    /// The host hit tests in the document's own coordinates, and the renderer
    /// now fits the document into the drawable and draws it through a camera.
    /// Undoing that on the host's side is how the two drift apart, so the
    /// conversion lives here, beside the transform it inverts.
    pub fn document_point(
        &self,
        surface_width: f64,
        surface_height: f64,
        x: f64,
        y: f64,
    ) -> Result<(f64, f64), format::InvalidFlatbuffer> {
        let document = self.document()?;
        let frame = self.evaluate_frame()?;
        let canvas = (
            document.canvas_width() as f64,
            document.canvas_height() as f64,
        );
        Ok(crate::render::document_point(
            canvas,
            crate::render::camera_affine(&document, &frame, canvas),
            (surface_width, surface_height),
            x,
            y,
        ))
    }

    /// The artboard background the surface clears to, as straight RGBA.
    /// `[0, 0, 0, 0]` is transparent — no background, or a
    /// fully clear one — so a host reads one shape either way.
    pub fn background_color(&self) -> Result<[u8; 4], format::InvalidFlatbuffer> {
        let document = self.document()?;
        Ok(crate::render::vello_scene::background_of(&document).unwrap_or([0; 4]))
    }

    /// Points every pointer-following target at the finger.
    ///
    /// The third interaction mode, "exposes": the target's position *becomes*
    /// the pointer's, so a constraint reading it aims whatever it drives — an
    /// iris, a head — at the touch. None of it travelled at first, so
    /// a document configured this way did nothing at all at runtime while the
    /// editor's preview followed along.
    ///
    /// Mirrors `_updateFollowTargets` (`preview_pointer_drive.dart:188-201`):
    /// scope `Anywhere` always qualifies, `WithinExtent` only while the finger
    /// is inside the target's own box — and a target with no extent has no box
    /// to be inside, so it never qualifies.
    fn aim_following_targets(&mut self, x: f64, y: f64) -> Result<(), format::InvalidFlatbuffer> {
        if !on_canvas(x, y) {
            return Ok(());
        }
        let document = self.document()?;
        let mut aimed: Vec<String> = Vec::new();
        for target in document.ik_targets().unwrap_or_default().iter() {
            if !target.follows_pointer() {
                continue;
            }
            if target.follow_scope() == format::generated::kineto::TargetFollowScope::WithinExtent {
                let (half_w, half_h) = (
                    target.extent_w() as f64 / 2.0,
                    target.extent_h() as f64 / 2.0,
                );
                if half_w <= 0.0 || half_h <= 0.0 {
                    continue;
                }
                let (cx, cy) = (target.position_x() as f64, target.position_y() as f64);
                if (x - cx).abs() > half_w || (y - cy).abs() > half_h {
                    continue;
                }
            }
            aimed.push(target.id().to_owned());
        }
        for id in aimed {
            self.follow_desired.insert(id, (x, y));
        }
        Ok(())
    }

    /// Moves each following target toward where the pointer last asked it to
    /// be, in the feel its author chose.
    ///
    /// The constants are the editor's (`preview_pointer_drive.dart:166-180`)
    /// rather than ones that merely look similar: a chase that settles at a
    /// different rate reads as a different animation.
    fn chase_following_targets(&mut self, dt: f64) {
        if self.follow_desired.is_empty() || dt <= 0.0 {
            return;
        }
        let feels: HashMap<String, (u8, (f64, f64))> = match self.document() {
            Ok(document) => document
                .ik_targets()
                .unwrap_or_default()
                .iter()
                .map(|target| {
                    (
                        target.id().to_owned(),
                        (
                            target.follow_feel().0,
                            (target.position_x() as f64, target.position_y() as f64),
                        ),
                    )
                })
                .collect(),
            Err(_) => return,
        };

        for (id, desired) in self.follow_desired.clone() {
            let Some((feel, authored)) = feels.get(&id).copied() else {
                continue;
            };
            let have = self.follow_position.get(&id).copied().unwrap_or(authored);
            let next = match feel {
                // Smooth: an exponential ease with the editor's rate.
                1 => {
                    let t = (dt * 10.0).clamp(0.0, 1.0);
                    (
                        have.0 + (desired.0 - have.0) * t,
                        have.1 + (desired.1 - have.1) * t,
                    )
                }
                // Spring: overshoots, then settles.
                2 => {
                    // A spring stepped by more than this gains speed instead
                    // of settling. Hosts cap a frame at the same length.
                    let dt = dt.min(0.05);
                    const STIFFNESS: f64 = 220.0;
                    const DAMPING: f64 = 18.0;
                    let velocity = self.follow_velocity.get(&id).copied().unwrap_or((0.0, 0.0));
                    let accel = (
                        (desired.0 - have.0) * STIFFNESS - velocity.0 * DAMPING,
                        (desired.1 - have.1) * STIFFNESS - velocity.1 * DAMPING,
                    );
                    let next_velocity = (velocity.0 + accel.0 * dt, velocity.1 + accel.1 * dt);
                    self.follow_velocity.insert(id.clone(), next_velocity);
                    (
                        have.0 + next_velocity.0 * dt,
                        have.1 + next_velocity.1 * dt,
                    )
                }
                // Snap, and any feel a newer file carries that this build does
                // not know: land on the pointer.
                _ => desired,
            };
            self.follow_position.insert(id, next);
        }
    }

    /// Writes the pointer's position within an interactive target's extent to
    /// the inputs bound to that target's axes.
    ///
    /// This is the other half of a machinery that was only ever half built.
    /// `apply_bindings` already maps a 0..1 input across a target's extent, so
    /// the *reading* side worked — but nothing wrote the number, so a target
    /// the author made interactive did nothing at runtime while the editor's
    /// preview moved it. `hit_test_targets` existed and was used only to pick
    /// a subject for listeners, which is why a tap logged "0 listeners" on a
    /// document whose targets were never driven by listeners in the first
    /// place.
    ///
    /// Mirrors `_driveWithinExtent` (`preview_pointer_drive.dart:419-452`),
    /// including its deliberate indifference to the input's `source`: an input
    /// dragged this way is doing what a pointer input would, and the source
    /// only says who writes it once the document ships.
    fn drive_target_extent_bindings(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<(), format::InvalidFlatbuffer> {
        let document = self.document()?;
        let bindings = document.input_bindings().unwrap_or_default();
        if bindings.is_empty() || !on_canvas(x, y) {
            return Ok(());
        }

        // The *authored* targets, deliberately, not the evaluated ones.
        //
        // `apply_bindings` anchors a binding's travel to the position stored
        // in the document (`bindings.rs:68-77`), so the box a drag maps into
        // has to be the same one. Reading the evaluated position instead makes
        // the box chase the thing being dragged: with the input at its default
        // the target already sits at the extent's lower edge, the box recentres
        // there, and a tap at the other end lands outside it and does nothing.
        let mut writes: Vec<(String, f64)> = Vec::new();
        for target in document.ik_targets().unwrap_or_default().iter() {
            if !target.interactive() {
                continue;
            }
            let (half_w, half_h) = (
                target.extent_w() as f64 / 2.0,
                target.extent_h() as f64 / 2.0,
            );
            if half_w <= 0.0 || half_h <= 0.0 {
                continue;
            }
            let (cx, cy) = (target.position_x() as f64, target.position_y() as f64);
            // Only a pointer inside the travel box drives it.
            if (x - cx).abs() > half_w || (y - cy).abs() > half_h {
                continue;
            }

            for binding in bindings.iter() {
                if binding.subject_id() != target.id() {
                    continue;
                }
                let (value, min, max) = match binding.property() {
                    format::AnimatedPropertyKind::IkTargetPositionX => {
                        (x, cx - half_w, cx + half_w)
                    }
                    format::AnimatedPropertyKind::IkTargetPositionY => {
                        (y, cy - half_h, cy + half_h)
                    }
                    // A binding on this target that drives something else is
                    // not a spatial drag.
                    _ => continue,
                };
                if max == min {
                    continue;
                }
                let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
                let written = if binding.invert() { 1.0 - t } else { t };
                writes.push((binding.input_id().to_owned(), written));
            }
        }

        self.write_number_inputs(writes);
        Ok(())
    }

    /// Writes raw values to number inputs by id, finding the machine each
    /// belongs to.
    fn write_number_inputs(&mut self, writes: Vec<(String, f64)>) {
        if writes.is_empty() {
            return;
        }
        let owners: Vec<(String, String)> = match self.document() {
            Ok(document) => document
                .state_machines()
                .unwrap_or_default()
                .iter()
                .flat_map(|machine| {
                    let machine_id = machine.id().to_owned();
                    machine
                        .inputs()
                        .unwrap_or_default()
                        .iter()
                        .map(|input| (input.id().to_owned(), machine_id.clone()))
                        .collect::<Vec<_>>()
                })
                .collect(),
            Err(_) => return,
        };

        for (input_id, value) in writes {
            let Some((_, machine_id)) = owners.iter().find(|(id, _)| *id == input_id) else {
                continue;
            };
            if let Some(runtime) = self.machines.get_mut(machine_id) {
                runtime
                    .input_values
                    .number_values
                    .insert(input_id, crate::state_machine::OrderedF64(value));
            }
        }
    }

    /// Feeds the pointer's normalised position to every input that asks for it.
    ///
    /// Normalised against the document's canvas and clamped, so a drag past
    /// the edge holds at 0 or 1 rather than running away — the same box the
    /// editor measures against.
    fn drive_pointer_inputs(&mut self, x: f64, y: f64) -> Result<(), format::InvalidFlatbuffer> {
        let document = self.document()?;
        let width = document.canvas_width() as f64;
        let height = document.canvas_height() as f64;
        if width <= 0.0 || height <= 0.0 || !on_canvas(x, y) {
            return Ok(());
        }
        let nx = (x / width).clamp(0.0, 1.0);
        let ny = (y / height).clamp(0.0, 1.0);

        let mut writes: Vec<(String, String, f64)> = Vec::new();
        for machine in document.state_machines().unwrap_or_default() {
            for input in machine.inputs().unwrap_or_default() {
                if input.kind() != format::InputKind::Number {
                    continue;
                }
                let value = match input.source() {
                    format::generated::kineto::InputSource::PointerX => nx,
                    format::generated::kineto::InputSource::PointerY => ny,
                    // Manual, and any source a newer file carries that this
                    // build does not know: left alone rather than guessed at.
                    _ => continue,
                };
                writes.push((machine.id().to_owned(), input.id().to_owned(), value));
            }
        }

        for (machine_id, input_id, value) in writes {
            if let Some(runtime) = self.machines.get_mut(&machine_id) {
                runtime
                    .input_values
                    .number_values
                    .insert(input_id, crate::state_machine::OrderedF64(value));
            }
        }
        Ok(())
    }

    /// The pose of an active blend state, or `None` when the active state is a
    /// plain animation.
    ///
    /// A blend state used to export as an animation state with an empty clip
    /// id, so it posed nothing at all on device while the editor blended.
    fn blend_pose(
        &self,
        document: &format::Document<'_>,
    ) -> Option<HashMap<String, NodeOverrides>> {
        let numbers = self.number_values();
        for machine in document.state_machines().unwrap_or_default() {
            let Some(runtime) = self.machines.get(machine.id()) else {
                continue;
            };
            let Some(state) = runtime
                .eval_state
                .active_state_id
                .as_deref()
                .and_then(|active| LayerGraph::base(machine).find_state(active))
            else {
                continue;
            };
            if state.kind() == format::generated::kineto::SMStateKind::Animation {
                continue;
            }
            let elapsed = runtime.eval_state.source_state_elapsed_seconds;
            if let Some(pose) = state_pose(document, state, elapsed, &numbers) {
                return Some(from_value_maps(pose));
            }
        }
        None
    }

    /// The blended pose while a base-layer transition is running, or `None`
    /// when none is. See [`graph_samples`] for how the two sides combine.
    fn transition_pose(
        &self,
        document: &format::Document<'_>,
    ) -> Option<HashMap<String, NodeOverrides>> {
        let numbers = self.number_values();
        for machine in document.state_machines().unwrap_or_default() {
            let Some(runtime) = self.machines.get(machine.id()) else {
                continue;
            };
            if runtime.eval_state.active_transition_id.is_none() {
                continue;
            }
            let graph = LayerGraph::base(machine);
            let samples = graph_samples(document, graph, &runtime.eval_state, &numbers);
            if samples.is_empty() {
                continue;
            }
            let rest = rest_values_for(document, &samples);
            return Some(from_value_maps(blend_ordered(&samples, Some(&rest))));
        }
        None
    }

    fn active_clip_id_from_state_machine(&self, document: format::Document<'_>) -> Option<String> {
        self.active_clip_from_state_machine(document)
            .map(|(clip_id, _)| clip_id)
    }

    /// The clip a machine is holding, and *how long it has been holding it*.
    ///
    /// The elapsed time is the point. A machine's clip runs on that state's own
    /// clock, which restarts when the state is entered — that is what the
    /// editor samples (`logic_preview_panel.dart:1266`). The runtime sampled
    /// the player's single global playhead instead, and the two diverge the
    /// moment a machine changes state: a one-shot clip finishing sets that
    /// playhead to its duration and stops the player, so coming back to a
    /// looping clip rendered its last frame forever.
    fn active_clip_from_state_machine(
        &self,
        document: format::Document<'_>,
    ) -> Option<(String, f64)> {
        for machine in document.state_machines().unwrap_or_default() {
            let Some(runtime) = self.machines.get(machine.id()) else {
                continue;
            };
            let active_state = runtime.eval_state.active_state_id.as_deref()?;
            if let Some(state) = machine
                .states()
                .unwrap_or_default()
                .iter()
                .find(|state| state.id() == active_state)
            {
                return Some((
                    state.clip_id().to_owned(),
                    runtime.eval_state.source_state_elapsed_seconds,
                ));
            }
        }
        None
    }

    /// Advances `current_time` for `PingPong` loop mode using explicit
    /// direction state (see the `direction` field doc comment). A single
    /// oversized `delta` that spans more than one reflection lands on the
    /// correct phase instead of overshooting.
    fn advance_ping_pong(&mut self, delta: f64, duration: f64) {
        if duration <= 0.0 {
            self.current_time = 0.0;
            return;
        }
        let period = 2.0 * duration;
        // The place in one there-and-back cycle: the way back is its second
        // half. In one step however many reflections `delta` spans, because a
        // tiny duration fits billions of them in a frame.
        let phase = if self.direction < 0 {
            period - self.current_time
        } else {
            self.current_time
        };
        let next = phase + delta;
        let next = if next > period { next % period } else { next };
        if next > duration {
            self.current_time = period - next;
            self.direction = -1;
        } else {
            self.current_time = next;
            self.direction = 1;
        }
    }

    /// Handles `Loop` and `OneShot` wrapping. `PingPong` is advanced via
    /// [`Self::advance_ping_pong`] instead — the bounced-time-only approach
    /// this used to also handle for `PingPong` lost cycle parity and froze
    /// playback at the clip end.
    fn clamp_or_loop(&mut self, duration: f64, loop_mode: format::LoopMode) {
        if duration <= 0.0 || self.current_time < duration {
            return;
        }

        match loop_mode {
            format::LoopMode::Loop => self.current_time %= duration,
            format::LoopMode::PingPong => unreachable!("PingPong uses advance_ping_pong"),
            _ => {
                self.current_time = duration;
                self.play_state = PlayState::Stopped;
            }
        }
    }

    fn find_input_id(
        &self,
        state_machine_id: &str,
        input_name: &str,
        kind: format::InputKind,
    ) -> Result<String, String> {
        let document = self.document().map_err(|error| error.to_string())?;
        let Some(machine) = document
            .state_machines()
            .unwrap_or_default()
            .iter()
            .find(|machine| machine.id() == state_machine_id)
        else {
            return Err(format!("Unknown state machine id \"{state_machine_id}\""));
        };
        let mut other_kind = None;
        for input in machine.inputs().unwrap_or_default().iter() {
            if input.name() != input_name {
                continue;
            }
            if input.kind() == kind {
                return Ok(input.id().to_owned());
            }
            other_kind = Some(input.kind());
        }
        Err(match other_kind {
            Some(other) => format!(
                "Input \"{input_name}\" is a {}, not a {}",
                input_kind_name(other),
                input_kind_name(kind)
            ),
            None => format!("Unknown input name \"{input_name}\""),
        })
    }
}

/// Far more than one frame fires. A host that takes them every frame loses none.
const MAX_QUEUED_SOUNDS: usize = 256;

fn input_kind_name(kind: format::InputKind) -> &'static str {
    match kind {
        format::InputKind::Bool => "bool",
        format::InputKind::Trigger => "trigger",
        format::InputKind::Number => "number",
        _ => "kind this version does not know",
    }
}

/// Whether a pointer is somewhere a document can be: a host that maps a touch
/// through a view without a size hands over infinity or not-a-number.
fn on_canvas(x: f64, y: f64) -> bool {
    x.abs() <= 1e9 && y.abs() <= 1e9
}

/// A host's time value as something the evaluator can step by: not negative,
/// and finite. A host that divides by a zero frame rate hands over infinity.
fn seconds(value: f64) -> f64 {
    if value.is_nan() {
        return 0.0;
    }
    value.clamp(0.0, 1e9)
}

/// Use the parent's axes at the chain root's base. The root translation
/// includes keyed placement, but its own rotation must never steer its goal.
fn carrier_frame(fk: &HashMap<String, Matrix4>, root: &RuntimeBone) -> Option<Affine> {
    let parent = fk.get(root.parent_id.as_deref()?)?;
    let base = fk.get(&root.id)?;
    Some([
        parent[0], parent[1], parent[4], parent[5], base[12], base[13],
    ])
}

fn carry_targets(
    document: &format::Document<'_>,
    bones: &[RuntimeBone],
    posed_fk: &HashMap<String, Matrix4>,
    groups: &HashMap<String, Affine>,
    roots_before_groups: &HashMap<String, (Point2, f64)>,
    targets: &mut [RuntimeIkTarget],
) {
    if targets.is_empty() {
        return;
    }
    let by_id: HashMap<_, _> = bones.iter().map(|b| (b.id.as_str(), b)).collect();
    let mut setup_fk = None;
    let mut group_parents = None;
    // The decoder keeps wire order. Borrow carrier metadata directly so
    // callers constructing RuntimeIkTarget literals need no extra fields.
    for (target, spec) in targets
        .iter_mut()
        .zip(document.ik_targets().unwrap_or_default())
    {
        if spec.world_space() {
            continue;
        }
        let carrier = by_id.get(spec.chain_root_id()).and_then(|&root| {
            let posed = carrier_frame(posed_fk, root)?;
            let setup = setup_fk.get_or_insert_with(|| solve_fk(&bones_from_document(document)));
            let rest = carrier_frame(setup, root)?;
            Some((root, multiply(posed, invert(rest)?)))
        });
        if let Some((_, delta)) = carrier {
            (target.position.x, target.position.y) =
                apply_point(delta, target.position.x, target.position.y);
        }
        let Some(group) = spec.parent_id() else {
            continue;
        };
        if groups.is_empty() {
            continue;
        }
        // A child can cancel its parent's motion, giving it an identity
        // world delta even though its own movement still matters.
        let delta = groups.get(group).copied().unwrap_or(IDENTITY);
        // Extents belong to the target group, independent of the joint pose.
        target.extent.0 *= delta[0].hypot(delta[1]);
        target.extent.1 *= delta[2].hypot(delta[3]);
        let rig_root = carrier.and_then(|(root, _)| {
            std::iter::successors(Some(root), |bone| {
                by_id.get(bone.parent_id.as_deref()?).copied()
            })
            .take(bones.len())
            .last()
        });
        let motion = rig_root
            .and_then(|root| {
                let rig = root.group_id.as_deref()?;
                let rig_only = if rig == group {
                    IDENTITY
                } else {
                    let parents = group_parents.get_or_insert_with(|| parent_map(document));
                    unshared_rig_motion(rig, group, parents, groups)?
                };
                let before = roots_before_groups
                    .get(&root.id)
                    .copied()
                    .unwrap_or((root.local_position, root.local_rotation));
                Some(multiply(delta, undo_shared_fk(root, before, rig_only)))
            })
            .unwrap_or(delta);
        (target.position.x, target.position.y) =
            apply_point(motion, target.position.x, target.position.y);
    }
}

/// Keep any motion below the shared ancestor on the rig's own branch.
fn unshared_rig_motion(
    rig: &str,
    group: &str,
    parents: &HashMap<String, String>,
    groups: &HashMap<String, Affine>,
) -> Option<Affine> {
    let ancestors = |id| {
        std::iter::successors(Some(id), |id| parents.get(*id).map(String::as_str))
            .take(parents.len() + 1)
    };
    let rig_path: HashSet<_> = ancestors(rig).collect();
    let shared = ancestors(group).find(|id| rig_path.contains(id))?;
    if shared == rig {
        return Some(IDENTITY);
    }
    let common = *groups.get(shared)?;
    let full = groups.get(rig).copied().unwrap_or(IDENTITY);
    // A collapsed ancestor cannot be inverted to isolate the rig branch.
    // Still apply the target's full group delta once.
    Some(invert(common).map_or(IDENTITY, |inverse| multiply(inverse, full)))
}

/// FK moves the rig origin and rotates unit axes. Map that rigid frame
/// back to the one without the shared group, so the target can receive
/// its full affine (including scale) exactly once.
fn undo_shared_fk(
    root: &RuntimeBone,
    (origin, rotation): (Point2, f64),
    rig_only: Affine,
) -> Affine {
    let (x, y) = apply_point(rig_only, origin.x, origin.y);
    let clamp = |angle: f64| hold(angle, root.min_rotation, root.max_rotation);
    let turn = clamp(rotation + rig_only[1].atan2(rig_only[0])) - clamp(root.local_rotation);
    let (sin, cos) = turn.sin_cos();
    let posed = root.local_position;
    [
        cos,
        sin,
        -sin,
        cos,
        x - cos * posed.x + sin * posed.y,
        y - sin * posed.x - cos * posed.y,
    ]
}

/// Whether the shape covers a point **in its own local space** — the caller
/// brings the point there through the node's composed world transform, so
/// rotation, anchors and every group above it are already accounted for.
/// The input a listener writes to, looked up on its own machine.
///
/// Only Toggle needs this: Set carries its value in the listener, but a flip
/// has to start from somewhere, and an input that has never been written
/// starts at the value the document authored.
fn find_machine_input<'a>(
    machine: format::StateMachine<'a>,
    id: &str,
) -> Option<format::StateMachineInput<'a>> {
    machine
        .inputs()
        .unwrap_or_default()
        .iter()
        .find(|input| input.id() == id)
}

/// A clip's duration as the author wrote it, to the microsecond.
///
/// The file stores it as f32, so 0.4 s reads back as 0.4000000059. Wrapping by
/// that held a looping clip on its last frame for one frame too long whenever
/// a loop ended exactly on a frame, where the editor had already restarted it.
fn authored_duration(animation: &format::Animation<'_>) -> f64 {
    (f64::from(animation.duration()) * 1e6).round() / 1e6
}

/// Wraps `elapsed` into `animation`'s own duration, honouring its loop mode,
/// so blended layers of different lengths each stay in phase with their own
/// loop rather than freezing at the end of the shortest one.
fn looped_time(animation: &format::Animation<'_>, elapsed: f64) -> f64 {
    let duration = authored_duration(animation);
    if duration <= 0.0 {
        return 0.0;
    }
    match animation.loop_mode() {
        format::LoopMode::PingPong => {
            let period = duration * 2.0;
            let t = elapsed % period;
            if t <= duration {
                t
            } else {
                period - t
            }
        }
        format::LoopMode::OneShot if !animation.loop_() => hold(elapsed, 0.0, duration),
        _ => elapsed % duration,
    }
}

/// Where in `animation` a state's clock puts the soundtrack, or `None` while
/// it should be silent: a ping-pong clip's way back has no honest audio.
fn audible_clip_time(animation: &format::Animation<'_>, elapsed: f64) -> Option<f64> {
    let duration = authored_duration(animation);
    if animation.loop_mode() == format::LoopMode::PingPong && duration > 0.0 {
        let t = elapsed.max(0.0) % (duration * 2.0);
        return (t <= duration).then_some(t);
    }
    Some(looped_time(animation, elapsed))
}

/// The point inside the asset that `track` should be sounding at `time` on
/// its clip's timeline, or `None` when the track is silent there. The
/// editor's timing rule — see [`KinetoPlayer::active_audio_clips`].
fn track_source_position(
    track: &format::generated::kineto::AudioTrack<'_>,
    asset_duration: f64,
    time: f64,
) -> Option<f64> {
    let start = track.start_time() as f64;
    let offset = hold(track.offset() as f64, 0.0, asset_duration.max(0.0));
    // A non-positive duration means "to the end of the asset", the same thing
    // the editor stores as null.
    let stored = track.duration() as f64;
    let length = if stored > 0.0 {
        stored
    } else {
        (asset_duration - offset).max(0.0)
    };
    if length <= 0.0 || time < start || time >= start + length {
        return None;
    }

    let into_clip = time - start;
    if track.loop_() {
        let window = (asset_duration - offset).max(0.0);
        if window <= 0.0 {
            return None;
        }
        return Some(offset + into_clip % window);
    }
    let position = offset + into_clip;
    // Past the end of the file is silence, never a wrapped tail.
    (position < asset_duration).then_some(position)
}

/// `NodeOverrides` → the owned-key shape the blend seam works on.
fn into_value_maps(
    overrides: HashMap<String, NodeOverrides>,
) -> HashMap<String, HashMap<String, PropertyValue>> {
    overrides
        .into_iter()
        .map(|(node_id, values)| {
            (
                node_id,
                values
                    .values
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        })
        .collect()
}

/// The inverse. Keys the runtime does not know are dropped rather than
/// guessed at — `NodeOverrides` stores `&'static str`, and every key in play
/// came from `property_key` in the first place.
fn from_value_maps(
    maps: HashMap<String, HashMap<String, PropertyValue>>,
) -> HashMap<String, NodeOverrides> {
    maps.into_iter()
        .map(|(node_id, values)| {
            let mut overrides = NodeOverrides::default();
            for (key, value) in values {
                if let Some(key) = static_property_key(&key) {
                    overrides.values.insert(key, value);
                }
            }
            (node_id, overrides)
        })
        .collect()
}

type ValueMaps = HashMap<String, HashMap<String, PropertyValue>>;

/// The pose one state holds `elapsed` seconds in, or `None` when it names no
/// clip the document still has.
///
/// A blend state resolves its clip mix here, before any crossfade or layer
/// sees it, the way the editor's preview does: 1D is an ordered chain, the
/// second clip fading in over the first; 2D is a weighted mean of up to three.
fn state_pose(
    document: &format::Document<'_>,
    state: format::SMState<'_>,
    elapsed: f64,
    numbers: &HashMap<String, f64>,
) -> Option<ValueMaps> {
    use format::generated::kineto::SMStateKind;

    let animations = document.animations().unwrap_or_default();
    let mut weights = weights_for_state(state, &|id| numbers.get(id).copied());
    if state.kind() == SMStateKind::Blend2D {
        weights.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    }
    let mut samples = Vec::new();
    for entry in weights {
        if entry.weight <= 0.0 {
            continue;
        }
        // A dangling clip id contributes nothing rather than collapsing the
        // whole blend.
        let Some(animation) = animations.iter().find(|a| a.id() == entry.clip_id) else {
            continue;
        };
        let pose = evaluate_animation(&animation, looped_time(&animation, elapsed));
        samples.push(LayerSample::new(into_value_maps(pose)).with_weight(entry.weight));
    }
    if state.kind() == SMStateKind::Blend2D {
        return (!samples.is_empty()).then(|| mix_samples(&samples));
    }
    samples.first_mut()?.weight = 1.0;
    let rest = rest_values_for(document, &samples);
    Some(blend_ordered(&samples, Some(&rest)))
}

/// What one layer's graph contributes this frame: its active state's pose, or
/// both sides of a running transition.
///
/// A transition is ordered as the editor's preview builds it: the source pose
/// is the floor at full weight and the destination fades in over it, so the
/// pair resolves to `lerp(from, to, progress)`. Each side runs on its own
/// clock, and the layer's own progress, never the base layer's.
fn graph_samples(
    document: &format::Document<'_>,
    graph: LayerGraph<'_>,
    state: &SmEvalState,
    numbers: &HashMap<String, f64>,
) -> Vec<LayerSample> {
    let pose_of = |id: &str, elapsed: f64| {
        state_pose(document, graph.find_state(id)?, elapsed, numbers).map(LayerSample::new)
    };

    let transition = state
        .active_transition_id
        .as_deref()
        .and_then(|id| graph.find_transition(id));
    if let Some(transition) = transition {
        let from = pose_of(
            transition.from_state_id(),
            state.source_state_elapsed_seconds,
        );
        // Full weight when there is no source underneath: fading in from
        // nothing would leave the first frames posed by the rest pose.
        let weight = match from {
            Some(_) => TransitionManager::eased_progress(state, transition),
            None => 1.0,
        };
        let to = pose_of(
            transition.to_state_id(),
            state.destination_state_elapsed_seconds,
        )
        .map(|sample| sample.with_weight(weight));
        return from.into_iter().chain(to).collect();
    }

    state
        .active_state_id
        .as_deref()
        .and_then(|id| pose_of(id, state.source_state_elapsed_seconds))
        .into_iter()
        .collect()
}

/// The samples the non-base layers of `machine` contribute, in stack order.
///
/// The shared half of the runtime parity contract: Dart's
/// `evaluateLayeredPose` follows the same rules, and both are checked against
/// `test/fixtures/layers/body_face_mouth_poses.txt`. Transitions are checked
/// against the editor's preview by `transition_parity.kvk`.
///
///  * a layer that is disabled — by its own flag or by `disabled` — is skipped
///    entirely and contributes nothing;
///  * a layer with no clock sits in its own initial state at time zero, the
///    pose before anything has advanced;
///  * each layer samples its clips at its *own* elapsed seconds, wrapped into
///    each clip's duration and loop mode;
///  * a layer mid-transition contributes two samples (see [`graph_samples`]).
pub fn layer_samples(
    document: &format::Document<'_>,
    machine: format::StateMachine<'_>,
    clocks: &HashMap<String, SmEvalState>,
    disabled: &HashSet<String>,
    numbers: &HashMap<String, f64>,
) -> Vec<LayerSample> {
    let mut samples = Vec::new();
    for graph in layers_of(machine) {
        let id = graph.id();
        if graph.is_base() || !graph.enabled() || disabled.contains(&id) {
            continue;
        }
        let initial;
        let state = match clocks.get(&id) {
            Some(clock) => clock,
            None => {
                initial = SmEvalState {
                    active_state_id: graph.initial_state_id_resolved(),
                    ..Default::default()
                };
                &initial
            }
        };
        samples.extend(graph_samples(document, graph, state, numbers));
    }
    samples
}

/// Folds `samples` over `base` through the shared value-level seam.
///
/// With nothing stacked on it the base pose is returned untouched, so a
/// document with no extra layers never reaches the fold at all.
pub fn fold_layer_samples(
    document: &format::Document<'_>,
    base: HashMap<String, NodeOverrides>,
    samples: Vec<LayerSample>,
) -> HashMap<String, NodeOverrides> {
    if samples.is_empty() {
        return base;
    }
    let mut ordered = Vec::with_capacity(samples.len() + 1);
    ordered.push(LayerSample::new(into_value_maps(base)));
    ordered.extend(samples);
    let rest = rest_values_for(document, &ordered);
    from_value_maps(blend_ordered(&ordered, Some(&rest)))
}
