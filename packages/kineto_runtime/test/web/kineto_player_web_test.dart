@TestOn('browser')
library;

import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

/// A stand-in for `KinetoWasmPlayer` exposing the exports of the committed pkg,
/// optionally with the ones a newer pkg adds, so the web player's interop and
/// feature detection run in a real browser without the wasm.
JSObject _fakeWasmPlayer(List<String> calls, {bool newer = false}) {
  final player = JSObject();
  void method(String name, JSFunction function) =>
      player.setProperty(name.toJS, function);

  method(
    'documentPoint',
    ((JSNumber x, JSNumber y, JSNumber w, JSNumber h) {
      calls.add('documentPoint');
      return Float64List.fromList([
        x.toDartDouble / w.toDartDouble * 1000,
        y.toDartDouble / h.toDartDouble * 500,
      ]).toJS;
    }).toJS,
  );
  method(
    'backgroundColor',
    (() => Uint8List.fromList([10, 20, 30, 255]).toJS).toJS,
  );
  method(
    'audioEvents',
    (() => [
          {'id': 'e1', 'name': 'Click', 'sourceName': 'click.wav'},
        ].jsify()).toJS,
  );
  method(
    'takeFiredAudioEvents',
    (() => ['e1', 'e1'].jsify()).toJS,
  );
  method(
    'overrideScalar',
    ((JSString node, JSString key) =>
        node.toDart == 'hand' ? 2.5.toJS : null).toJS,
  );
  method(
    'hitTestDocumentPoint',
    ((JSNumber x, JSNumber y) => x.toDartDouble > 500 ? 'right'.toJS : null)
        .toJS,
  );
  method('free', (() => calls.add('free')).toJS);
  if (newer) {
    method(
      'pointerMoved',
      ((JSNumber x, JSNumber y) {
        calls.add('pointerMoved ${x.toDartDouble} ${y.toDartDouble}');
        return 0.toJS;
      }).toJS,
    );
    method('play', (() => calls.add('play')).toJS);
    method('pause', (() => calls.add('pause')).toJS);
    method(
      'selectAnimation',
      ((JSString id) => calls.add('select ${id.toDart}')).toJS,
    );
    method(
      'stateMachines',
      (() => [
            {'id': 'm1', 'name': 'Main'},
          ].jsify()).toJS,
    );
    method(
      'machineInputs',
      ((JSString machine) => [
            {
              'id': 'i1',
              'name': 'isOn',
              'kind': 'bool',
              'defaultBool': true,
              'defaultNumber': 0,
            },
          ].jsify()).toJS,
    );
    method(
      'activeAudioClips',
      (() => [
            {
              'trackId': 't',
              'assetId': 'a',
              'fileName': 'music.mp3',
              'sourcePosition': 0.5,
              'volume': 1,
            },
          ].jsify()).toJS,
    );
  }
  return player;
}

Future<KinetoPlayer> _load(JSObject wasmPlayer) async {
  final bridge = JSObject()
    ..setProperty(
      'createPlayer'.toJS,
      ((JSAny bytes) => Future.value(wasmPlayer).toJS).toJS,
    );
  globalContext.setProperty('__kinetoRuntimeBridge'.toJS, bridge);
  return KinetoPlayer.loadBytesAsync(Uint8List.fromList([1, 2, 3]));
}

void main() {
  test('should answer from the exports the committed pkg has', () async {
    // Arrange
    final calls = <String>[];
    final player = await _load(_fakeWasmPlayer(calls));

    // Act + Assert
    expect(
      player.documentPoint(const Offset(50, 25), const Size(100, 50)),
      const Offset(500, 250),
    );
    expect(player.backgroundColor(), [10, 20, 30, 255]);
    expect(player.audioEvents().single.sourceName, 'click.wav');
    expect(player.takeFiredAudioEvents(), ['e1', 'e1']);
    expect(player.overrideScalar('hand', 'x'), 2.5);
    expect(player.overrideScalar('foot', 'x'), isNull);
    expect(
      player
          .hitTestViewportPoint(const Offset(90, 10), const Size(100, 50))
          ?.nodeId,
      'right',
    );
    player.dispose();
    expect(calls.last, 'free');
  });

  test('should throw UnsupportedError for exports an older pkg lacks', () async {
    // Arrange
    final player = await _load(_fakeWasmPlayer([]));

    // Act + Assert
    expect(() => player.pointerMoved(1, 2), throwsUnsupportedError);
    expect(player.play, throwsUnsupportedError);
    expect(() => player.selectAnimation('a'), throwsUnsupportedError);
    expect(player.stateMachines, throwsUnsupportedError);
    expect(player.activeAudioClips, throwsUnsupportedError);
  });

  test('should call the exports a newer pkg adds', () async {
    // Arrange
    final calls = <String>[];
    final player = await _load(_fakeWasmPlayer(calls, newer: true));

    // Act
    player
      ..pointerMoved(1, 2)
      ..play()
      ..pause()
      ..selectAnimation('walk');

    // Assert
    expect(calls, ['pointerMoved 1 2', 'play', 'pause', 'select walk']);
    expect(player.stateMachines().single.name, 'Main');
    expect(player.inputs('m1').single.kind, KinetoInputKind.bool);
    expect(player.activeAudioClips().single.sourcePosition, 0.5);
  });

  testWidgets('should size the view to its constraints', (tester) async {
    // Arrange: the JS promise resolves on the real event loop.
    final player = (await tester.runAsync(() => _load(_fakeWasmPlayer([]))))!;

    // Act
    await tester.pumpWidget(
      Center(
        child: SizedBox(
          width: 320,
          height: 200,
          child: KinetoPlayerView(player: player, autoplay: false),
        ),
      ),
    );

    // Assert
    expect(tester.getSize(find.byType(KinetoPlayerView)), const Size(320, 200));
  });
}
