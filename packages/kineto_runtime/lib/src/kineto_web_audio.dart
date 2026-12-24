// The browser half of `KinetoPlayerView(sounds:)` on Flutter web: one
// `HTMLAudioElement` per voice, the way iOS opens one `AVAudioPlayer` and
// Android one `MediaPlayer` per firing. An element starts loading the moment it
// is made, so a firing plays as soon as the browser has the file (the first
// firing of an uncached file a little late, every later one at once).
//
// Browsers block audio until the page has had a user gesture; a voice started
// before that stays silent (its `play()` promise rejects, which is swallowed).

import 'dart:async';
import 'dart:js_interop';
import 'dart:ui_web' as ui_web;

import 'package:web/web.dart' as web;

import 'kineto_audio_core.dart';
import 'kineto_sounds.dart';

/// Makes `HTMLAudioElement` voices and owns the blob URLs of in-memory sounds.
final class KinetoWebAudioFactory {
  final Map<KinetoBytesSound, String> _blobUrls = {};

  /// The URL a source plays from: a Flutter web asset's served URL, a file
  /// path taken as a URL (web has no file system), or a blob URL made once per
  /// bytes source.
  String urlFor(KinetoSoundSource source) => switch (source) {
        KinetoAssetSound(:final key) => ui_web.assetManager.getAssetUrl(key),
        KinetoFileSound(:final path) => path,
        final KinetoBytesSound bytes => _blobUrls.putIfAbsent(
            bytes,
            () => web.URL.createObjectURL(
              web.Blob(
                [bytes.bytes.toJS].toJS,
                web.BlobPropertyBag(type: _mimeFor(bytes.extension)),
              ),
            ),
          ),
      };

  KinetoAudioVoice? call(KinetoSoundSource source) {
    try {
      final element = web.HTMLAudioElement()
        ..preload = 'auto'
        ..src = urlFor(source);
      return _HtmlAudioVoice(element);
    } on Object {
      return null;
    }
  }

  /// Revokes every blob URL. Voices already playing from one keep playing.
  void dispose() {
    for (final url in _blobUrls.values) {
      web.URL.revokeObjectURL(url);
    }
    _blobUrls.clear();
  }
}

String _mimeFor(String extension) => switch (extension.toLowerCase()) {
      'wav' || 'wave' => 'audio/wav',
      'mp3' => 'audio/mpeg',
      'm4a' || 'aac' || 'mp4' => 'audio/mp4',
      'ogg' || 'oga' => 'audio/ogg',
      'opus' => 'audio/opus',
      'webm' => 'audio/webm',
      'flac' => 'audio/flac',
      _ => '',
    };

final class _HtmlAudioVoice implements KinetoAudioVoice {
  _HtmlAudioVoice(this._element);

  final web.HTMLAudioElement _element;
  bool _released = false;

  @override
  void play() {
    if (_released) return;
    // Rejected before a user gesture or when the file will not decode: a
    // machine must keep running, so the failure is not an error.
    unawaited(_element.play().toDart.then<void>((_) {}, onError: (_) {}));
  }

  @override
  void stop() {
    if (_released) return;
    _released = true;
    _element.pause();
    _element.removeAttribute('src');
    _element.load();
  }

  @override
  void setVolume(double volume) {
    if (_released) return;
    _element.volume = volume.clamp(0.0, 1.0).toDouble();
  }

  @override
  void seek(double positionSeconds) {
    if (_released) return;
    _element.currentTime = positionSeconds < 0 ? 0 : positionSeconds;
  }

  @override
  double? get currentPosition {
    // Before metadata the element cannot say; reporting 0 would read as a jump
    // and re-seek a voice that is only loading.
    if (_released || _element.readyState < 1) return null;
    return _element.currentTime;
  }

  @override
  bool get isFinished => _released || _element.ended || _element.error != null;
}
