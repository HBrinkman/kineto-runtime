import 'dart:typed_data';

import 'package:flutter/widgets.dart';

import 'kineto_player_base.dart';
import 'kineto_player_stub.dart'
    if (dart.library.io) 'kineto_player_native.dart'
    if (dart.library.js_interop) 'kineto_player_web.dart' as platform;
import 'native_view.dart';

export 'kineto_player_base.dart';

/// A loaded `.kvk` document and its playback.
///
/// Show it with a [KinetoPlayerView], which advances it every frame, or drive it
/// yourself with [advance]. Call [dispose] when you are done with it.
///
/// A new player is already playing its first clip. Two things move it, and only
/// one of them is [play]:
///
/// - Time passes in [advance]. A view with `autoplay: false` does not call it, so
///   nothing moves: not the timeline, not a state machine.
/// - [play] and [pause] are the switch of the timeline alone. State machines go
///   on while it is paused.
///
/// Every call that fails throws a [KinetoRuntimeException]. Asking after a state
/// machine the document does not have gives null, or an empty list, except where
/// a member says otherwise. A disposed player throws on everything but [dispose],
/// [isDisposed] and [diagnostics].
///
/// Implemented by this package only.
abstract base class KinetoPlayer {
  /// Loads a document from the app's assets.
  static Future<KinetoPlayer> loadAsset(String assetKey) =>
      platform.loadAsset(assetKey);

  /// Loads a document from memory, a file you read or downloaded for instance.
  static Future<KinetoPlayer> loadBytesAsync(Uint8List bytes) =>
      platform.loadBytesAsync(bytes);

  /// [loadBytesAsync] without waiting. Not on web, where the engine itself has to
  /// be fetched first: there it throws [KinetoStatus.unsupported].
  static KinetoPlayer loadBytes(Uint8List bytes) => platform.loadBytes(bytes);

  /// Whether [dispose] was called.
  bool get isDisposed;

  /// Moves everything [deltaSeconds] on. A [KinetoPlayerView] does this itself
  /// unless its `autoplay` is false.
  void advance(double deltaSeconds);

  /// Starts or resumes the timeline. A new player is already playing.
  void play();

  /// Pauses the timeline where it is. State machines go on.
  void pause();

  /// Whether the timeline is playing.
  bool get isPlaying;

  /// Makes [animationId] the active clip, rewound to its start. An unknown id
  /// throws and changes nothing.
  void selectAnimation(String animationId);

  /// Sets a bool input. [inputName] is the name its author gave it.
  void setBool(String stateMachineId, String inputName, bool value);

  /// Sets a number input, in the units its author chose.
  ///
  /// The value is kept as given. A blend state compares it with its own
  /// thresholds, which can lie anywhere; a property bound to the input reads it
  /// as `0..1` and clamps it to that.
  void setNumber(String stateMachineId, String inputName, double value);

  /// Fires a trigger input. The machine acts on it in the next [advance].
  void setTrigger(String stateMachineId, String inputName);

  /// The id of the state the machine is in. Null before the first [advance].
  String? getActiveState(String stateMachineId);

  /// The id of the running transition, or null.
  String? getActiveTransition(String stateMachineId);

  /// How far the running transition is, `0..1`, and 0 without one. Throws for a
  /// state machine the document does not have.
  double getTransitionProgress(String stateMachineId);

  /// The document's state machines.
  List<KinetoMachineInfo> stateMachines();

  /// One machine's inputs.
  List<KinetoInputInfo> inputs(String machineId);

  /// The document's animation clips.
  List<KinetoClipInfo> clips();

  /// Delivers a pointer event at a document point, see [documentPoint]. Whatever
  /// listens there drives its input: name a place, not an input.
  ///
  /// Returns how many listeners fired. A [KinetoPlayerView] does this itself.
  int pointerEvent(KinetoPointerEvent event, double x, double y);

  /// A drag, or a mouse or stylus hovering, at a document point. Drives what
  /// follows the pointer, and fires Pointer Enter and Exit listeners as it
  /// crosses an edge. Send [KinetoPointerEvent.exit] through [pointerEvent] when
  /// a touch lifts or the pointer leaves the view.
  ///
  /// Returns how many listeners fired.
  int pointerMoved(double x, double y);

  /// A point on a view of [viewSize], in document space: undoes the fit and the
  /// camera the player draws with. [position] and [viewSize] must use the same
  /// unit; which one does not matter.
  Offset documentPoint(Offset position, Size viewSize);

  /// The topmost artwork at a document point, or null.
  RuntimeTapTarget? hitTestDocumentPoint(Offset position);

  /// [hitTestDocumentPoint] for a point on a view of [viewportSize].
  RuntimeTapTarget? hitTestViewportPoint(Offset position, Size viewportSize) =>
      viewportSize.isEmpty
          ? null
          : hitTestDocumentPoint(documentPoint(position, viewportSize));

  /// Every audio file the document needs. A `.kvk` carries none of them.
  List<KinetoAudioAssetInfo> audioAssets();

  /// Every sound a state machine can fire.
  List<KinetoAudioEvent> audioEvents();

  /// The sounds fired since the last call, in order, by id. The same sound twice
  /// is two firings. Ask after [advance] and after [pointerEvent].
  ///
  /// A [KinetoPlayerView] given `sounds` takes them itself. Nobody has to: only
  /// the latest are kept.
  List<String> takeFiredAudioEvents();

  /// The timeline audio that should be sounding now. Ask after [advance].
  List<KinetoActiveAudioClip> activeAudioClips();

  /// The document's background as `[r, g, b, a]`, 0-255, not premultiplied. All
  /// zero when it has none.
  List<int> backgroundColor();

  /// One evaluated value of the current frame, or null when it has none. For
  /// tests that compare platforms; an app shows a frame instead.
  double? overrideScalar(String nodeId, String key);

  /// A summary for a bug report. Works on a disposed player too.
  KinetoRuntimeDiagnostics diagnostics({String? assetName, String? lastError});

  /// A [KinetoPlayerView] of this player.
  Widget asWidget({Key? key, bool autoplay = true}) =>
      KinetoPlayerView(key: key, player: this, autoplay: autoplay);

  /// Frees the player. Safe to call twice, and while a view still shows it.
  void dispose();
}
