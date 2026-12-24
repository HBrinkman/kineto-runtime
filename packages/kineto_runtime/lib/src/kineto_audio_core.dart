// Plays a document's sounds where no native audio director exists: Flutter web.
//
// The rules are the ones `KinetoAudio.kt` (Android) and `KinetoAudio.swift`
// (iOS) keep, so a `KinetoPlayerView(sounds:)` sounds the same everywhere. Pure
// Dart: the browser's audio sits behind [KinetoAudioVoice], so host tests can
// pin every rule with fakes.

import 'kineto_player_base.dart';
import 'kineto_sounds.dart';

/// One playing sound.
abstract interface class KinetoAudioVoice {
  void play();

  /// Stops and releases. A stopped voice is never played again.
  void stop();

  /// Linear gain, 0..1.
  void setVolume(double volume);

  /// Moves playback to [positionSeconds] into the file.
  void seek(double positionSeconds);

  /// Where playback has got to, or null while that is unknown (still loading).
  double? get currentPosition;

  /// Whether it played to the end, or failed to load.
  bool get isFinished;
}

/// A voice for a source, or null when it cannot be opened.
typedef KinetoAudioVoiceFactory = KinetoAudioVoice? Function(
  KinetoSoundSource source,
);

/// The file [event] means: by id, then the author's name, then the file it was
/// authored against.
KinetoSoundSource? kinetoSoundForEvent(
  KinetoSounds sounds,
  KinetoAudioEvent event,
) =>
    sounds.byEventId[event.id] ??
    sounds.byName[event.name] ??
    switch (event.sourceName) {
      final name? => sounds.bySourceName[name],
      null => null,
    };

/// A timeline clip's file: by asset id, otherwise by its file name, exactly as
/// the native libraries resolve a clip.
KinetoSoundSource? kinetoSoundForClip(
  KinetoSounds sounds,
  KinetoActiveAudioClip clip,
) =>
    kinetoSoundForEvent(
      sounds,
      KinetoAudioEvent(
        id: clip.assetId,
        name: clip.fileName,
        sourceName: clip.fileName,
      ),
    );

/// Plays the sounds a machine fires.
///
/// * One firing is one sound; the same sound twice is two overlapping voices.
/// * A sound with no file is silent and reported through [onMiss], never an
///   error: the machine keeps running.
/// * [stopAll] silences what this director started and nothing else.
final class KinetoAudioDirector {
  KinetoAudioDirector({
    required List<KinetoAudioEvent> events,
    required this.sounds,
    required KinetoAudioVoiceFactory factory,
  })  : _catalogue = {for (final event in events) event.id: event},
        _factory = factory;

  final KinetoSounds sounds;
  final Map<String, KinetoAudioEvent> _catalogue;
  final KinetoAudioVoiceFactory _factory;
  final List<KinetoAudioVoice> _playing = [];

  /// Why a firing made no sound: diagnostics, not an error path.
  void Function(String eventId, String reason)? onMiss;

  int get activeVoiceCount => _playing.length;

  /// Plays [eventIds] in order. Returns how many started.
  int play(List<String> eventIds) {
    var played = 0;
    for (final id in eventIds) {
      final event = _catalogue[id];
      if (event == null) {
        onMiss?.call(id, 'unknown event');
        continue;
      }
      final source = kinetoSoundForEvent(sounds, event);
      if (source == null) {
        onMiss?.call(id, 'no file');
        continue;
      }
      final voice = _factory(source);
      if (voice == null) {
        onMiss?.call(id, 'unplayable');
        continue;
      }
      _playing.add(voice);
      voice.play();
      played += 1;
    }
    return played;
  }

  /// Releases finished voices so a long session does not pile them up.
  void collectFinished() {
    _playing.removeWhere((voice) {
      if (!voice.isFinished) return false;
      voice.stop();
      return true;
    });
  }

  void stopAll() {
    final voices = List.of(_playing);
    _playing.clear();
    for (final voice in voices) {
      voice.stop();
    }
  }
}

/// Keeps the timeline's soundtrack in step with the playhead: start what
/// appeared, stop what disappeared, re-seek what jumped.
final class KinetoTimelineAudio {
  KinetoTimelineAudio({
    required this.sounds,
    required KinetoAudioVoiceFactory factory,
  }) : _factory = factory;

  final KinetoSounds sounds;
  final KinetoAudioVoiceFactory _factory;
  final Map<String, KinetoAudioVoice> _voices = {};

  /// Where each clip was on the last [sync].
  final Map<String, double> _positions = {};

  /// How far back a clip must move to count as a jump: more than one frame
  /// of a timeline playing in reverse, less than any loop worth hearing.
  static const _rewind = 0.1;

  /// How far a voice may drift before it is seeked back. Catches a jump (a
  /// loop, a scrub), not clock drift: re-seeking on drift clicks forever.
  double driftTolerance = 0.75;

  /// [stopAll] clears it so a stop sticks.
  bool isEnabled = true;

  void Function(KinetoActiveAudioClip clip)? onMissingFile;

  Set<String> get activeTrackIds => _voices.keys.toSet();

  /// Converges onto [clips], the runtime's answer for this frame.
  void sync(List<KinetoActiveAudioClip> clips) {
    if (!isEnabled) {
      _silence();
      return;
    }
    final wanted = {for (final clip in clips) clip.trackId};
    for (final trackId in _voices.keys.toList()) {
      if (!wanted.contains(trackId)) _voices.remove(trackId)?.stop();
    }
    for (final clip in clips) {
      final voice = _voices[clip.trackId];
      final previous = _positions[clip.trackId];
      _positions[clip.trackId] = clip.sourcePosition;
      if (voice != null) {
        voice.setVolume(clip.volume);
        final position = voice.currentPosition;
        // A loop shorter than the tolerance never drifts past it, so the
        // clip's own step back counts as a jump too.
        final rewound =
            previous != null && clip.sourcePosition < previous - _rewind;
        if (position != null &&
            (rewound ||
                (position - clip.sourcePosition).abs() > driftTolerance)) {
          voice.seek(clip.sourcePosition);
          voice.play();
        }
        continue;
      }
      final source = kinetoSoundForClip(sounds, clip);
      final made = source == null ? null : _factory(source);
      if (made == null) {
        onMissingFile?.call(clip);
        continue;
      }
      made
        ..setVolume(clip.volume)
        ..seek(clip.sourcePosition)
        ..play();
      _voices[clip.trackId] = made;
    }
  }

  /// Stops every clip and keeps it stopped until [isEnabled] is set again.
  void stopAll() {
    isEnabled = false;
    _silence();
  }

  /// Stops every clip without touching [isEnabled]: pause, or the view going.
  void pauseAll() => _silence();

  void _silence() {
    final voices = _voices.values.toList();
    _voices.clear();
    for (final voice in voices) {
      voice.stop();
    }
  }
}
