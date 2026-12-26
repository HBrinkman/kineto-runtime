import 'dart:typed_data';

import 'kineto_player.dart';

// A platform with neither `dart:ffi` nor the browser.

Future<KinetoPlayer> loadAsset(String assetKey) async => _unsupported();

Future<KinetoPlayer> loadBytesAsync(Uint8List bytes) async => _unsupported();

KinetoPlayer loadBytes(Uint8List bytes) => _unsupported();

Never _unsupported() => throw const KinetoRuntimeException(
      KinetoStatus.unsupported,
      'Kineto does not run on this platform.',
    );
