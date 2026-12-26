import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

void main() {
  group('KinetoSounds', () {
    test('should encode every binding for the native view', () {
      // Arrange
      final bytes = Uint8List.fromList([1, 2, 3]);
      final sounds = KinetoSounds(
        byEventId: {'event-click': const KinetoSoundSource.asset('a/click.wav')},
        byName: {'Success': const KinetoSoundSource.file('/tmp/success.wav')},
        bySourceName: {
          'pop.wav': KinetoSoundSource.bytes(bytes, extension: 'wav'),
        },
        timeline: false,
      );

      // Act
      final params = sounds.toCreationParams();

      // Assert
      expect(params, {
        'byEventId': {
          'event-click': {'kind': 'asset', 'value': 'a/click.wav'},
        },
        'byName': {
          'Success': {'kind': 'file', 'value': '/tmp/success.wav'},
        },
        'bySourceName': {
          'pop.wav': {'kind': 'bytes', 'value': bytes, 'extension': 'wav'},
        },
        'timeline': false,
        'iosAudioSession': 'unchanged',
      });
    });

    test('should bind assets by file name and by stem', () {
      // Act
      final sounds = KinetoSounds.fromAssets([
        'assets/sounds/click.wav',
        'assets/sounds/success.wav',
      ]);

      // Assert
      expect(
        sounds.bySourceName['click.wav'],
        const KinetoSoundSource.asset('assets/sounds/click.wav'),
      );
      expect(
        sounds.byName['success'],
        const KinetoSoundSource.asset('assets/sounds/success.wav'),
      );
      expect(sounds.timeline, isTrue);
    });

    test('should compare by value so an unchanged view is not recreated', () {
      // Arrange
      final a = KinetoSounds.fromAssets(['s/click.wav']);
      final b = KinetoSounds.fromAssets(['s/click.wav']);
      final c = KinetoSounds.fromAssets(['s/pop.wav']);

      // Assert
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(a, isNot(c));
    });
  });
}
