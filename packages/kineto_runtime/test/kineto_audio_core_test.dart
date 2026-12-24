import 'package:flutter_test/flutter_test.dart';
import 'package:kineto_runtime/kineto_runtime.dart';
import 'package:kineto_runtime/src/kineto_audio_core.dart';

final class _FakeVoice implements KinetoAudioVoice {
  _FakeVoice(this.source);

  final KinetoSoundSource source;
  int plays = 0;
  bool stopped = false;
  double? volume;
  final List<double> seeks = [];

  @override
  double? currentPosition;

  @override
  bool isFinished = false;

  @override
  void play() => plays += 1;

  @override
  void stop() => stopped = true;

  @override
  void setVolume(double volume) => this.volume = volume;

  @override
  void seek(double positionSeconds) {
    seeks.add(positionSeconds);
    currentPosition = positionSeconds;
  }
}

void main() {
  const click = KinetoSoundSource.asset('sounds/click.wav');
  const named = KinetoSoundSource.asset('sounds/success.wav');
  const byFile = KinetoSoundSource.asset('sounds/pop.wav');
  const events = [
    KinetoAudioEvent(id: 'e-click', name: 'Click', sourceName: 'click.wav'),
    KinetoAudioEvent(id: 'e-success', name: 'Success'),
    KinetoAudioEvent(id: 'e-pop', name: 'Pop', sourceName: 'pop.wav'),
    KinetoAudioEvent(id: 'e-none', name: 'Silent'),
  ];
  const sounds = KinetoSounds(
    byEventId: {'e-click': click},
    byName: {'Success': named},
    bySourceName: {'pop.wav': byFile, 'music.mp3': click},
  );

  late List<_FakeVoice> made;
  _FakeVoice? factory(KinetoSoundSource source) {
    final voice = _FakeVoice(source);
    made.add(voice);
    return voice;
  }

  setUp(() => made = []);

  group('KinetoAudioDirector', () {
    test('should resolve by id, then name, then source file', () {
      // Arrange
      final director = KinetoAudioDirector(
        events: events,
        sounds: sounds,
        factory: factory,
      );

      // Act
      final played = director.play(['e-click', 'e-success', 'e-pop']);

      // Assert
      expect(played, 3);
      expect(made.map((v) => v.source), [click, named, byFile]);
      expect(made.every((v) => v.plays == 1), isTrue);
    });

    test('should play the same sound twice as two voices', () {
      // Arrange
      final director = KinetoAudioDirector(
        events: events,
        sounds: sounds,
        factory: factory,
      );

      // Act
      director.play(['e-click', 'e-click']);

      // Assert
      expect(made, hasLength(2));
      expect(director.activeVoiceCount, 2);
    });

    test('should report misses without throwing', () {
      // Arrange
      final misses = <(String, String)>[];
      final director = KinetoAudioDirector(
        events: events,
        sounds: sounds,
        factory: (_) => null,
      )..onMiss = (id, reason) => misses.add((id, reason));

      // Act
      final played = director.play(['ghost', 'e-none', 'e-click']);

      // Assert
      expect(played, 0);
      expect(misses, [
        ('ghost', 'unknown event'),
        ('e-none', 'no file'),
        ('e-click', 'unplayable'),
      ]);
    });

    test('should release finished voices and stop the rest', () {
      // Arrange
      final director = KinetoAudioDirector(
        events: events,
        sounds: sounds,
        factory: factory,
      )..play(['e-click', 'e-pop']);
      made.first.isFinished = true;

      // Act
      director.collectFinished();

      // Assert
      expect(director.activeVoiceCount, 1);
      expect(made.first.stopped, isTrue);

      // Act
      director.stopAll();

      // Assert
      expect(director.activeVoiceCount, 0);
      expect(made.last.stopped, isTrue);
    });
  });

  group('KinetoTimelineAudio', () {
    KinetoActiveAudioClip clip(double position, {String track = 't1'}) =>
        KinetoActiveAudioClip(
          trackId: track,
          assetId: 'asset-1',
          fileName: 'music.mp3',
          sourcePosition: position,
          volume: 0.8,
        );

    test('should start a clip at its position and volume', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory);

      // Act
      timeline.sync([clip(1.5)]);

      // Assert
      expect(timeline.activeTrackIds, {'t1'});
      expect(made.single.source, click);
      expect(made.single.seeks, [1.5]);
      expect(made.single.volume, 0.8);
      expect(made.single.plays, 1);
    });

    test('should leave drift alone and re-seek a jump', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0)]);
      final voice = made.single;
      voice.currentPosition = 0.3;

      // Act
      timeline.sync([clip(0.5)]);

      // Assert
      expect(voice.seeks, [0]);

      // Act: the playhead looped back
      voice.currentPosition = 4;
      timeline.sync([clip(0.1)]);

      // Assert
      expect(voice.seeks, [0, 0.1]);
      expect(voice.plays, 2);
      expect(made, hasLength(1));
    });

    test('should restart a loop shorter than the drift tolerance', () {
      // Arrange: a 0.5 s sound that has played to its end
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0)])
        ..sync([clip(0.48)]);
      final voice = made.single;
      voice.currentPosition = 0.5;

      // Act: the timeline wrapped
      timeline.sync([clip(0.01)]);

      // Assert
      expect(voice.seeks, [0, 0.01]);
      expect(voice.plays, 2);
    });

    test('should let a timeline that plays in reverse sound on', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0.5)]);

      // Act: one frame back at a time
      timeline
        ..sync([clip(0.45)])
        ..sync([clip(0.4)]);

      // Assert
      expect(made.single.seeks, [0.5]);
    });

    test('should not seek a voice that cannot say where it is', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0)]);
      made.single.currentPosition = null;

      // Act
      timeline.sync([clip(3)]);

      // Assert
      expect(made.single.seeks, [0]);
    });

    test('should stop a clip that disappeared', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0), clip(0, track: 't2')]);

      // Act
      timeline.sync([clip(0.1, track: 't2')]);

      // Assert
      expect(timeline.activeTrackIds, {'t2'});
      expect(made.first.stopped, isTrue);
      expect(made.last.stopped, isFalse);
    });

    test('should keep a stop until re-enabled, and pause without that', () {
      // Arrange
      final timeline = KinetoTimelineAudio(sounds: sounds, factory: factory)
        ..sync([clip(0)]);

      // Act
      timeline.pauseAll();
      timeline.sync([clip(0.2)]);

      // Assert: a pause resumes on the next sync
      expect(made, hasLength(2));

      // Act
      timeline.stopAll();
      timeline.sync([clip(0.3)]);

      // Assert
      expect(made, hasLength(2));
      expect(timeline.activeTrackIds, isEmpty);
    });

    test('should report a clip with no file', () {
      // Arrange
      final missing = <String>[];
      final timeline = KinetoTimelineAudio(
        sounds: const KinetoSounds(),
        factory: factory,
      )..onMissingFile = (clip) => missing.add(clip.fileName);

      // Act
      timeline.sync([clip(0)]);

      // Assert
      expect(missing, ['music.mp3']);
      expect(made, isEmpty);
    });
  });
}
