import 'package:flutter/services.dart';

import 'kineto_player.dart';
import 'kineto_web_codec.dart';
import 'web_runtime_bridge.dart' as web_bridge;

Future<KinetoPlayer> loadAsset(String assetKey) async {
  final data = await rootBundle.load(assetKey);
  return WebKinetoPlayer._(
    await web_bridge.createWasmPlayer(
      data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes),
    ),
    assetKey,
  );
}

Future<KinetoPlayer> loadBytesAsync(Uint8List bytes) async =>
    WebKinetoPlayer._(await web_bridge.createWasmPlayer(bytes), null);

KinetoPlayer loadBytes(Uint8List bytes) => throw const KinetoRuntimeException(
      KinetoStatus.unsupported,
      'On web the engine is fetched first: use loadBytesAsync.',
    );

/// [KinetoPlayer] on the engine compiled to wasm.
final class WebKinetoPlayer extends KinetoPlayer {
  WebKinetoPlayer._(this._wasmPlayer, this._assetName);

  Object? _wasmPlayer;
  final String? _assetName;

  @override
  bool get isDisposed => _wasmPlayer == null;

  @override
  void advance(double deltaSeconds) =>
      _call('advance', [deltaSeconds], KinetoStatus.advanceFailed);

  @override
  void play() => _call('play');

  @override
  void pause() => _call('pause');

  @override
  bool get isPlaying => _call('isPlaying') == true;

  @override
  void selectAnimation(String animationId) =>
      _call('selectAnimation', [animationId]);

  @override
  void setBool(String stateMachineId, String inputName, bool value) =>
      _call('setBool', [stateMachineId, inputName, value]);

  @override
  void setNumber(String stateMachineId, String inputName, double value) =>
      _call('setNumber', [stateMachineId, inputName, value]);

  @override
  void setTrigger(String stateMachineId, String inputName) =>
      _call('setTrigger', [stateMachineId, inputName]);

  @override
  String? getActiveState(String stateMachineId) =>
      _call('activeState', [stateMachineId]) as String?;

  @override
  String? getActiveTransition(String stateMachineId) =>
      _call('activeTransition', [stateMachineId]) as String?;

  @override
  double getTransitionProgress(String stateMachineId) =>
      (_call('transitionProgress', [stateMachineId]) as num).toDouble();

  @override
  List<KinetoMachineInfo> stateMachines() =>
      decodeWasmStateMachines(_call('stateMachines'));

  @override
  List<KinetoInputInfo> inputs(String machineId) =>
      decodeWasmInputs(_call('machineInputs', [machineId]));

  @override
  List<KinetoClipInfo> clips() => decodeWasmClips(_call('animations'));

  @override
  int pointerEvent(KinetoPointerEvent event, double x, double y) =>
      (_call('pointerEvent', [event.name, x, y]) as num).toInt();

  @override
  int pointerMoved(double x, double y) =>
      (_call('pointerMoved', [x, y]) as num).toInt();

  @override
  Offset documentPoint(Offset position, Size viewSize) => decodeWasmPoint(
        _call(
          'documentPoint',
          [viewSize.width, viewSize.height, position.dx, position.dy],
        ),
      );

  @override
  RuntimeTapTarget? hitTestDocumentPoint(Offset position) =>
      switch (_call('hitTestDocumentPoint', [position.dx, position.dy])) {
        final String nodeId => RuntimeTapTarget(nodeId: nodeId),
        _ => null,
      };

  @override
  List<KinetoAudioAssetInfo> audioAssets() =>
      decodeWasmAudioAssets(_call('audioAssets'));

  @override
  List<KinetoAudioEvent> audioEvents() =>
      decodeWasmAudioEvents(_call('audioEvents'));

  @override
  List<String> takeFiredAudioEvents() =>
      decodeWasmStrings(_call('takeFiredAudioEvents'));

  @override
  List<KinetoActiveAudioClip> activeAudioClips() =>
      decodeWasmActiveAudioClips(_call('activeAudioClips'));

  @override
  List<int> backgroundColor() => decodeWasmRgba(_call('backgroundColor'));

  @override
  double? overrideScalar(String nodeId, String key) =>
      switch (_call('overrideScalar', [nodeId, key])) {
        final num value => value.toDouble(),
        _ => null,
      };

  /// Draws the current frame into [canvas], an `HTMLCanvasElement`.
  void renderToCanvasElement(Object canvas) =>
      _call('renderToCanvasElement', [canvas], KinetoStatus.renderFailed);

  @override
  KinetoRuntimeDiagnostics diagnostics({
    String? assetName,
    String? lastError,
  }) {
    final engineError = isDisposed ? '' : _call('lastError') as String;
    return KinetoRuntimeDiagnostics(
      platform: 'web',
      renderer: 'WebAssembly, drawing on a 2D canvas',
      isDisposed: isDisposed,
      assetName: assetName ?? _assetName,
      lastError: lastError ?? (engineError.isEmpty ? null : engineError),
    );
  }

  @override
  void dispose() {
    final wasmPlayer = _wasmPlayer;
    _wasmPlayer = null;
    if (wasmPlayer != null) web_bridge.callWasm(wasmPlayer, 'free');
  }

  Object? _call(
    String name, [
    List<Object?> args = const [],
    KinetoStatus failure = KinetoStatus.invalidArgument,
  ]) {
    final wasmPlayer = _wasmPlayer;
    if (wasmPlayer == null) {
      throw const KinetoRuntimeException(
        KinetoStatus.nullPointer,
        'KinetoPlayer has been disposed',
      );
    }
    return web_bridge.callWasm(wasmPlayer, name, args, failure);
  }
}
