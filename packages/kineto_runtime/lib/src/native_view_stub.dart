import 'package:flutter/widgets.dart';

import 'native_view.dart';

State<KinetoPlayerView> createKinetoPlayerViewState() =>
    _KinetoPlayerViewState();

final class _KinetoPlayerViewState extends State<KinetoPlayerView> {
  @override
  Widget build(BuildContext context) => const Center(
        child: Text(
          'Kineto does not run on this platform.',
          textAlign: TextAlign.center,
        ),
      );
}
