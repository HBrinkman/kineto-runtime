import 'dart:typed_data';

import 'kineto_player.dart';

Future<void> loadKinetoBridge() async => _unsupported();

Future<Object> createWasmPlayer(Uint8List bytes) async => _unsupported();

Object? callWasm(
  Object player,
  String name, [
  List<Object?> args = const [],
  KinetoStatus failure = KinetoStatus.invalidArgument,
]) =>
    _unsupported();

Never _unsupported() =>
    throw UnsupportedError('The wasm bridge exists only on web.');
