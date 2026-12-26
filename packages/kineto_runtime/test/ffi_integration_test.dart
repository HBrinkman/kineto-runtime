import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

void main() {
  test('should throw load error when bytes are not a kvk document', () {
    expect(
      () => KinetoPlayer.loadBytes(Uint8List.fromList([0, 1, 2])),
      throwsA(
        isA<KinetoRuntimeException>()
            .having((e) => e.status, 'status', KinetoStatus.loadFailed)
            .having((e) => e.message, 'message', contains(': ')),
      ),
    );
    expect(
      () => KinetoPlayer.loadBytes(Uint8List(0)),
      throwsA(
        isA<KinetoRuntimeException>()
            .having((e) => e.status, 'status', KinetoStatus.loadFailed)
            .having((e) => e.message, 'message', contains('empty')),
      ),
    );
  });

  test('should load sample kvk and advance through Rust FFI when dylib exists',
      () {
    final sample = File('example/assets/sample.kvk');
    expect(sample.existsSync(), isTrue);

    final player = KinetoPlayer.loadBytes(sample.readAsBytesSync());
    addTearDown(player.dispose);

    player.advance(0.016);
    expect(player.isPlaying, isTrue);
  });

  test('should load sample kvk through async bytes API', () async {
    final sample = File('example/assets/sample.kvk');
    expect(sample.existsSync(), isTrue);

    final player = await KinetoPlayer.loadBytesAsync(sample.readAsBytesSync());
    addTearDown(player.dispose);

    player.advance(0.016);
    expect(player.isPlaying, isTrue);
  });

  test('should expose diagnostics for a loaded player', () {
    final sample = File('example/assets/sample.kvk');
    expect(sample.existsSync(), isTrue);

    final player = KinetoPlayer.loadBytes(sample.readAsBytesSync());
    addTearDown(player.dispose);

    final diagnostics =
        player.diagnostics(assetName: 'example/assets/sample.kvk');

    expect(diagnostics.assetName, 'example/assets/sample.kvk');
    expect(diagnostics.isDisposed, isFalse);
    expect(diagnostics.platform, isNotEmpty);
    expect(diagnostics.renderer, isNotEmpty);
  });
  group('pointer hover', () {
    // Written by the engine's tests/hover.rs: a group `button` holding `icon`
    // (400..440 × 200..240), Enter and Exit listeners on both, Down and Up on
    // `button`.
    KinetoPlayer load() {
      final player = KinetoPlayer.loadBytes(
        File(
          '../../runtimes/swift/KinetoRuntime/Tests/KinetoRuntimeTests/'
          'Fixtures/hover.kvk',
        ).readAsBytesSync(),
      );
      addTearDown(player.dispose);
      return player;
    }

    test('should exit what a move entered wherever the exit lands', () {
      final player = load();
      player.pointerMoved(410, 210);
      expect(player.pointerEvent(KinetoPointerEvent.exit, 790, 590), 2);
      expect(player.pointerEvent(KinetoPointerEvent.exit, 790, 590), 0);
    });

    test('should end the hover when a touch lifts', () {
      final player = load();
      expect(player.pointerEvent(KinetoPointerEvent.down, 410, 210), 3);
      expect(player.pointerEvent(KinetoPointerEvent.up, 410, 210), 1);
      expect(player.pointerEvent(KinetoPointerEvent.exit, 410, 210), 2);
    });
  });
}
