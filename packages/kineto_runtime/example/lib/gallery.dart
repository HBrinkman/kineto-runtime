import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:kineto_runtime/kineto_runtime.dart';

const _gallery = 'assets/gallery';

/// The files the documents name. A `.kvk` carries no audio: the app ships it.
final _sounds = KinetoSounds.fromAssets(const [
  'assets/sounds/pop.wav',
  'assets/sounds/click.wav',
  'assets/sounds/success.wav',
]);

/// One entry of `assets/gallery/gallery.json`, shared by every platform.
final class GalleryDocument {
  const GalleryDocument({
    required this.file,
    required this.title,
    required this.covers,
    required this.hint,
  });

  factory GalleryDocument.fromJson(Map<String, dynamic> json) =>
      GalleryDocument(
        file: json['file'] as String,
        title: json['title'] as String,
        covers: json['covers'] as String,
        hint: json['try'] as String,
      );

  final String file;
  final String title;
  final String covers;
  final String hint;
}

/// Plays every gallery document, with a control for each state machine input.
class GalleryPage extends StatefulWidget {
  const GalleryPage({super.key});

  @override
  State<GalleryPage> createState() => _GalleryPageState();
}

class _GalleryPageState extends State<GalleryPage> {
  List<GalleryDocument> _documents = const [];
  GalleryDocument? _current;
  KinetoPlayer? _player;
  List<(KinetoMachineInfo, List<KinetoInputInfo>)> _machines = const [];
  final Map<(String, String), Object> _values = {};
  final Map<String, String?> _states = {};
  final List<String> _log = [];
  bool _playing = true;
  String? _error;
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    unawaited(_loadCatalogue());
    // The runtime has no state callback, so the page asks for the state.
    _poll = Timer.periodic(
      const Duration(milliseconds: 100),
      (_) => _readStates(),
    );
  }

  @override
  void dispose() {
    _poll?.cancel();
    _player?.dispose();
    super.dispose();
  }

  Future<void> _loadCatalogue() async {
    try {
      final json = await rootBundle.loadString('$_gallery/gallery.json');
      final documents = [
        for (final entry in jsonDecode(json) as List<dynamic>)
          GalleryDocument.fromJson(entry as Map<String, dynamic>),
      ];
      if (!mounted) return;
      setState(() => _documents = documents);
      await _open(documents.first);
    } on Object catch (error) {
      if (mounted) setState(() => _error = '$error');
    }
  }

  Future<void> _open(GalleryDocument document) async {
    setState(() {
      _current = document;
      _error = null;
    });
    KinetoPlayer? loaded;
    try {
      loaded = await KinetoPlayer.loadAsset('$_gallery/${document.file}');
      final player = loaded;
      final machines = [
        for (final machine in player.stateMachines())
          (machine, player.inputs(machine.id)),
      ];
      // A later choice may have overtaken this load.
      if (!mounted || _current != document) {
        player.dispose();
        return;
      }
      final previous = _player;
      setState(() {
        _player = player;
        _machines = machines;
        _playing = true;
        _values.clear();
        _states.clear();
        _log.clear();
      });
      // After the frame that hands the new player to the view.
      WidgetsBinding.instance.addPostFrameCallback((_) => previous?.dispose());
    } on Object catch (error) {
      if (!identical(loaded, _player)) loaded?.dispose();
      if (mounted && _current == document) setState(() => _error = '$error');
    }
  }

  void _readStates() {
    final player = _player;
    if (player == null || player.isDisposed) return;
    for (final (machine, _) in _machines) {
      final state = player.getActiveState(machine.id);
      if (_states[machine.id] == state) continue;
      _states[machine.id] = state;
      _addLog('state $state');
    }
  }

  void _addLog(String line) {
    debugPrint('kineto_gallery $line');
    setState(() {
      _log.insert(0, line);
      if (_log.length > 30) _log.removeLast();
    });
  }

  void _write(void Function(KinetoPlayer player) write) {
    final player = _player;
    if (player == null) return;
    try {
      write(player);
      setState(() => _error = null);
    } on Object catch (error) {
      setState(() => _error = '$error');
    }
  }

  void _togglePlayback() => _write((player) {
        _playing ? player.pause() : player.play();
        _playing = !_playing;
      });

  @override
  Widget build(BuildContext context) {
    final current = _current;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Kineto runtime gallery'),
        actions: [
          IconButton(
            key: const Key('play-pause'),
            tooltip: _playing ? 'Pause' : 'Play',
            onPressed: _player == null ? null : _togglePlayback,
            icon: Icon(_playing ? Icons.pause : Icons.play_arrow),
          ),
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            SizedBox(
              height: 56,
              child: ListView(
                scrollDirection: Axis.horizontal,
                padding: const EdgeInsets.symmetric(horizontal: 12),
                children: [
                  for (final document in _documents)
                    Padding(
                      padding: const EdgeInsets.only(right: 8),
                      child: ChoiceChip(
                        key: Key(document.file),
                        label: Text(document.title),
                        selected: document == current,
                        onSelected: (_) => _open(document),
                      ),
                    ),
                ],
              ),
            ),
            Expanded(flex: 3, child: _stage()),
            Expanded(
              flex: 2,
              child: ListView(
                padding: const EdgeInsets.all(12),
                children: [
                  if (_error case final error?)
                    Text(
                      error,
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  if (current != null) ...[
                    Text(
                      current.covers,
                      style: Theme.of(context).textTheme.titleSmall,
                    ),
                    Text(current.hint),
                  ],
                  for (final (machine, inputs) in _machines)
                    for (final input in inputs) _control(machine, input),
                  const SizedBox(height: 8),
                  Text(
                    _log.join('\n'),
                    key: const Key('log'),
                    style: const TextStyle(fontFamily: 'monospace'),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _stage() {
    final player = _player;
    if (player == null) return const SizedBox.shrink();
    return Center(
      child: AspectRatio(
        aspectRatio: 4 / 3,
        child: KinetoPlayerView(
          player: player,
          sounds: _sounds,
          onPointerEvent: (event, fired) {
            if (fired > 0) _addLog('${event.name}: $fired listener(s)');
          },
        ),
      ),
    );
  }

  Widget _control(KinetoMachineInfo machine, KinetoInputInfo input) {
    final key = (machine.id, input.name);
    switch (input.kind) {
      case KinetoInputKind.bool:
        return SwitchListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(input.name),
          value: (_values[key] ?? input.defaultBool) as bool,
          onChanged: (value) => _write((player) {
            player.setBool(machine.id, input.name, value);
            _values[key] = value;
          }),
        );
      case KinetoInputKind.number:
        final value = (_values[key] ?? input.defaultNumber) as double;
        return Row(
          children: [
            SizedBox(width: 80, child: Text(input.name)),
            Expanded(
              child: Slider(
                // The gallery's numbers all run from -1 or 0 to 1.
                min: -1,
                value: value.clamp(-1, 1),
                onChanged: (value) => _write((player) {
                  player.setNumber(machine.id, input.name, value);
                  _values[key] = value;
                }),
              ),
            ),
            SizedBox(width: 48, child: Text(value.toStringAsFixed(2))),
          ],
        );
      case KinetoInputKind.trigger:
        return Align(
          alignment: Alignment.centerLeft,
          child: FilledButton(
            onPressed: () => _write(
              (player) => player.setTrigger(machine.id, input.name),
            ),
            child: Text(input.name),
          ),
        );
    }
  }
}
