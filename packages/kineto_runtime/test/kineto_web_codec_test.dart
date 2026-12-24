import 'dart:typed_data';

import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';
import 'package:kineto_runtime/src/kineto_web_codec.dart';

void main() {
  group('resolveKinetoWasmMethod', () {
    test('should pick the first export the wasm has', () {
      // Act
      final name = resolveKinetoWasmMethod(
        'inputs',
        (name) => name == 'machineInputs',
      );

      // Assert
      expect(name, 'machineInputs');
    });

    test('should return null when an older pkg lacks the export', () {
      // Act
      final name = resolveKinetoWasmMethod('pointerMoved', (_) => false);

      // Assert
      expect(name, isNull);
    });

    test('should name the missing export in the unsupported error', () {
      // Act
      final error = kinetoWebUnsupported('selectAnimation');

      // Assert
      expect(error, isA<UnsupportedError>());
      expect(error.message, contains('selectAnimation'));
      expect(error.message, contains('web/pkg'));
    });
  });

  group('decoders', () {
    test('should decode audio events from wasm objects', () {
      // Act
      final events = decodeWasmAudioEvents([
        {'id': 'e1', 'name': 'Click', 'sourceName': 'click.wav'},
        {'id': 'e2', 'name': 'Pop', 'sourceName': null},
        {'name': 'no id'},
      ]);

      // Assert
      expect(events.map((e) => (e.id, e.name, e.sourceName)), [
        ('e1', 'Click', 'click.wav'),
        ('e2', 'Pop', null),
      ]);
    });

    test('should decode active audio clips from wasm objects', () {
      // Act
      final clips = decodeWasmActiveAudioClips([
        {
          'trackId': 't1',
          'assetId': 'a1',
          'fileName': 'music.mp3',
          'sourcePosition': 1.25,
          'volume': 0.5,
        },
        {'trackId': 't2', 'sourcePosition': 'x', 'volume': 1},
      ]);

      // Assert
      expect(clips, hasLength(1));
      expect(clips.single.trackId, 't1');
      expect(clips.single.fileName, 'music.mp3');
      expect(clips.single.sourcePosition, 1.25);
      expect(clips.single.volume, 0.5);
    });

    test('should decode C ABI records as well as objects', () {
      // Act
      final machines = decodeWasmStateMachines('m1\tMain\nm2\tHover\n');
      final inputs = decodeWasmInputs('i1\tisOn\t0\t1\t0\ni2\tlevel\t2\t0\t3.5');
      final clips = decodeWasmClips('c1\tIdle\t2.5');
      final assets = decodeWasmAudioAssets('a1\tclick.wav\t0.3');

      // Assert
      expect(machines.map((m) => (m.id, m.name)), [
        ('m1', 'Main'),
        ('m2', 'Hover'),
      ]);
      expect(inputs.map((i) => (i.name, i.kind, i.defaultBool, i.defaultNumber)),
          [
            ('isOn', KinetoInputKind.bool, true, 0.0),
            ('level', KinetoInputKind.number, false, 3.5),
          ]);
      expect(clips.single.duration, 2.5);
      expect(assets.single.fileName, 'click.wav');
    });

    test('should decode audio assets keyed by assetId', () {
      // Act
      final assets = decodeWasmAudioAssets([
        {'assetId': 'a1', 'fileName': 'click.wav', 'duration': 0.3},
      ]);

      // Assert
      expect(assets.single.id, 'a1');
      expect(assets.single.duration, 0.3);
    });

    test('should decode input kinds by index or name and skip unknown ones', () {
      // Act
      final inputs = decodeWasmInputs([
        {'id': 'a', 'name': 'go', 'kind': 'trigger'},
        {'id': 'b', 'name': 'n', 'kind': 2, 'defaultNumber': 4},
        {'id': 'c', 'name': 'future', 'kind': 9},
      ]);

      // Assert
      expect(inputs.map((i) => i.kind), [
        KinetoInputKind.trigger,
        KinetoInputKind.number,
      ]);
      expect(inputs.last.defaultNumber, 4);
    });

    test('should decode fired ids from an array or a joined string', () {
      expect(decodeWasmStrings(['a', 'a', '']), ['a', 'a']);
      expect(decodeWasmStrings('x\ny\n'), ['x', 'y']);
      expect(decodeWasmStrings(null), isEmpty);
    });

    test('should decode the background colour from a typed array', () {
      expect(
        decodeWasmRgba(Uint8List.fromList([255, 128, 0, 255])),
        [255, 128, 0, 255],
      );
      expect(decodeWasmRgba(null), [0, 0, 0, 0]);
    });

    test('should decode a document point and reject a malformed one', () {
      expect(decodeWasmPoint(Float64List.fromList([3, 4])), const Offset(3, 4));
      expect(
        () => decodeWasmPoint(const []),
        throwsA(isA<KinetoRuntimeException>()),
      );
    });
  });

  group('sizing', () {
    test('should take all the space the constraints give', () {
      // Act
      final size = kinetoWebViewSize(
        BoxConstraints.loose(const Size(800, 450)),
      );

      // Assert
      expect(size, const Size(800, 450));
    });

    test('should fall back to the canvas default on an unbounded axis', () {
      // Act
      final size = kinetoWebViewSize(
        const BoxConstraints(maxWidth: 500),
      );

      // Assert
      expect(size, const Size(500, 150));
    });

    test('should size the backing store in device pixels', () {
      // Act
      final backing = kinetoCanvasBackingSize(const Size(320.4, 180), 2);

      // Assert
      expect(backing, (width: 641, height: 360));
    });

    test('should keep the backing store at least one pixel', () {
      expect(kinetoCanvasBackingSize(Size.zero, 3), (width: 1, height: 1));
      expect(
        kinetoCanvasBackingSize(const Size(10, 10), double.nan),
        (width: 10, height: 10),
      );
    });
  });
}
