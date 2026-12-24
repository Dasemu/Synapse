import 'dart:async';

import 'package:flutter/widgets.dart';

import '../backend/ai_backend.dart';
import '../backend/graph_backend.dart';
import '../widgets/pickers.dart' show errorText;
import 'app_service.dart';

/// The two providers: answers come from [chat], semantic search from [embeddings].
enum AiRole {
  chat('chat'),
  embeddings('embed');

  const AiRole(this.id);
  final String id;

  String pref(String name) => 'ai.$id.$name';
  String get secret => 'ai.$id.key';
}

/// Provider ids understood by the core, with their names.
const aiProviders = {
  'anthropic': 'Anthropic',
  'openai': 'OpenAI',
  'gemini': 'Google Gemini',
  'openai_compatible': 'OpenAI-compatible (Ollama, LM Studio…)',
};

/// The question being answered; it outlives the view so switching tabs keeps it.
class AiAnswer {
  AiAnswer(this.question, this.op);
  final String question;
  final int op;
  final text = StringBuffer();

  /// The final event; null while the answer streams in.
  AiAskEvent? result;
  String? error;

  bool get running => result == null && error == null;
}

/// AI providers and graph features: state and background work behind the UI.
class AiController extends AppService {
  AiController(super.app);

  AiBackend? get backend => app.backend.services.ai;

  int _op = 0;
  int newOp() => ++_op;

  String? providerKind(AiRole role) => app.pref(role.pref('kind')) as String?;
  String providerModel(AiRole role) =>
      app.pref(role.pref('model')) as String? ?? '';
  String providerUrl(AiRole role) =>
      app.pref(role.pref('baseUrl')) as String? ?? '';

  bool get configured => providerKind(AiRole.chat) != null;
  bool get canIndex => providerKind(AiRole.embeddings) != null;

  Future<bool> hasKey(AiRole role) async =>
      await app.secrets.read(role.secret) != null;

  // ------------------------------------------------------------ providers

  Future<void>? _applied;

  /// Why the saved providers could not be set up.
  String? configError;

  /// Hands the saved providers and their keys to the core (once). Nothing is sent.
  Future<void> ensureConfigured() => _applied ??= _apply();

  Future<void> _apply() async {
    configError = null;
    try {
      await backend!.configure(
        chat: await _provider(AiRole.chat),
        embeddings: await _provider(AiRole.embeddings),
      );
    } catch (e) {
      configError = errorText(e);
      _applied = null; // e.g. a locked keystore: try again next time
    }
  }

  Future<AiProvider?> _provider(AiRole role) async {
    final kind = providerKind(role);
    if (kind == null) return null;
    return AiProvider(
      kind: kind,
      baseUrl: providerUrl(role),
      model: providerModel(role),
      key: await app.secrets.read(role.secret),
    );
  }

  /// Saves a provider (null [kind] removes it). An empty [key] keeps the stored one, unless
  /// the provider or endpoint changes: a key is never sent anywhere it was not typed for.
  Future<void> save(
    AiRole role, {
    required String? kind,
    String baseUrl = '',
    String model = '',
    String key = '',
  }) async {
    stopIndexing();
    final moved =
        kind != providerKind(role) || baseUrl.trim() != providerUrl(role);
    if (key.trim().isNotEmpty) {
      await app.secrets.write(role.secret, key.trim());
    } else if (moved || kind == null) {
      await app.secrets.delete(role.secret);
    }
    app.setPref(role.pref('kind'), kind);
    app.setPref(role.pref('baseUrl'), kind == null ? null : baseUrl.trim());
    app.setPref(role.pref('model'), kind == null ? null : model.trim());
    if (role == AiRole.embeddings) {
      status = null;
      indexError = null;
      if (kind == null) app.setPref('ai.autoIndex', null);
    }
    _applied = null;
    await ensureConfigured();
    notifyListeners();
  }

  /// Runs a call against the configured providers, preferring the configuration error.
  Future<T> call<T>(Future<T> Function(AiBackend ai) action) async {
    await ensureConfigured();
    try {
      return await action(backend!);
    } catch (e) {
      throw configError ?? e;
    }
  }

  /// Writes pending edits to the graph, so the model sees what is on screen.
  Future<void> flushEdits() async {
    FocusManager.instance.primaryFocus?.unfocus();
    await Future<void>.microtask(() {});
    await app.queue.idle;
  }

  // ------------------------------------------------------------ asking

  AiAnswer? answer;
  StreamSubscription<AiAskEvent>? _asking;

  Future<void> ask(String question) async {
    stopAnswer();
    final a = answer = AiAnswer(question, newOp());
    notifyListeners();
    try {
      await flushEdits();
      await ensureConfigured();
    } catch (e) {
      a.error = errorText(e);
    }
    if (answer != a || !a.running) return;
    _asking = backend!
        .ask(a.op, question)
        .listen(
          (e) {
            a.text.write(e.delta);
            if (e.done) {
              a.result = e;
              if (e.error != null) a.error = configError ?? e.error;
            }
            notifyListeners();
          },
          onError: (Object e) {
            a.error = errorText(e);
            notifyListeners();
          },
          onDone: () {
            if (a.running) {
              a.error = 'The answer stopped unexpectedly';
              notifyListeners();
            }
          },
        );
  }

  /// Cancels the running answer, keeping what already arrived.
  void stopAnswer() {
    final a = answer;
    if (a == null || !a.running) return;
    backend?.cancel(a.op);
    _asking?.cancel();
    _asking = null;
    a.error = 'Stopped';
    notifyListeners();
  }

  /// Appends the answer to today's journal, under the question.
  Future<void> saveToJournal(String heading, String body) async {
    final graph = app.backend;
    await app.queue.run(() async {
      final journal = await graph.journal(graph.today());
      final parent = await graph.insertBlock(
        journal.page.id,
        const Place(kind: PlaceKind.lastChildOf),
        heading,
      );
      await graph.insertBlock(
        journal.page.id,
        Place(kind: PlaceKind.lastChildOf, anchor: parent.id),
        body,
      );
    });
    app.reload();
  }

  // ------------------------------------------------------------ index

  AiIndexStatus? status;
  bool indexing = false;
  String? indexError;
  int? _indexOp;
  bool _stop = false;
  Timer? _autoIndex;
  bool _started = false;

  /// Embeds notes in the background as they change (opt-in: their text leaves the device).
  bool get autoIndex => app.pref('ai.autoIndex') == true;

  void setAutoIndex(bool on) {
    app.setPref('ai.autoIndex', on ? true : null);
    if (on) {
      indexNow();
    } else {
      _autoIndex?.cancel();
      stopIndexing();
    }
    notifyListeners();
  }

  Future<void> refreshStatus() async {
    if (!canIndex || indexing) return;
    try {
      status = await call((ai) => ai.indexStatus());
      indexError = null;
    } catch (e) {
      indexError = errorText(e);
    }
    notifyListeners();
  }

  /// Whether the search view can offer semantic results.
  Future<bool> semanticAvailable() async {
    if (backend == null || !canIndex) return false;
    try {
      return await call((ai) => ai.hasVectors());
    } catch (_) {
      return false; // the reason is shown in the AI settings
    }
  }

  /// Opt-in: each search query is sent to the embeddings provider.
  bool get semanticSearch => app.pref('ai.semanticSearch') == true;
  set semanticSearch(bool on) =>
      app.setPref('ai.semanticSearch', on ? true : null);

  /// Embeds every pending note, batch by batch, until done or stopped.
  Future<void> indexNow() async {
    if (indexing || !canIndex) return;
    indexing = true;
    _stop = false;
    indexError = null;
    notifyListeners();
    try {
      await app.queue.idle;
      status = await call((ai) => ai.indexStatus());
      notifyListeners();
      while (!_stop) {
        final op = _indexOp = newOp();
        final stored = await call((ai) => ai.indexBatch(op));
        if (stored == 0 || _stop) break;
        final s = status!;
        status = AiIndexStatus(
          model: s.model,
          pages: s.pages,
          blocks: s.blocks + stored,
          pending: s.pending > stored ? s.pending - stored : 0,
        );
        notifyListeners();
      }
      status = await call((ai) => ai.indexStatus());
    } catch (e) {
      if (!_stop) indexError = errorText(e);
    } finally {
      indexing = false;
      _indexOp = null;
      notifyListeners();
    }
  }

  void stopIndexing() {
    _stop = true;
    final op = _indexOp;
    if (op != null) backend?.cancel(op);
  }

  void _notesChanged() {
    if (!autoIndex) return;
    _autoIndex?.cancel();
    _autoIndex = Timer(const Duration(minutes: 1), indexNow);
  }

  @override
  void start() {
    if (backend == null || _started) return;
    _started = true;
    app.queue.revision.addListener(_notesChanged);
    _notesChanged();
  }

  // ------------------------------------------------------- weekly review

  /// Monday of the last complete week, `YYYY-MM-DD`.
  String get lastWeek {
    final today = DateTime.parse(app.backend.today());
    final monday = DateTime(
      today.year,
      today.month,
      today.day - (today.weekday - 1) - 7,
    );
    return monday.toIso8601String().substring(0, 10);
  }

  bool get weeklyReminder => app.pref('ai.weeklyReminder') == true;
  void setWeeklyReminder(bool on) {
    app.setPref('ai.weeklyReminder', on ? true : null);
    notifyListeners();
  }

  /// Whether to suggest consolidating last week.
  bool get weekDue =>
      backend != null &&
      configured &&
      weeklyReminder &&
      app.pref('ai.weekHandled') != lastWeek;

  void weekHandled() {
    app.setPref('ai.weekHandled', lastWeek);
    notifyListeners();
  }

  @override
  void dispose() {
    if (_started) app.queue.revision.removeListener(_notesChanged);
    _autoIndex?.cancel();
    stopIndexing();
    stopAnswer();
    super.dispose();
  }
}
