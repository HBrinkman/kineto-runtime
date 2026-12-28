@TestOn('browser')
library;

import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

/// A stand-in for `KinetoWasmPlayer`, so the web player's interop runs in a real
/// browser without the wasm.
JSObject _fakeWasmPlayer(List<String> calls) {
  final player = JSObject();
  void method(String name, JSFunction function) =>
      player.setProperty(name.toJS, function);

  method(
    'documentPoint',
    ((JSNumber w, JSNumber h, JSNumber x, JSNumber y) {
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
  method(
    'setBool',
    ((JSString machine, JSString input, JSBoolean value) =>
        _throw.callAsFunction(null, 'invalidArgument'.toJS, 'no such input'.toJS)).toJS,
  );
  method(
    'advance',
    ((JSNumber delta) => _throw.callAsFunction(null, null, 'broke'.toJS)).toJS,
  );
  return player;
}

/// Throws what the engine throws: an `Error` with a `status`.
final JSFunction _throw = globalContext.callMethod<JSFunction>(
  'eval'.toJS,
  '''(status, message) => {
    const error = new Error(message);
    if (status) error.status = status;
    throw error;
  }'''
      .toJS,
);

Matcher _throwsKineto(KinetoStatus status, String message) => throwsA(
      isA<KinetoRuntimeException>()
          .having((e) => e.status, 'status', status)
          .having((e) => e.message, 'message', contains(message)),
    );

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
  test('should decode what the engine answers', () async {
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

  test('should throw the same exception as on the other platforms', () async {
    // Arrange
    final player = await _load(_fakeWasmPlayer([]));

    // Act + Assert
    expect(
      () => player.setBool('m', 'nope', true),
      _throwsKineto(KinetoStatus.invalidArgument, 'no such input'),
    );
    expect(
      () => player.advance(0.1),
      _throwsKineto(KinetoStatus.advanceFailed, 'broke'),
    );
    player.dispose();
    expect(
      () => player.getActiveState('m'),
      _throwsKineto(KinetoStatus.nullPointer, 'disposed'),
    );
  });

  test('should refuse to load without waiting for the engine', () {
    expect(
      () => KinetoPlayer.loadBytes(Uint8List(8)),
      _throwsKineto(KinetoStatus.unsupported, 'loadBytesAsync'),
    );
  });

  test('should report a document the engine refuses', () async {
    final refuse = globalContext.callMethod<JSFunction>(
      'eval'.toJS,
      '''async () => {
        throw Object.assign(new Error("not a kvk"), { status: "loadFailed" });
      }'''
          .toJS,
    );
    globalContext.setProperty(
      '__kinetoRuntimeBridge'.toJS,
      JSObject()..setProperty('createPlayer'.toJS, refuse),
    );
    await expectLater(
      KinetoPlayer.loadBytesAsync(Uint8List(8)),
      _throwsKineto(KinetoStatus.loadFailed, 'not a kvk'),
    );
  });

  test('should fail, not hand out a dead player, without the engine', () async {
    // Act: the test server has no bridge script to give.
    globalContext.delete('__kinetoRuntimeBridge'.toJS);
    await expectLater(
      KinetoPlayer.loadBytesAsync(Uint8List(8)),
      _throwsKineto(KinetoStatus.unsupported, 'not available'),
    );

    // Assert: the next call tries again.
    final player = await _load(_fakeWasmPlayer([]));
    expect(player.isDisposed, isFalse);
  });

  test('should call the engine methods', () async {
    // Arrange
    final calls = <String>[];
    final player = await _load(_fakeWasmPlayer(calls));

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

  testWidgets('should tell the app what stopped the view', (tester) async {
    // Arrange
    final wasm = _fakeWasmPlayer([])
      ..setProperty(
        'documentPoint'.toJS,
        ((JSNumber w, JSNumber h, JSNumber x, JSNumber y) =>
                _throw.callAsFunction(null, 'renderFailed'.toJS, 'gone'.toJS))
            .toJS,
      );
    final player = (await tester.runAsync(() => _load(wasm)))!;
    final errors = <KinetoRuntimeException>[];
    await tester.pumpWidget(
      Center(
        child: KinetoPlayerView(
          player: player,
          autoplay: false,
          onError: errors.add,
        ),
      ),
    );

    // Act
    await tester.tapAt(tester.getCenter(find.byType(KinetoPlayerView)));
    await tester.pump();

    // Assert
    expect(errors.first.status, KinetoStatus.renderFailed);
    expect(errors.first.message, contains('gone'));
  });
}
