import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_web_plugins/flutter_web_plugins.dart';

import 'src/web_runtime_bridge.dart';

/// Registered by Flutter. Starts fetching the engine before the first player asks.
class KinetoRuntimeWebPlugin {
  static void registerWith(Registrar registrar) {
    unawaited(
      loadKinetoBridge().catchError(
        // The first player tries again, and reports it if it still fails.
        (Object error) => debugPrint('Kineto: $error'),
      ),
    );
  }
}
