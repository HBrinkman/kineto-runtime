import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'kineto_player.dart';
import 'kineto_player_native.dart';
import 'native_view.dart';

const String _viewType = 'kineto/runtime_player';

State<KinetoPlayerView> createKinetoPlayerViewState() =>
    _KinetoPlayerViewState();

final class _KinetoPlayerViewState extends State<KinetoPlayerView> {
  /// The reference this view's native side owns, taken once per native view.
  ///
  /// There is no safe moment to give it up from Dart: a platform view is torn
  /// down some time after its widget is gone, and it draws until then. So it
  /// travels with the creation params and the native view gives it up. If the
  /// widget dies before the view is ever created, the reference leaks, which
  /// costs one player. Freeing it here could race the creation in flight.
  late Map<String, Object?> _creationParams = _paramsFor(widget);

  static bool get _hasNativeView => Platform.isAndroid || Platform.isIOS;

  /// Where the native view reports its failures.
  MethodChannel? _reports;

  int? _activePointer;

  /// Where the active press started, in document space.
  Offset? _pressPoint;

  Map<String, Object?> _paramsFor(KinetoPlayerView view) => <String, Object?>{
        'handle': _hasNativeView
            ? (view.player as NativeKinetoPlayer).retainForView()
            : 0,
        'autoplay': view.autoplay,
        if (view.sounds != null) 'sounds': view.sounds!.toCreationParams(),
      };

  @override
  void didUpdateWidget(KinetoPlayerView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.player, widget.player) ||
        oldWidget.autoplay != widget.autoplay ||
        oldWidget.sounds != widget.sounds) {
      // A new key below makes a new native view, which needs its own reference.
      _creationParams = _paramsFor(widget);
      _abandonPress(oldWidget.player);
    }
  }

  @override
  void dispose() {
    _listenTo(null);
    _abandonPress(widget.player);
    super.dispose();
  }

  /// What the native view said before this is kept for us by Flutter.
  void _listenTo(int? viewId) {
    _reports?.setMethodCallHandler(null);
    _reports = viewId == null ? null : MethodChannel('$_viewType/$viewId');
    _reports?.setMethodCallHandler((call) async {
      if (call.method != 'error') return;
      final report = call.arguments as Map<Object?, Object?>;
      widget.onError?.call(
        KinetoRuntimeException(
          KinetoStatus.fromCode(report['status']! as int),
          report['message']! as String,
        ),
      );
    });
  }

  /// Runs [call]. Without [KinetoPlayerView.onError] a failure is thrown.
  void _reporting(void Function() call) {
    final onError = widget.onError;
    if (onError == null) return call();
    try {
      call();
    } on KinetoRuntimeException catch (error) {
      onError(error);
    }
  }

  void _deliver(KinetoPointerEvent kind, PointerEvent event) {
    final player = widget.player;
    if (player.isDisposed) return;
    final size = context.size;
    if (size == null || size.isEmpty) return;
    _reporting(() {
      final point = player.documentPoint(event.localPosition, size);
      if (kind == KinetoPointerEvent.down) _pressPoint = point;
      final fired = player.pointerEvent(kind, point.dx, point.dy);
      widget.onPointerEvent?.call(kind, fired);
    });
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
  /// Enter/Exit fire without a tap.
  void _hover(PointerHoverEvent event) {
    if (_activePointer != null) return;
    _moved(event);
  }

  void _moved(PointerEvent event) {
    final player = widget.player;
    final size = context.size;
    if (player.isDisposed || size == null || size.isEmpty) return;
    _reporting(() {
      final point = player.documentPoint(event.localPosition, size);
      player.pointerMoved(point.dx, point.dy);
    });
  }

  void _release(PointerEvent event) {
    if (event.pointer != _activePointer) return;
    _activePointer = null;
    // A cancelled touch is an up to the machine: leaving a pointer-down listener
    // latched would strand the state.
    _deliver(KinetoPointerEvent.up, event);
    // A lifted finger is no longer over anything: end the hover so an Enter
    // effect does not stick. A mouse released inside the view is still over
    // what it released on, and its hover events go on tracking it.
    final size = context.size;
    final insideView = size != null && size.contains(event.localPosition);
    if (event.kind != PointerDeviceKind.mouse || !insideView) {
      _deliver(KinetoPointerEvent.exit, event);
    }
  }

  /// The mouse left the view. During a drag the pointer stays captured, and
  /// [_release] ends the hover instead.
  void _leave(PointerExitEvent event) {
    if (_activePointer != null) return;
    _deliver(KinetoPointerEvent.exit, event);
  }

  @override
  Widget build(BuildContext context) {
    final Widget? view;
    final key = ValueKey<Object>(_creationParams);
    if (Platform.isAndroid) {
      view = AndroidView(
        key: key,
        viewType: _viewType,
        creationParams: _creationParams,
        creationParamsCodec: const StandardMessageCodec(),
        onPlatformViewCreated: _listenTo,
        gestureRecognizers: const <Factory<OneSequenceGestureRecognizer>>{},
      );
    } else if (Platform.isIOS) {
      view = UiKitView(
        key: key,
        viewType: _viewType,
        creationParams: _creationParams,
        creationParamsCodec: const StandardMessageCodec(),
        onPlatformViewCreated: _listenTo,
        gestureRecognizers: const <Factory<OneSequenceGestureRecognizer>>{},
      );
    } else {
      view = null;
    }
    if (view == null) {
      return const Center(
        child: Text(
          'Kineto playback needs Android, iOS or web. '
          'This platform can only evaluate.',
          textAlign: TextAlign.center,
        ),
      );
    }
    return MouseRegion(
      opaque: false,
      onExit: _leave,
      child: Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: _down,
        onPointerMove: _move,
        onPointerHover: _hover,
        onPointerUp: _release,
        onPointerCancel: _release,
        child: view,
      ),
    );
  }
}
