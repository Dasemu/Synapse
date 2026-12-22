import 'dart:async';

import '../backend/search_backend.dart';
import 'app_service.dart';

/// Full-text, semantic search and link suggestions: state and background work behind the UI.
class NoteSearchController extends AppService {
  NoteSearchController(super.app);

  SearchBackend? get backend => app.backend.services.search;

  /// Last known state of the index.
  IndexStatus? status;

  /// Why indexing last failed.
  Object? error;

  /// Filters of the search view, kept while the app runs.
  var options = const NoteSearchOptions(
    scope: SearchScope.all,
    journals: SearchJournals.any,
  );

  /// Writes closer together than this are indexed in one go.
  static const _settle = Duration(seconds: 1);

  Timer? _timer;
  Future<void>? _running;
  bool _again = false;
  bool _started = false;
  bool _disposed = false;

  @override
  void start() {
    if (backend == null) return;
    _started = true;
    app.queue.revision.addListener(_written);
    pump().ignore();
  }

  @override
  void onResume() {
    if (_started) pump().ignore();
  }

  void _written() {
    _timer?.cancel();
    _timer = Timer(_settle, () => pump().ignore());
  }

  /// Indexes everything pending, one batch at a time so that other calls get in between.
  Future<void> pump() {
    _again = true;
    return _running ??= _pump().whenComplete(() => _running = null);
  }

  Future<void> _pump() async {
    final b = backend;
    if (b == null) return;
    try {
      while (_again && !_disposed) {
        _again = false;
        var s = await b.syncStep();
        while (!_disposed) {
          _set(s);
          if (s.ready) break;
          await Future<void>.delayed(const Duration(milliseconds: 10));
          s = await b.syncStep();
        }
      }
    } catch (e) {
      error = e;
      if (!_disposed) notifyListeners();
    }
  }

  void _set(IndexStatus s) {
    if (status == s && error == null) return;
    status = s;
    error = null;
    notifyListeners();
  }

  Future<void> rebuild() async {
    final b = backend;
    if (b == null) return;
    await b.rebuild();
    await pump();
  }

  Future<void> setStemming(SearchStemming stemming) async {
    final b = backend;
    if (b == null) return;
    await b.setStemming(stemming);
    await pump();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    if (_started) app.queue.revision.removeListener(_written);
    super.dispose();
  }
}
