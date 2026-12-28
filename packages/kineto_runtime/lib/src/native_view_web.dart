import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';
import 'package:web/web.dart' as web;

import 'kineto_audio_core.dart';
import 'kineto_player.dart';
import 'kineto_player_web.dart';
import 'kineto_sounds.dart';
import 'kineto_web_audio.dart';
import 'kineto_web_codec.dart';
import 'native_view.dart';

State<KinetoPlayerView> createKinetoPlayerViewState() =>
    _KinetoPlayerViewState();

final class _KinetoPlayerViewState extends State<KinetoPlayerView>
    with SingleTickerProviderStateMixin {
  static int _nextCanvas = 0;

  final String _canvasId = 'kineto-runtime-canvas-${_nextCanvas++}';
  late final Ticker _ticker = createTicker(_tick);
  Duration? _lastElapsed;

  web.HTMLCanvasElement? _canvas;
  bool _attached = false;
  Size _logicalSize = Size.zero;
  ({int width, int height})? _backing;
  String? _error;

  int? _activePointer;

  /// Where the active press started, in document space.
  Offset? _pressPoint;

  _ViewAudio? _audio;

  @override
  void initState() {
    super.initState();
    _audio = _ViewAudio.create(widget.player, widget.sounds);
  }

  @override
  void didUpdateWidget(KinetoPlayerView oldWidget) {
    super.didUpdateWidget(oldWidget);
    final playerChanged = !identical(oldWidget.player, widget.player);
    if (playerChanged || oldWidget.sounds != widget.sounds) {
      _audio?.dispose();
      _audio = _ViewAudio.create(widget.player, widget.sounds);
    }
    if (playerChanged) {
      _abandonPress(oldWidget.player);
      _error = null;
      _renderNow();
    }
    _updateLoop();
  }

  @override
  void dispose() {
    _abandonPress(widget.player);
    _ticker.dispose();
    _audio?.dispose();
    _audio = null;
    super.dispose();
  }

  void _updateLoop() {
    final run = widget.autoplay && _attached && _error == null;
    if (run && !_ticker.isActive) {
      _lastElapsed = null;
      _ticker.start();
    } else if (!run && _ticker.isActive) {
      _ticker.stop();
      // A paused view is silent, like the native views.
      _audio?.timeline?.pauseAll();
    }
  }

  void _tick(Duration elapsed) {
    final previous = _lastElapsed ?? elapsed;
    _lastElapsed = elapsed;
    final delta = (elapsed - previous).inMicroseconds / 1e6;
    final player = widget.player;
    if (player.isDisposed) {
      // Nothing moves the soundtrack any more, so it must not play on.
      _audio?.timeline?.pauseAll();
      return;
    }
    try {
      final step = delta.clamp(0.0, 0.05).toDouble();
      player.advance(step);
      _audio?.afterAdvance(player);
      _render();
      if (_isSmokeTest) _reportProgress(step);
    } on Object catch (error) {
      _fail(error);
    }
  }

  void _fail(Object error) {
    if (!mounted) return;
    // The error text replaces the canvas; a new player makes a new one.
    _attached = false;
    _canvas = null;
    setState(() => _error = error.toString());
    // Later: this can run while widgets are being built, and the app may well
    // rebuild in answer.
    scheduleMicrotask(() {
      if (!mounted) return;
      widget.onError?.call(
        error is KinetoRuntimeException
            ? error
            : KinetoRuntimeException(KinetoStatus.renderFailed, '$error'),
      );
    });
    _updateLoop();
  }

  void _render() {
    final canvas = _canvas;
    if (canvas == null || !_attached) return;
    final backing = _backing;
    if (backing != null &&
        (canvas.width != backing.width || canvas.height != backing.height)) {
      // Resizing clears the canvas; the render below repaints it.
      canvas.width = backing.width;
      canvas.height = backing.height;
    }
    (widget.player as WebKinetoPlayer).renderToCanvasElement(canvas);
  }

  /// Renders outside the loop: a paused view after a resize or a touch.
  void _renderNow() {
    if (!_attached || widget.player.isDisposed) return;
    try {
      _render();
    } on Object catch (error) {
      _fail(error);
    }
  }

  void _onCanvasCreated(Object element) {
    final canvas = element as web.HTMLCanvasElement;
    canvas
      ..id = _canvasId
      ..style.width = '100%'
      ..style.height = '100%'
      ..style.display = 'block'
      // Pointer input goes to Flutter, which maps it like the native views.
      ..style.pointerEvents = 'none';
    _canvas = canvas;
    _waitForAttachment(canvas);
  }

  /// The element exists before it is in the document, and the wasm finds the
  /// canvas by id; so wait a frame at a time until it is attached.
  void _waitForAttachment(web.HTMLCanvasElement canvas, [int frames = 0]) {
    if (!mounted || !identical(canvas, _canvas)) return;
    if (canvas.isConnected) {
      _attached = true;
      _renderNow();
      _updateLoop();
      return;
    }
    if (frames > 120) {
      _fail(StateError('Kineto canvas was never attached to the page'));
      return;
    }
    SchedulerBinding.instance.scheduleFrameCallback(
      (_) => _waitForAttachment(canvas, frames + 1),
    );
    SchedulerBinding.instance.scheduleFrame();
  }

  void _resize(Size logical, double devicePixelRatio) {
    _logicalSize = logical;
    final backing = kinetoCanvasBackingSize(logical, devicePixelRatio);
    if (backing == _backing) return;
    _backing = backing;
    if (!_ticker.isActive) {
      SchedulerBinding.instance.addPostFrameCallback((_) => _renderNow());
    }
  }

  // Pointer input: the same rules as the iOS/Android view (native_view_io.dart).

  Offset? _documentPoint(PointerEvent event) {
    final player = widget.player;
    if (player.isDisposed || _logicalSize.isEmpty) return null;
    return player.documentPoint(event.localPosition, _logicalSize);
  }

  void _deliver(KinetoPointerEvent kind, PointerEvent event) {
    try {
      final point = _documentPoint(event);
      if (point == null) return;
      if (kind == KinetoPointerEvent.down) _pressPoint = point;
      final fired = widget.player.pointerEvent(kind, point.dx, point.dy);
      // A listener fires outside any tick: play its sound now.
      _audio?.pumpFired(widget.player);
      widget.onPointerEvent?.call(kind, fired);
      if (!_ticker.isActive) _renderNow();
    } on Object catch (error) {
      _fail(error);
    }
  }

  /// Ends a press on [player], which can outlive this view: without the up and
  /// the exit its machine would stay pressed. The host is not told, because
  /// its widget is being replaced or removed.
  void _abandonPress(KinetoPlayer player) {
    final point = _pressPoint;
    final pressed = _activePointer != null;
    _activePointer = null;
    _pressPoint = null;
    if (!pressed || point == null || player.isDisposed) return;
    try {
      player
        ..pointerEvent(KinetoPointerEvent.up, point.dx, point.dy)
        ..pointerEvent(KinetoPointerEvent.exit, point.dx, point.dy);
    } on KinetoRuntimeException catch (error) {
      debugPrint('Kineto could not end a press: $error');
    }
  }

  void _down(PointerDownEvent event) {
    if (_activePointer != null) return;
    _activePointer = event.pointer;
    _deliver(KinetoPointerEvent.down, event);
  }

  void _move(PointerMoveEvent event) {
    if (event.pointer != _activePointer) return;
    _moved(event);
  }

  /// A mouse or stylus over the view with nothing pressed: a move, so Pointer
  /// Enter/Exit fire without a click.
  void _hover(PointerHoverEvent event) {
    if (_activePointer != null) return;
    _moved(event);
  }

  void _moved(PointerEvent event) {
    try {
      final point = _documentPoint(event);
      if (point == null) return;
      widget.player.pointerMoved(point.dx, point.dy);
      _audio?.pumpFired(widget.player);
      if (!_ticker.isActive) _renderNow();
    } on Object catch (error) {
      _fail(error);
    }
  }

  void _release(PointerEvent event) {
    if (event.pointer != _activePointer) return;
    _activePointer = null;
    // A cancelled touch is an up to the machine, so no listener stays latched.
    _deliver(KinetoPointerEvent.up, event);
    // A lifted finger is over nothing any more; a mouse released inside the
    // view still is, and its hover events go on tracking it.
    final insideView = _logicalSize.contains(event.localPosition);
    if (event.kind != PointerDeviceKind.mouse || !insideView) {
      _deliver(KinetoPointerEvent.exit, event);
    }
  }

  /// The mouse left the view. During a drag [_release] ends the hover instead.
  void _leave(PointerExitEvent event) {
    if (_activePointer != null) return;
    _deliver(KinetoPointerEvent.exit, event);
  }

  @override
  Widget build(BuildContext context) {
    final devicePixelRatio = MediaQuery.maybeDevicePixelRatioOf(context) ??
        View.of(context).devicePixelRatio;
    return LayoutBuilder(
      builder: (context, constraints) {
        final size = kinetoWebViewSize(constraints);
        _resize(size, devicePixelRatio);
        final error = _error;
        return SizedBox.fromSize(
          size: size,
          child: MouseRegion(
            opaque: false,
            onExit: _leave,
            child: Listener(
              behavior: HitTestBehavior.opaque,
              onPointerDown: _down,
              onPointerMove: _move,
              onPointerHover: _hover,
              onPointerUp: _release,
              onPointerCancel: _release,
              child: error == null
                  ? HtmlElementView.fromTagName(
                      tagName: 'canvas',
                      onElementCreated: _onCanvasCreated,
                    )
                  : Center(
                      child: Text(
                        error,
                        textAlign: TextAlign.center,
                        textDirection: TextDirection.ltr,
                        style: const TextStyle(color: Color(0xFFB3261E)),
                      ),
                    ),
            ),
          ),
        );
      },
    );
  }
}

/// The view's sounds: a director for what fires and, unless turned off, the
/// timeline's soundtrack. While it exists the view is the one consumer of the
/// player's firings.
final class _ViewAudio {
  _ViewAudio._(this._factory, this.director, this.timeline);

  static _ViewAudio? create(KinetoPlayer player, KinetoSounds? sounds) {
    if (sounds == null || player.isDisposed) return null;
    // What fired before anything could be heard is not played late.
    player.takeFiredAudioEvents();
    final factory = KinetoWebAudioFactory();
    KinetoAudioDirector? director;
    try {
      director = KinetoAudioDirector(
        events: player.audioEvents(),
        sounds: sounds,
        factory: factory.call,
      )..onMiss =
          (id, reason) => debugPrint('Kineto: no sound for $id ($reason)');
    } on Object catch (error) {
      debugPrint('Kineto: sounds unavailable: $error');
    }
    final reported = <String>{};
    final timeline =
        sounds.timeline
            ? (KinetoTimelineAudio(sounds: sounds, factory: factory.call)
              ..onMissingFile = (clip) {
                if (reported.add(clip.trackId)) {
                  debugPrint(
                    'Kineto: no file for timeline audio ${clip.fileName}',
                  );
                }
              })
            : null;
    return _ViewAudio._(factory, director, timeline);
  }

  final KinetoWebAudioFactory _factory;
  final KinetoAudioDirector? director;
  final KinetoTimelineAudio? timeline;

  void afterAdvance(KinetoPlayer player) {
    pumpFired(player);
    timeline?.sync(player.activeAudioClips());
  }

  void pumpFired(KinetoPlayer player) {
    final director = this.director;
    if (director == null) return;
    director
      ..collectFinished()
      ..play(player.takeFiredAudioEvents());
  }

  void dispose() {
    director?.stopAll();
    timeline?.stopAll();
    _factory.dispose();
  }
}

/// Set by `runtimes/parity/run_flutter_web_smoke.mjs`, which reads the progress
/// from outside the app.
const _isSmokeTest = bool.fromEnvironment('kineto.smoke');

void _reportProgress(double step) {
  for (final (name, amount) in [
    ('__kinetoRuntimeAutoplayTicks', 1.0),
    ('__kinetoRuntimeCurrentTime', step),
  ]) {
    final total = globalContext.getProperty<JSNumber?>(name.toJS);
    globalContext.setProperty(
      name.toJS,
      ((total?.toDartDouble ?? 0) + amount).toJS,
    );
  }
}
