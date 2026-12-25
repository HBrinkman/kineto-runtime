/// Splits the runtime's newline/tab record format, dropping any row without the
/// expected field count: a malformed row is a bug to notice elsewhere, not
/// something to half-render.
List<List<String>> parseKinetoRecords(String joined, int fields) => [
      for (final line in joined.split('\n'))
        if (line.isNotEmpty)
          if (_splitFields(line, fields) case final parts?) parts,
    ];

List<String>? _splitFields(String line, int fields) {
  final parts = line.split('\t');
  if (parts.length < fields) return null;
  // The last field keeps any further tabs, matching the Swift and Kotlin parsers.
  return [...parts.take(fields - 1), parts.skip(fields - 1).join('\t')];
}
