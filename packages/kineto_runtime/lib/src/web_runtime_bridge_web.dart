import 'dart:async';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:web/web.dart' as web;

import 'kineto_player.dart';

const _bridgeName = '__kinetoRuntimeBridge';
const _script = 'assets/packages/kineto_runtime/web/kineto_runtime_bridge.js';

Future<void>? _loading;
int _attempts = 0;

/// Adds the script that loads the engine, and waits until it ran. Fails when the
/// browser cannot fetch it; the next call then tries again.
Future<void> loadKinetoBridge() {
  if (globalContext.has(_bridgeName)) return Future.value();
  return _loading ??= _addScript().whenComplete(() => _loading = null);
}

Future<void> _addScript() {
  final done = Completer<void>();
  final script = web.HTMLScriptElement()
    ..type = 'module'
    // A browser may remember that a module failed, by its address.
    ..src = _attempts == 0 ? _script : '$_script?retry=$_attempts';
  _attempts += 1;
  script.onload = (() {
    if (globalContext.has(_bridgeName)) {
      done.complete();
    } else {
      done.completeError(_engineUnavailable('$_script did not run'));
    }
  }).toJS;
  script.onerror = ((JSAny? _) {
    script.remove();
    done.completeError(_engineUnavailable('$_script could not be fetched'));
  }).toJS;
  web.document.head!.appendChild(script);
  return done.future;
}

KinetoRuntimeException _engineUnavailable(String reason) =>
    KinetoRuntimeException(
      KinetoStatus.unsupported,
      'The Kineto web engine is not available: $reason',
    );

Future<Object> createWasmPlayer(Uint8List bytes) async {
  await loadKinetoBridge();
  final bridge = globalContext.getProperty<JSObject>(_bridgeName.toJS);
  try {
    final player = await bridge
        .callMethod<JSPromise<JSObject>>('createPlayer'.toJS, bytes.toJS)
        .toDart;
    return player;
  } on Object catch (error) {
    // The engine names its own failures. Anything else is the engine missing.
    throw _statusOf(error) == null
        ? _engineUnavailable('$error')
        : _exception(error, KinetoStatus.loadFailed);
  }
}

/// Calls [name] on the wasm player and converts the answer to Dart: arrays to
/// lists, plain objects to maps, typed arrays to typed data, undefined to null.
Object? callWasm(
  Object player,
  String name, [
  List<Object?> args = const [],
  KinetoStatus failure = KinetoStatus.invalidArgument,
]) {
  try {
    return (player as JSObject).callMethodVarArgs<JSAny?>(
      name.toJS,
      [for (final arg in args) arg.jsify()],
    ).dartify();
  } on Object catch (error) {
    throw _exception(error, failure);
  }
}

KinetoRuntimeException _exception(Object error, KinetoStatus failure) {
  final name = _statusOf(error);
  final status = KinetoStatus.values.where((it) => it.name == name).firstOrNull;
  final message = _property(error, 'message') ?? '$error';
  return KinetoRuntimeException(status ?? failure, message);
}

/// The `status` of a `KinetoError` the engine threw, null for any other error.
String? _statusOf(Object error) => _property(error, 'status');

String? _property(Object error, String name) {
  final value = error as JSAny?;
  if (!value.isA<JSObject>()) return null;
  final property = (value as JSObject).getProperty<JSAny?>(name.toJS);
  return property.isA<JSString>() ? (property as JSString).toDart : null;
}
