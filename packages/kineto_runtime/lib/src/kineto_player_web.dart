import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'kineto_player_base.dart';
import 'kineto_web_codec.dart';
import 'native_view_web.dart';
import 'web_runtime_bridge.dart' as web_bridge;

export 'kineto_player_base.dart';

final class KinetoPlayer {
  KinetoPlayer._(this._bytes, {this.assetName, Object? wasmPlayer})
      : _wasmPlayer = wasmPlayer;

  Uint8List? _bytes;
  Object? _wasmPlayer;
  double _currentTime = 0;

  final String? assetName;

  static Future<KinetoPlayer> loadAsset(String assetKey) async {
    final data = await rootBundle.load(assetKey);
    final bytes =
        data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
    return KinetoPlayer._(
      bytes,
      assetName: assetKey,
      wasmPlayer: await web_bridge.createWasmPlayer(bytes),
    );
  }

  static KinetoPlayer loadBytes(Uint8List bytes) =>
      KinetoPlayer._(Uint8List.fromList(bytes));

  static Future<KinetoPlayer> loadBytesAsync(Uint8List bytes) async {
    final copiedBytes = Uint8List.fromList(bytes);
    return KinetoPlayer._(
      copiedBytes,
      wasmPlayer: await web_bridge.createWasmPlayer(copiedBytes),
    );
  }

  bool get isDisposed => _bytes == null;

  int get nativeHandleAddress {
    throw const KinetoRuntimeException(
      KinetoStatus.unsupported,
      'Web runtime uses wasm handles; JS glue is not packaged yet.',
    );
  }

  void advance(double deltaSeconds) {
    _checkOpen();
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer != null) {
      web_bridge.advanceWasmPlayer(wasmPlayer, deltaSeconds);
    }
    _currentTime += deltaSeconds < 0 ? 0 : deltaSeconds;
  }

  void setBool(String stateMachineId, String inputName, bool value) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    web_bridge.setWasmBool(
      wasmPlayer,
      stateMachineId,
      inputName,
      value,
    );
  }

  void setNumber(String stateMachineId, String inputName, double value) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    web_bridge.setWasmNumber(
      wasmPlayer,
      stateMachineId,
      inputName,
      value,
    );
  }

  int pointerEvent(KinetoPointerEvent event, double x, double y) {
    _checkOpen();
    return web_bridge.wasmPointerEvent(_checkedWasmPlayer(), event.name, x, y);
  }

  void setTrigger(String stateMachineId, String inputName) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    web_bridge.setWasmTrigger(
      wasmPlayer,
      stateMachineId,
      inputName,
    );
  }

  String? getActiveState(String stateMachineId) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) return null;
    return web_bridge.getWasmActiveState(wasmPlayer, stateMachineId);
  }

  String? getActiveTransition(String stateMachineId) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) return null;
    return web_bridge.getWasmActiveTransition(wasmPlayer, stateMachineId);
  }

  double getTransitionProgress(String stateMachineId) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) return 0;
    return web_bridge.getWasmTransitionProgress(wasmPlayer, stateMachineId);
  }

  RuntimeTapTarget? hitTestDocumentPoint(Offset position) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) return null;
    final nodeId = web_bridge.hitTestWasmDocumentPoint(
      wasmPlayer,
      position.dx,
      position.dy,
    );
    return nodeId == null ? null : RuntimeTapTarget(nodeId: nodeId);
  }

  RuntimeTapTarget? hitTestViewportPoint(Offset position, Size viewportSize) {
    if (_wasmPlayer == null || viewportSize.isEmpty) return null;
    return hitTestDocumentPoint(documentPoint(position, viewportSize));
  }

  void renderToCanvas(String canvasId) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    web_bridge.renderWasmToCanvas(wasmPlayer, canvasId);
  }

  /// Draws into [canvas], an `HTMLCanvasElement`, when the wasm exports
  /// `renderToCanvasElement`; otherwise by its id, which it must then carry.
  /// Web only: what [KinetoPlayerView] renders with.
  void renderToCanvasElement(Object canvas, String canvasId) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    if (_method('renderToCanvasElement') != null) {
      web_bridge.renderWasmToCanvasElement(wasmPlayer, canvas);
    } else {
      web_bridge.renderWasmToCanvas(wasmPlayer, canvasId);
    }
  }

  KinetoRuntimeDiagnostics diagnostics({
    String? assetName,
    String? lastError,
  }) =>
      KinetoRuntimeDiagnostics(
        platform: 'web',
        renderer: _wasmPlayer == null
            ? 'Web wasm assets packaged; bridge not ready'
            : 'Web wasm-bindgen runtime, Canvas2D renderer',
        isDisposed: isDisposed,
        assetName: assetName ?? this.assetName,
        nativeHandleAddress: null,
        lastError: lastError,
      );

  double get debugCurrentTime => _currentTime;

  int? get debugByteLength => _bytes?.length;

  Widget asWidget({Key? key, bool autoplay = true}) =>
      KinetoPlayerView(key: key, player: this, autoplay: autoplay);

  void dispose() {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer != null) {
      web_bridge.disposeWasmPlayer(wasmPlayer);
    }
    _wasmPlayer = null;
    _bytes = null;
  }

  /// Platform views own a player reference on iOS and Android only; the web
  /// view draws through the same wasm object this player holds.
  int retainForView() => throw const KinetoRuntimeException(
        KinetoStatus.unsupported,
        'Web views share the wasm player; there is nothing to retain.',
      );

  // Everything below is answered by the wasm when the packaged pkg exports it,
  // and throws an [UnsupportedError] naming the missing export when it does not
  // (see `kinetoWasmMethods`). The pkg is rebuilt separately from this package.

  /// A drag, or a mouse hovering: fires Pointer Enter/Exit as the pointer
  /// crosses a subject's edge. Send [KinetoPointerEvent.exit] through
  /// [pointerEvent] when a touch lifts or the pointer leaves the view.
  void pointerMoved(double x, double y) {
    _call('pointerMoved', [x, y]);
  }

  /// Starts the active clip. The timeline, and its audio, only move while
  /// playing.
  void play() {
    _call('play');
  }

  /// Pauses playback, leaving the playhead where it is.
  void pause() {
    _call('pause');
  }

  /// Makes [animationId] the active clip, rewound to its start.
  void selectAnimation(String animationId) {
    _call('selectAnimation', [animationId]);
  }

  List<KinetoMachineInfo> stateMachines() =>
      decodeWasmStateMachines(_call('stateMachines'));

  /// One machine's inputs. Empty when nothing carries [machineId].
  List<KinetoInputInfo> inputs(String machineId) =>
      decodeWasmInputs(_call('inputs', [machineId]));

  List<KinetoClipInfo> clips() => decodeWasmClips(_call('clips'));

  /// Every audio file this document needs.
  List<KinetoAudioAssetInfo> audioAssets() =>
      decodeWasmAudioAssets(_call('audioAssets'));

  /// The timeline audio that should be sounding. Poll it after [advance].
  List<KinetoActiveAudioClip> activeAudioClips() =>
      decodeWasmActiveAudioClips(_call('activeAudioClips'));

  /// Every sound the document names, so a firing can be mapped to the app's
  /// own audio.
  List<KinetoAudioEvent> audioEvents() =>
      decodeWasmAudioEvents(_call('audioEvents'));

  /// The sounds fired since the last call, in order. Draining and never
  /// de-duplicated. A [KinetoPlayerView] given `sounds` drains them itself.
  List<String> takeFiredAudioEvents() =>
      decodeWasmStrings(_call('takeFiredAudioEvents'));

  /// A point on a view of [viewSize], in document space: the wasm undoes the
  /// fit and camera it renders with. Logical or canvas pixels both work, as
  /// long as [position] and [viewSize] use the same unit.
  Offset documentPoint(Offset position, Size viewSize) => decodeWasmPoint(
        _call(
          'documentPoint',
          [position.dx, position.dy, viewSize.width, viewSize.height],
        ),
      );

  /// One evaluated scalar of the current frame, or null when it carries none.
  double? overrideScalar(String nodeId, String key) =>
      switch (_call('overrideScalar', [nodeId, key])) {
        final num value => value.toDouble(),
        _ => null,
      };

  /// The document's background as straight `[r, g, b, a]`, 0-255. All zero
  /// when it has none.
  List<int> backgroundColor() => decodeWasmRgba(_call('backgroundColor'));

  /// Whether the loaded wasm answers [capability], a key of
  /// `kinetoWasmMethods` such as `pointerMoved` or `play`.
  bool supportsCapability(String capability) =>
      _wasmPlayer != null && _method(capability) != null;

  final Map<String, String?> _methods = {};

  String? _method(String capability) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) return null;
    return _methods.putIfAbsent(
      capability,
      () => resolveKinetoWasmMethod(
        capability,
        (name) => web_bridge.wasmHasMethod(wasmPlayer, name),
      ),
    );
  }

  Object? _call(String capability, [List<Object?> args = const []]) {
    _checkOpen();
    final wasmPlayer = _checkedWasmPlayer();
    final name = _method(capability);
    if (name == null) throw kinetoWebUnsupported(capability);
    try {
      return web_bridge.callWasm(wasmPlayer, name, args);
    } on Object catch (error) {
      if (error is UnsupportedError) rethrow;
      throw KinetoRuntimeException(KinetoStatus.invalidArgument, '$error');
    }
  }

  void _checkOpen() {
    if (isDisposed) {
      throw const KinetoRuntimeException(
        KinetoStatus.nullPointer,
        'KinetoPlayer has been disposed',
      );
    }
  }

  Object _checkedWasmPlayer() {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer != null) return wasmPlayer;
    throw const KinetoRuntimeException(
      KinetoStatus.unsupported,
      'Web runtime bridge is not ready.',
    );
  }
}
