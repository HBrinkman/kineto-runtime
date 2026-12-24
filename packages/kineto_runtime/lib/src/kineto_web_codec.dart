// Pure-Dart half of the Flutter web runtime: which wasm export answers which
// player method, how its answers decode, and how big the canvas is. Kept free of
// `dart:js_interop` so host tests pin every rule without a browser.

import 'dart:math' as math;
import 'dart:ui' show Offset, Size;

import 'package:flutter/rendering.dart' show BoxConstraints;

import 'kineto_player_base.dart';

/// The `KinetoWasmPlayer` method names that can answer each player capability,
/// in preference order.
///
/// The web pkg is rebuilt separately from this package, so a capability is
/// feature-detected by name rather than assumed: an older pkg simply lacks the
/// export and the player says so. Names follow `engine/kineto_engine/src/wasm.rs`
/// (camelCase of the C ABI in `src/ffi/c.rs`).
const Map<String, List<String>> kinetoWasmMethods = {
  'pointerMoved': ['pointerMoved'],
  'activeAudioClips': ['activeAudioClips'],
  'audioEvents': ['audioEvents'],
  'takeFiredAudioEvents': ['takeFiredAudioEvents'],
  'documentPoint': ['documentPoint'],
  'backgroundColor': ['backgroundColor'],
  'overrideScalar': ['overrideScalar'],
  'play': ['play'],
  'pause': ['pause'],
  'selectAnimation': ['selectAnimation'],
  'stateMachines': ['stateMachines'],
  'inputs': ['machineInputs', 'inputs'],
  'clips': ['animations', 'clips'],
  'audioAssets': ['audioAssets'],
  'renderToCanvasElement': ['renderToCanvasElement'],
};

/// The first export in [kinetoWasmMethods] for [capability] that [has] reports,
/// or null when the loaded wasm offers none.
String? resolveKinetoWasmMethod(
  String capability,
  bool Function(String name) has,
) {
  for (final name in kinetoWasmMethods[capability] ?? const <String>[]) {
    if (has(name)) return name;
  }
  return null;
}

/// What a capability the loaded wasm does not export throws.
UnsupportedError kinetoWebUnsupported(String capability) => UnsupportedError(
      'KinetoPlayer.$capability is not available on Flutter web: the packaged '
      'wasm (packages/kineto_runtime/web/pkg) exports none of '
      '${(kinetoWasmMethods[capability] ?? [capability]).join(', ')}. '
      'Rebuild the pkg from engine/kineto_engine to get it.',
    );

// The wasm answers either with arrays of plain objects (what `wasm.rs` builds
// with `Reflect::set`) or, for exports that mirror the C ABI one to one, with
// its newline/tab records. Both decode to the same values; anything else
// decodes to nothing rather than half a value.

List<KinetoAudioEvent> decodeWasmAudioEvents(Object? raw) => [
      for (final row in _rows(raw, 3, const ['id', 'name', 'sourceName']))
        if (_string(row[0]) case final id? when id.isNotEmpty)
          KinetoAudioEvent(
            id: id,
            name: _string(row[1]) ?? '',
            sourceName: switch (_string(row[2])) {
              final name? when name.isNotEmpty => name,
              _ => null,
            },
          ),
    ];

List<KinetoActiveAudioClip> decodeWasmActiveAudioClips(Object? raw) => [
      for (final row in _rows(
        raw,
        5,
        const ['trackId', 'assetId', 'fileName', 'sourcePosition', 'volume'],
      ))
        if ((_string(row[0]), _double(row[3]), _double(row[4]))
            case (final trackId?, final position?, final volume?))
          KinetoActiveAudioClip(
            trackId: trackId,
            assetId: _string(row[1]) ?? '',
            fileName: _string(row[2]) ?? '',
            sourcePosition: position,
            volume: volume,
          ),
    ];

List<KinetoMachineInfo> decodeWasmStateMachines(Object? raw) => [
      for (final row in _rows(raw, 2, const ['id', 'name']))
        if (_string(row[0]) case final id?)
          KinetoMachineInfo(id: id, name: _string(row[1]) ?? ''),
    ];

List<KinetoInputInfo> decodeWasmInputs(Object? raw) => [
      for (final row in _rows(
        raw,
        5,
        const ['id', 'name', 'kind', 'defaultBool', 'defaultNumber'],
      ))
        // A kind this build does not know is skipped, as on native: driving an
        // input by the wrong rule is worse than not offering it.
        if ((_string(row[0]), decodeWasmInputKind(row[2]))
            case (final id?, final kind?))
          KinetoInputInfo(
            id: id,
            name: _string(row[1]) ?? '',
            kind: kind,
            defaultBool: _bool(row[3]),
            defaultNumber: _double(row[4]) ?? 0,
          ),
    ];

/// An input kind as the C ABI's index (`0`, `"1"`) or by name (`"number"`).
KinetoInputKind? decodeWasmInputKind(Object? raw) {
  if (raw is String) {
    for (final kind in KinetoInputKind.values) {
      if (kind.name == raw.toLowerCase()) return kind;
    }
  }
  final index = raw is num ? raw.toInt() : int.tryParse('$raw');
  if (index == null || index < 0 || index >= KinetoInputKind.values.length) {
    return null;
  }
  return KinetoInputKind.values[index];
}

List<KinetoClipInfo> decodeWasmClips(Object? raw) => [
      for (final row in _rows(raw, 3, const ['id', 'name', 'duration']))
        if (_string(row[0]) case final id?)
          KinetoClipInfo(
            id: id,
            name: _string(row[1]) ?? '',
            duration: _double(row[2]) ?? 0,
          ),
    ];

List<KinetoAudioAssetInfo> decodeWasmAudioAssets(Object? raw) => [
      for (final row in _rows(raw, 3, const ['assetId|id', 'fileName', 'duration']))
        if (_string(row[0]) case final id?)
          KinetoAudioAssetInfo(
            id: id,
            fileName: _string(row[1]) ?? '',
            duration: _double(row[2]) ?? 0,
          ),
    ];

/// Fired event ids: an array, or the C ABI's newline-joined string.
List<String> decodeWasmStrings(Object? raw) => switch (raw) {
      final String joined =>
        joined.split('\n').where((id) => id.isNotEmpty).toList(),
      final List<Object?> list => [
          for (final item in list)
            if (_string(item) case final id? when id.isNotEmpty) id,
        ],
      _ => const [],
    };

/// `[r, g, b, a]` 0-255, all zero (transparent) when malformed.
List<int> decodeWasmRgba(Object? raw) {
  if (raw is List && raw.length >= 4) {
    final channels = [
      for (final value in raw.take(4))
        if (value is num) value.toInt().clamp(0, 255),
    ];
    if (channels.length == 4) return channels;
  }
  return const [0, 0, 0, 0];
}

/// `[x, y]` from `documentPoint`.
Offset decodeWasmPoint(Object? raw) {
  if (raw is List && raw.length >= 2) {
    final x = raw[0];
    final y = raw[1];
    if (x is num && y is num) return Offset(x.toDouble(), y.toDouble());
  }
  throw const KinetoRuntimeException(
    KinetoStatus.invalidArgument,
    'documentPoint returned no point',
  );
}

List<List<Object?>> _rows(Object? raw, int fields, List<String> keys) {
  if (raw is String) return parseKinetoRecords(raw, fields);
  if (raw is! List) return const [];
  return [
    for (final item in raw)
      if (item is Map) [for (final key in keys) _field(item, key)],
  ];
}

/// [key] may list alternatives, `assetId|id`: the first one present wins.
Object? _field(Map<Object?, Object?> item, String key) {
  for (final name in key.split('|')) {
    if (item[name] case final value?) return value;
  }
  return null;
}

String? _string(Object? value) => switch (value) {
      null => null,
      final String text => text,
      final num number => '$number',
      _ => null,
    };

double? _double(Object? value) => switch (value) {
      final num number => number.toDouble(),
      final String text => double.tryParse(text),
      _ => null,
    };

bool _bool(Object? value) => switch (value) {
      final bool flag => flag,
      final num number => number != 0,
      final String text => text == '1' || text == 'true',
      _ => false,
    };

/// The logical size a web view takes: all it is given, like a native platform
/// view. An unbounded axis falls back to an HTML canvas's default 300 × 150.
Size kinetoWebViewSize(BoxConstraints constraints) {
  final width = constraints.hasBoundedWidth
      ? constraints.maxWidth
      : math.max(constraints.minWidth, 300.0);
  final height = constraints.hasBoundedHeight
      ? constraints.maxHeight
      : math.max(constraints.minHeight, 150.0);
  return Size(width, height);
}

/// The canvas's backing store for a view of [logical] size on a display with
/// [devicePixelRatio]: one canvas pixel per device pixel, at least 1 × 1.
///
/// The wasm fits the artboard inside whatever the canvas measures (contain,
/// with the background filling the letterbox), so sizing the backing store is
/// all the fitting the host does.
({int width, int height}) kinetoCanvasBackingSize(
  Size logical,
  double devicePixelRatio,
) {
  final ratio =
      devicePixelRatio.isFinite && devicePixelRatio > 0 ? devicePixelRatio : 1.0;
  int side(double value) =>
      value.isFinite ? math.max(1, (value * ratio).round()) : 1;
  return (width: side(logical.width), height: side(logical.height));
}
