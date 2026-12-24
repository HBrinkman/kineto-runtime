use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::hierarchy::{multiply, Affine};
use crate::player::KinetoPlayer;
use crate::render::{build_render_scene, fit_transform, RenderCommand, RenderScene, RenderShape};

mod canvas;

#[wasm_bindgen]
pub struct KinetoWasmPlayer {
    player: KinetoPlayer,
    last_error: String,
    canvas_cache: canvas::CanvasCache,
}

#[wasm_bindgen]
impl KinetoWasmPlayer {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<KinetoWasmPlayer, JsValue> {
        match KinetoPlayer::load(bytes.to_vec()) {
            Ok(mut player) => {
                player.play().map_err(js_error)?;
                Ok(KinetoWasmPlayer {
                    player,
                    last_error: String::new(),
                    canvas_cache: canvas::CanvasCache::default(),
                })
            }
            Err(error) => Err(js_error(error)),
        }
    }

    pub fn advance(&mut self, delta_seconds: f64) -> Result<(), JsValue> {
        match self.player.advance(delta_seconds) {
            Ok(_) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.to_string();
                Err(js_error(error))
            }
        }
    }

    #[wasm_bindgen(js_name = setBool)]
    pub fn set_bool(
        &mut self,
        state_machine_id: &str,
        input_name: &str,
        value: bool,
    ) -> Result<(), JsValue> {
        match self.player.set_bool(state_machine_id, input_name, value) {
            Ok(()) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.clone();
                Err(JsValue::from_str(&error))
            }
        }
    }

    /// Deliver a pointer event at a document point; returns how many
    /// listeners fired (issue #74).
    #[wasm_bindgen(js_name = pointerEvent)]
    pub fn pointer_event(&mut self, event: &str, x: f64, y: f64) -> Result<usize, JsValue> {
        let kind = match event {
            "down" => crate::format::ListenerEventKind::PointerDown,
            "up" => crate::format::ListenerEventKind::PointerUp,
            "enter" => crate::format::ListenerEventKind::PointerEnter,
            "exit" => crate::format::ListenerEventKind::PointerExit,
            other => {
                let message = format!("Unknown pointer event \"{other}\"");
                self.last_error = message.clone();
                return Err(JsValue::from_str(&message));
            }
        };

        match self.player.pointer_event(kind, x, y) {
            Ok(fired) => {
                self.last_error.clear();
                Ok(fired.len())
            }
            Err(error) => {
                self.last_error = error.to_string();
                Err(JsValue::from_str(&self.last_error))
            }
        }
    }

    /// Deliver a pointer move (a drag, or a mouse hovering with no button
    /// down) at a document point; returns how many Pointer Enter/Exit
    /// listeners fired as the pointer crossed a subject's edge. Send
    /// `pointerEvent("exit", …)` when the pointer leaves the canvas or a
    /// touch lifts, so whatever was hovered fires Exit.
    #[wasm_bindgen(js_name = pointerMoved)]
    pub fn pointer_moved(&mut self, x: f64, y: f64) -> Result<usize, JsValue> {
        match self.player.pointer_moved(x, y) {
            Ok(fired) => {
                self.last_error.clear();
                Ok(fired.len())
            }
            Err(error) => {
                self.last_error = error.to_string();
                Err(JsValue::from_str(&self.last_error))
            }
        }
    }

    /// Take the sounds fired since the last call, as an array of event ids
    /// (issue #111).
    ///
    /// A `.kvk` carries no audio bytes: the runtime says *which* sound fired
    /// and the page plays whatever it ships for that event. Draining, so a
    /// requestAnimationFrame loop never replays the same firing, and never
    /// de-duplicated — the same sound twice is two firings.
    #[wasm_bindgen(js_name = takeFiredAudioEvents)]
    pub fn take_fired_audio_events(&mut self) -> js_sys::Array {
        let array = js_sys::Array::new();
        for id in self.player.take_fired_audio_events() {
            array.push(&JsValue::from_str(&id));
        }
        array
    }

    /// The timeline audio that should be sounding now, as
    /// `{ trackId, assetId, fileName, sourcePosition, volume }` objects —
    /// the selected clip's and every clip an active state plays. Poll it
    /// after each `advance` and converge the page's players onto it.
    #[wasm_bindgen(js_name = activeAudioClips)]
    pub fn active_audio_clips(&self) -> Result<js_sys::Array, JsValue> {
        let clips = self
            .player
            .active_audio_clips()
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let array = js_sys::Array::new();
        for (track_id, asset_id, file_name, position, volume) in clips {
            let entry = js_sys::Object::new();
            for (key, value) in [
                ("trackId", JsValue::from_str(&track_id)),
                ("assetId", JsValue::from_str(&asset_id)),
                ("fileName", JsValue::from_str(&file_name)),
                ("sourcePosition", JsValue::from_f64(position)),
                ("volume", JsValue::from_f64(volume)),
            ] {
                let _ = js_sys::Reflect::set(&entry, &JsValue::from_str(key), &value);
            }
            array.push(&entry);
        }
        Ok(array)
    }

    /// The document's sounds, as `{ id, name, sourceName }` objects — how a
    /// page maps a reported firing onto its own audio.
    #[wasm_bindgen(js_name = audioEvents)]
    pub fn audio_events(&self) -> Result<js_sys::Array, JsValue> {
        let events = self
            .player
            .audio_events()
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let array = js_sys::Array::new();
        for (id, name, source) in events {
            let entry = js_sys::Object::new();
            let _ = js_sys::Reflect::set(
                &entry,
                &JsValue::from_str("id"),
                &JsValue::from_str(&id),
            );
            let _ = js_sys::Reflect::set(
                &entry,
                &JsValue::from_str("name"),
                &JsValue::from_str(&name),
            );
            let _ = js_sys::Reflect::set(
                &entry,
                &JsValue::from_str("sourceName"),
                &match source {
                    Some(value) => JsValue::from_str(&value),
                    None => JsValue::NULL,
                },
            );
            array.push(&entry);
        }
        Ok(array)
    }

    #[wasm_bindgen(js_name = setNumber)]
    pub fn set_number(
        &mut self,
        state_machine_id: &str,
        input_name: &str,
        value: f64,
    ) -> Result<(), JsValue> {
        match self.player.set_number(state_machine_id, input_name, value) {
            Ok(()) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.clone();
                Err(JsValue::from_str(&error))
            }
        }
    }

    #[wasm_bindgen(js_name = setTrigger)]
    pub fn set_trigger(&mut self, state_machine_id: &str, input_name: &str) -> Result<(), JsValue> {
        match self.player.set_trigger(state_machine_id, input_name) {
            Ok(()) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.clone();
                Err(JsValue::from_str(&error))
            }
        }
    }

    #[wasm_bindgen(js_name = activeState)]
    pub fn active_state(&self, state_machine_id: &str) -> Option<String> {
        self.player
            .active_state(state_machine_id)
            .map(str::to_owned)
    }

    #[wasm_bindgen(js_name = activeTransition)]
    pub fn active_transition(&self, state_machine_id: &str) -> Option<String> {
        self.player
            .active_transition(state_machine_id)
            .map(str::to_owned)
    }

    #[wasm_bindgen(js_name = transitionProgress)]
    pub fn transition_progress(&self, state_machine_id: &str) -> f64 {
        self.player
            .transition_progress(state_machine_id)
            .unwrap_or(0.0)
    }

    /// One evaluated scalar of the current frame, e.g.
    /// `overrideScalar("target-hand", "ikTargetPositionX")`.
    ///
    /// Exists for cross-runtime parity checks: hosts normally consume the
    /// frame by rendering it, but a fixture has to be able to state where the
    /// rig actually ended up.
    #[wasm_bindgen(js_name = overrideScalar)]
    pub fn override_scalar(&self, node_id: &str, key: &str) -> Option<f64> {
        self.player
            .current_frame()
            .ok()?
            .node_overrides
            .get(node_id)?
            .scalar(key)
    }

    /// The artboard background as straight RGBA bytes `[r, g, b, a]`
    /// (issue #233); `[0, 0, 0, 0]` is transparent.
    #[wasm_bindgen(js_name = backgroundColor)]
    pub fn background_color(&self) -> Result<Vec<u8>, JsValue> {
        self.player
            .background_color()
            .map(|rgba| rgba.to_vec())
            .map_err(js_error)
    }

    /// Maps a point on a canvas of `surface_width` × `surface_height` pixels
    /// (what `renderToCanvas` drew into) to document space, for
    /// `pointerEvent`. Returns `[x, y]`.
    #[wasm_bindgen(js_name = documentPoint)]
    pub fn document_point(
        &self,
        x: f64,
        y: f64,
        surface_width: f64,
        surface_height: f64,
    ) -> Result<Vec<f64>, JsValue> {
        let frame = self.player.current_frame().map_err(js_error)?;
        let document = self.player.document().map_err(js_error)?;
        let scene = build_render_scene(document, &frame);
        let base = surface_transform(&scene, surface_width, surface_height);
        let (dx, dy) = match crate::hierarchy::invert(base) {
            Some(inverse) => crate::hierarchy::apply_point(inverse, x, y),
            None => (x, y),
        };
        Ok(vec![dx, dy])
    }

    #[wasm_bindgen(js_name = hitTestDocumentPoint)]
    pub fn hit_test_document_point(&self, x: f64, y: f64) -> Option<String> {
        self.player
            .hit_test_document_point(x, y)
            .ok()
            .flatten()
            .map(|target| target.node_id)
    }

    /// Draws the current frame into the canvas with this element id, fitted
    /// like the device surfaces (see `documentPoint`).
    #[wasm_bindgen(js_name = renderToCanvas)]
    pub fn render_to_canvas(&mut self, canvas_id: &str) -> Result<(), JsValue> {
        let canvas = canvas_by_id(canvas_id).map_err(|error| {
            self.last_error = error;
            JsValue::from_str(&self.last_error)
        })?;
        self.render_to_canvas_element(&canvas)
    }

    /// Draws the current frame into `canvas`, for a host whose canvas is not
    /// in the document by id (a Flutter platform view, an offscreen canvas
    /// element).
    #[wasm_bindgen(js_name = renderToCanvasElement)]
    pub fn render_to_canvas_element(
        &mut self,
        canvas: &web_sys::HtmlCanvasElement,
    ) -> Result<(), JsValue> {
        let frame = self.player.current_frame().map_err(js_error)?;
        let document = self.player.document().map_err(js_error)?;
        let scene = build_render_scene(document, &frame);
        render_scene_to_canvas(canvas, &scene, &mut self.canvas_cache).map_err(|error| {
            self.last_error = error;
            JsValue::from_str(&self.last_error)
        })?;
        self.last_error.clear();
        Ok(())
    }

    /// Test hook: blur with the sampled gaussian (what a browser without
    /// `CanvasRenderingContext2D.filter` gets) even where `filter` exists.
    #[wasm_bindgen(js_name = setBlurFallback)]
    pub fn set_blur_fallback(&mut self, enabled: bool) {
        self.canvas_cache.force_blur_fallback = enabled;
    }

    /// Start (or resume) the active animation clip; `advance` only moves the
    /// timeline while playing. A new player is already playing. Mirrors
    /// `kineto_play`.
    pub fn play(&mut self) -> Result<(), JsValue> {
        match self.player.play() {
            Ok(_) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.to_string();
                Err(js_error(error))
            }
        }
    }

    /// Pause the timeline, leaving the playhead where it is. Mirrors
    /// `kineto_pause`.
    pub fn pause(&mut self) {
        self.player.pause();
        self.last_error.clear();
    }

    /// Whether the timeline is playing (not paused or stopped).
    #[wasm_bindgen(js_name = isPlaying)]
    pub fn is_playing(&self) -> bool {
        self.player.play_state() == crate::player::PlayState::Playing
    }

    /// Make `animationId` the active clip, rewinding to its start. An unknown
    /// id throws and leaves the current clip playing, as `kineto_select_animation`
    /// returns `InvalidArgument`.
    #[wasm_bindgen(js_name = selectAnimation)]
    pub fn select_animation(&mut self, animation_id: &str) -> Result<(), JsValue> {
        let known = self
            .player
            .animations()
            .map(|clips| clips.iter().any(|(id, _, _)| id == animation_id))
            .unwrap_or(false);
        if !known {
            self.last_error = format!("Unknown animation id \"{animation_id}\"");
            return Err(JsValue::from_str(&self.last_error));
        }
        match self.player.select_animation(animation_id) {
            Ok(()) => {
                self.last_error.clear();
                Ok(())
            }
            Err(error) => {
                self.last_error = error.to_string();
                Err(js_error(error))
            }
        }
    }

    /// The document's animation clips, as `{ id, name, duration }` objects
    /// (seconds). Mirrors `kineto_animations`.
    pub fn animations(&self) -> Result<js_sys::Array, JsValue> {
        let clips = self.player.animations().map_err(js_error)?;
        Ok(clips
            .into_iter()
            .map(|(id, name, duration)| {
                js_object(&[
                    ("id", JsValue::from_str(&id)),
                    ("name", JsValue::from_str(&name)),
                    ("duration", JsValue::from_f64(duration)),
                ])
            })
            .collect())
    }

    /// The document's state machines, as `{ id, name }` objects. Mirrors
    /// `kineto_state_machines`.
    #[wasm_bindgen(js_name = stateMachines)]
    pub fn state_machines(&self) -> Result<js_sys::Array, JsValue> {
        let machines = self.player.state_machines().map_err(js_error)?;
        Ok(machines
            .into_iter()
            .map(|(id, name)| {
                js_object(&[
                    ("id", JsValue::from_str(&id)),
                    ("name", JsValue::from_str(&name)),
                ])
            })
            .collect())
    }

    /// One machine's inputs, as `{ id, name, kind, defaultBool,
    /// defaultNumber }` objects; `kind` is `"bool"`, `"trigger"` or
    /// `"number"` (the C ABI's 0, 1, 2). Empty for an unknown machine.
    /// Mirrors `kineto_machine_inputs`.
    #[wasm_bindgen(js_name = machineInputs)]
    pub fn machine_inputs(&self, state_machine_id: &str) -> Result<js_sys::Array, JsValue> {
        let inputs = self
            .player
            .machine_inputs(state_machine_id)
            .map_err(js_error)?;
        Ok(inputs
            .into_iter()
            .map(|(id, name, kind, default_bool, default_number)| {
                let kind = match kind {
                    0 => "bool",
                    1 => "trigger",
                    _ => "number",
                };
                js_object(&[
                    ("id", JsValue::from_str(&id)),
                    ("name", JsValue::from_str(&name)),
                    ("kind", JsValue::from_str(kind)),
                    ("defaultBool", JsValue::from_bool(default_bool)),
                    ("defaultNumber", JsValue::from_f64(default_number)),
                ])
            })
            .collect())
    }

    /// Every audio file the document refers to, as `{ assetId, fileName,
    /// duration }` objects. Mirrors `kineto_audio_assets`.
    #[wasm_bindgen(js_name = audioAssets)]
    pub fn audio_assets(&self) -> Result<js_sys::Array, JsValue> {
        let assets = self.player.audio_assets().map_err(js_error)?;
        Ok(assets
            .into_iter()
            .map(|(id, name, duration)| {
                js_object(&[
                    ("assetId", JsValue::from_str(&id)),
                    ("fileName", JsValue::from_str(&name)),
                    ("duration", JsValue::from_f64(duration)),
                ])
            })
            .collect())
    }

    #[wasm_bindgen(js_name = lastError)]
    pub fn last_error(&self) -> String {
        self.last_error.clone()
    }
}

fn js_error(error: impl ToString) -> JsValue {
    JsValue::from_str(&error.to_string())
}

fn js_object(entries: &[(&str, JsValue)]) -> JsValue {
    let object = js_sys::Object::new();
    for (key, value) in entries {
        let _ = js_sys::Reflect::set(&object, &JsValue::from_str(key), value);
    }
    object.into()
}

fn canvas_by_id(canvas_id: &str) -> Result<web_sys::HtmlCanvasElement, String> {
    let window = web_sys::window().ok_or_else(|| "window unavailable".to_owned())?;
    let document = window
        .document()
        .ok_or_else(|| "document unavailable".to_owned())?;
    document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| format!("canvas \"{canvas_id}\" not found"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .map_err(|_| format!("element \"{canvas_id}\" is not a canvas"))
}

fn render_scene_to_canvas(
    canvas: &web_sys::HtmlCanvasElement,
    scene: &RenderScene,
    cache: &mut canvas::CanvasCache,
) -> Result<(), String> {
    if canvas.width() == 0 {
        canvas.set_width(640);
    }
    if canvas.height() == 0 {
        canvas.set_height(360);
    }
    let base = surface_transform(scene, canvas.width() as f64, canvas.height() as f64);
    canvas::render(canvas, scene, base, cache)
}

/// Document space to canvas pixels: the artboard fitted into the canvas,
/// through the camera, exactly as the vello surfaces draw it
/// (`fit_transform` · camera), so a point maps the same way on every
/// platform and `documentPoint` can undo it.
///
/// A document without a canvas size falls back to fitting the artwork's
/// bounds, which is what this preview always did.
fn surface_transform(scene: &RenderScene, width: f64, height: f64) -> Affine {
    let (cw, ch) = scene.canvas;
    if cw > 0.0 && ch > 0.0 {
        return multiply(fit_transform(scene.canvas, (width, height)), scene.camera);
    }
    let fit = Fit::for_scene(scene, width, height);
    [fit.scale, 0.0, 0.0, fit.scale, fit.offset_x, fit.offset_y]
}

#[derive(Debug, Clone, Copy)]
struct Fit {
    offset_x: f64,
    offset_y: f64,
    scale: f64,
}

impl Fit {
    fn for_scene(scene: &RenderScene, width: f64, height: f64) -> Self {
        let mut bounds = Bounds::default();
        for command in &scene.commands {
            bounds.include_command(command);
        }
        let Some((min_x, min_y, max_x, max_y)) = bounds.into_tuple() else {
            return Self {
                offset_x: 0.0,
                offset_y: 0.0,
                scale: 1.0,
            };
        };
        let scene_width = (max_x - min_x).max(1.0);
        let scene_height = (max_y - min_y).max(1.0);
        let scale = (width / scene_width).min(height / scene_height) * 0.8;
        let offset_x = (width - scene_width * scale) / 2.0 - min_x * scale;
        let offset_y = (height - scene_height * scale) / 2.0 - min_y * scale;
        Self {
            offset_x,
            offset_y,
            scale,
        }
    }
}

#[derive(Default)]
struct Bounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    has_value: bool,
}

impl Bounds {
    fn include_command(&mut self, command: &RenderCommand) {
        let t = command.transform;
        // Through the groups above this node as well, or a grouped drawing
        // would size the canvas from where it is not (issue #74).
        let mut include_local = |x: f64, y: f64| {
            let (x, y) = crate::hierarchy::apply_point(command.parent, x, y);
            self.include(x, y);
        };
        match &command.shape {
            RenderShape::Rectangle { width, height, .. }
            | RenderShape::Ellipse { width, height }
            | RenderShape::Image { width, height, .. } => {
                include_local(t.x, t.y);
                include_local(t.x + width * t.scale_x, t.y + height * t.scale_y);
            }
            // Sized from the glyph pen positions, so a text node still
            // contributes to the canvas the preview sizes to itself.
            RenderShape::Text {
                font_size, glyphs, ..
            } => {
                for glyph in glyphs {
                    include_local(t.x + glyph.x * t.scale_x, t.y + glyph.y * t.scale_y);
                    include_local(
                        t.x + glyph.x * t.scale_x,
                        t.y + (glyph.y + font_size) * t.scale_y,
                    );
                }
            }
            RenderShape::Path { contours, .. } => {
                for contour in contours {
                    for point in &contour.points {
                        include_local(
                            t.x + point.anchor_x * t.scale_x,
                            t.y + point.anchor_y * t.scale_y,
                        );
                    }
                }
            }
        }
    }

    fn include(&mut self, x: f64, y: f64) {
        if !self.has_value {
            self.min_x = x;
            self.min_y = y;
            self.max_x = x;
            self.max_y = y;
            self.has_value = true;
            return;
        }
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }

    fn into_tuple(self) -> Option<(f64, f64, f64, f64)> {
        self.has_value
            .then_some((self.min_x, self.min_y, self.max_x, self.max_y))
    }
}
