import 'package:flutter/foundation.dart';

/// Where a sound's file comes from.
///
/// A `.kvk` carries no audio bytes: it names the sounds a machine can fire and
/// the files its timeline clips were authored against, and the app ships the
/// files. A source says which file the app ships for one of those names.
@immutable
sealed class KinetoSoundSource {
  const KinetoSoundSource();

  /// A Flutter asset, by the key it is declared under in `pubspec.yaml`
  /// (`assets/sounds/click.wav`).
  const factory KinetoSoundSource.asset(String key) = KinetoAssetSound;

  /// A file on the device.
  const factory KinetoSoundSource.file(String path) = KinetoFileSound;

  /// Audio bytes held in memory. [extension] (`wav`, `mp3`) helps the
  /// platform decoder; the bytes are written to a cache file once.
  const factory KinetoSoundSource.bytes(
    Uint8List bytes, {
    String extension,
  }) = KinetoBytesSound;

  Map<String, Object?> _encode();
}

/// A Flutter asset. See [KinetoSoundSource.asset].
final class KinetoAssetSound extends KinetoSoundSource {
  const KinetoAssetSound(this.key);

  final String key;

  @override
  Map<String, Object?> _encode() => {'kind': 'asset', 'value': key};

  @override
  bool operator ==(Object other) =>
      other is KinetoAssetSound && other.key == key;

  @override
  int get hashCode => Object.hash('asset', key);
}

/// A file on the device. See [KinetoSoundSource.file].
final class KinetoFileSound extends KinetoSoundSource {
  const KinetoFileSound(this.path);

  final String path;

  @override
  Map<String, Object?> _encode() => {'kind': 'file', 'value': path};

  @override
  bool operator ==(Object other) =>
      other is KinetoFileSound && other.path == path;

  @override
  int get hashCode => Object.hash('file', path);
}

/// Audio bytes. See [KinetoSoundSource.bytes].
final class KinetoBytesSound extends KinetoSoundSource {
  const KinetoBytesSound(this.bytes, {this.extension = ''});

  final Uint8List bytes;
  final String extension;

  @override
  Map<String, Object?> _encode() =>
      {'kind': 'bytes', 'value': bytes, 'extension': extension};

  @override
  bool operator ==(Object other) =>
      other is KinetoBytesSound &&
      other.extension == extension &&
      identical(other.bytes, bytes);

  @override
  int get hashCode => Object.hash('bytes', identityHashCode(bytes), extension);
}

/// What a [KinetoPlayerView] with sounds does to the app's iOS audio session.
enum KinetoIosAudioSession {
  /// Leaves it as the app set it. Out of the box iOS then follows the ring
  /// switch: sounds are silent when the phone is.
  unchanged,

  /// Sets the category to `playback` and activates it: sounds are heard whatever
  /// the ring switch says, and other apps' music stops.
  playback,
}

/// The sounds a [KinetoPlayerView] plays, and which file each one means.
///
/// Played by the platform's own audio director — `KinetoAudioDirector` and
/// `KinetoTimelineAudio` on iOS and Android, their Dart port over
/// `HTMLAudioElement` on web — driven from the same frame loop
/// that renders, so a firing is heard on the frame its transition starts. A
/// touch's firing is heard on the next frame.
///
/// The `.kvk` gives three handles onto a sound: its id, the name the author
/// gave it, and the file it was authored against. Resolution tries them in
/// that order. Timeline clips resolve by their audio asset id ([byEventId])
/// or their file name ([bySourceName]).
///
/// While a view plays sounds it is the one consumer of the player's firings:
/// [KinetoPlayer.takeFiredAudioEvents] then returns what the view has not yet
/// played, usually nothing.
///
/// On web an asset plays from its served URL, a [KinetoSoundSource.file] path
/// is taken as a URL, and bytes play from a blob URL. Browsers stay silent
/// until the page has had a user gesture.
@immutable
final class KinetoSounds {
  const KinetoSounds({
    this.byEventId = const {},
    this.byName = const {},
    this.bySourceName = const {},
    this.timeline = true,
    this.iosAudioSession = KinetoIosAudioSession.unchanged,
  });

  /// Binds each file in [assets] by its file name (`click.wav`) and by that
  /// name without its extension (`click`), the way the iOS reference app
  /// matches files. [assets] are Flutter asset keys.
  factory KinetoSounds.fromAssets(
    Iterable<String> assets, {
    bool timeline = true,
    KinetoIosAudioSession iosAudioSession = KinetoIosAudioSession.unchanged,
  }) {
    final bySourceName = <String, KinetoSoundSource>{};
    final byName = <String, KinetoSoundSource>{};
    for (final key in assets) {
      final file = key.split('/').last;
      final source = KinetoSoundSource.asset(key);
      bySourceName[file] = source;
      final dot = file.lastIndexOf('.');
      final stem = dot > 0 ? file.substring(0, dot) : file;
      byName.putIfAbsent(stem, () => source);
    }
    return KinetoSounds(
      byName: byName,
      bySourceName: bySourceName,
      timeline: timeline,
      iosAudioSession: iosAudioSession,
    );
  }

  /// By audio event id, or by timeline audio asset id. The exact form.
  final Map<String, KinetoSoundSource> byEventId;

  /// By the name the author gave the sound (`ClickSound`).
  final Map<String, KinetoSoundSource> byName;

  /// By the file the sound or clip was authored against (`click.wav`).
  final Map<String, KinetoSoundSource> bySourceName;

  /// Whether the timeline's soundtrack plays too: the selected clip's and
  /// every clip an active state plays.
  final bool timeline;

  /// What showing the view does to the audio session the whole app shares, on
  /// iOS. Nothing, unless you ask.
  final KinetoIosAudioSession iosAudioSession;

  /// What crosses the platform channel to the native view.
  Map<String, Object?> toCreationParams() => {
        'byEventId': _encodeAll(byEventId),
        'byName': _encodeAll(byName),
        'bySourceName': _encodeAll(bySourceName),
        'timeline': timeline,
        'iosAudioSession': iosAudioSession.name,
      };

  static Map<String, Object?> _encodeAll(
    Map<String, KinetoSoundSource> bindings,
  ) =>
      {
        for (final entry in bindings.entries) entry.key: entry.value._encode(),
      };

  @override
  bool operator ==(Object other) =>
      other is KinetoSounds &&
      other.timeline == timeline &&
      other.iosAudioSession == iosAudioSession &&
      mapEquals(other.byEventId, byEventId) &&
      mapEquals(other.byName, byName) &&
      mapEquals(other.bySourceName, bySourceName);

  @override
  int get hashCode => Object.hash(
        timeline,
        iosAudioSession,
        Object.hashAllUnordered(byEventId.entries.map(_entryHash)),
        Object.hashAllUnordered(byName.entries.map(_entryHash)),
        Object.hashAllUnordered(bySourceName.entries.map(_entryHash)),
      );

  static int _entryHash(MapEntry<String, KinetoSoundSource> entry) =>
      Object.hash(entry.key, entry.value);
}
