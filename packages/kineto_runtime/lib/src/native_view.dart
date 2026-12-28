import 'package:flutter/widgets.dart';

import 'kineto_player.dart';
import 'kineto_sounds.dart';
import 'native_view_stub.dart'
    if (dart.library.io) 'native_view_io.dart'
    if (dart.library.js_interop) 'native_view_web.dart' as platform;

/// Plays a [KinetoPlayer] and delivers touch, mouse and stylus to it.
///
/// Takes all the space it is given and fits the artboard inside it, with the
/// document's background around it. Drawn by Metal on iOS, by Vulkan or OpenGL on
/// Android and on a `<canvas>` on web. Other platforms show a message.
///
/// The view does not own the player: dispose it yourself, after the view is gone.
final class KinetoPlayerView extends StatefulWidget {
  const KinetoPlayerView({
    super.key,
    required this.player,
    this.autoplay = true,
    this.onPointerEvent,
    this.onError,
    this.sounds,
  });

  final KinetoPlayer player;

  /// Whether this view moves the player on every frame.
  ///
  /// False freezes everything, state machines included, whatever
  /// [KinetoPlayer.play] says: use it to hold a frame, or to call
  /// [KinetoPlayer.advance] yourself. To start with only the timeline standing
  /// still, call [KinetoPlayer.pause] and leave this true.
  final bool autoplay;

  /// With the number of listeners a touch fired. Without [sounds], play what a
  /// touch fired from here, see [KinetoPlayer.takeFiredAudioEvents].
  final void Function(KinetoPointerEvent event, int fired)? onPointerEvent;

  /// Called when drawing or advancing starts to fail, and when the reason
  /// changes: show a still image instead, for example. The view also shows a
  /// message of its own.
  final void Function(KinetoRuntimeException error)? onError;

  /// The files to play for the document's sounds. Null plays nothing and leaves
  /// every firing to the app.
  final KinetoSounds? sounds;

  @override
  // Only picks the state class for this platform.
  State<KinetoPlayerView> createState() =>
      // ignore: no_logic_in_create_state
      platform.createKinetoPlayerViewState();
}
