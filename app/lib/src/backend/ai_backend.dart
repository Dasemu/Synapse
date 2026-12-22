import '../rust/api/ai.dart';
import '../rust/api/graph.dart';
import '../rust/api/search_service.dart';
import 'search_backend.dart';

export '../rust/api/ai.dart' hide AiService;

/// AI providers and graph features (`synapse-ai`). Null in [GraphServices] when unavailable.
///
/// Calls taking `op` go to the network and can be stopped with [cancel]. Nothing is written
/// to the graph except by the `apply*` / `insert*` methods.
abstract class AiBackend {
  Future<void> configure({AiProvider? chat, AiProvider? embeddings});
  void cancel(int op);
  Future<String> testChat(int op);
  Future<int> testEmbeddings(int op);
  Stream<AiAskEvent> ask(int op, String question);
  Future<AiText> summarize(int op, String from, String to);
  Future<AiSuggestions> suggest(int op, String pageId);
  Future<void> applyLink(String pageId, String? blockId, String target);
  Future<AiTasks> extractTasks(int op, String blockId);
  Future<void> insertTasks(String blockId, List<AiTask> tasks);
  Future<AiConsolidation> consolidate(int op, String weekStart);
  Future<String> applyProposal(AiProposal proposal);
  Future<AiRewrite> rewrite(int op, String blockId, String instruction);
  Future<void> applyRewrite(String blockId, String original, String text);
  Future<AiIndexStatus> indexStatus();
  Future<int> indexBatch(int op);

  /// Whether notes are embedded with the configured model.
  Future<bool> hasVectors();

  /// Full-text and semantic results; sends [query] to the embeddings provider.
  Future<NoteSearchResults> semanticSearch(
    int op,
    String query,
    NoteSearchOptions options, {
    int limit = 100,
  });

  /// Pages close in meaning to an indexed block. Nothing is sent.
  Future<List<AiLink>> relatedPages(String blockId);
}

class FfiAiBackend implements AiBackend {
  FfiAiBackend(this._graph) : _ai = AiService.open(graph: _graph);
  final SynapseGraph _graph;
  final AiService _ai;
  Future<SearchService>? _service;

  /// The shared search index, opened on first use; a failure is retried next time.
  Future<SearchService> _search() =>
      _service ??= SearchService.open(graph: _graph).onError<Object>((e, st) {
        _service = null;
        Error.throwWithStackTrace(e, st);
      });

  @override
  Future<void> configure({AiProvider? chat, AiProvider? embeddings}) =>
      _ai.configure(chat: chat, embeddings: embeddings);
  @override
  void cancel(int op) => _ai.cancel(op: op);
  @override
  Future<String> testChat(int op) => _ai.testChat(op: op);
  @override
  Future<int> testEmbeddings(int op) => _ai.testEmbeddings(op: op);
  @override
  Stream<AiAskEvent> ask(int op, String question) async* {
    yield* _ai.ask(search: await _search(), op: op, question: question);
  }

  @override
  Future<AiText> summarize(int op, String from, String to) =>
      _ai.summarize(op: op, from: from, to: to);
  @override
  Future<AiSuggestions> suggest(int op, String pageId) =>
      _ai.suggest(op: op, pageId: pageId);
  @override
  Future<void> applyLink(String pageId, String? blockId, String target) =>
      _ai.applyLink(pageId: pageId, blockId: blockId, target: target);
  @override
  Future<AiTasks> extractTasks(int op, String blockId) =>
      _ai.extractTasks(op: op, blockId: blockId);
  @override
  Future<void> insertTasks(String blockId, List<AiTask> tasks) =>
      _ai.insertTasks(blockId: blockId, tasks: tasks);
  @override
  Future<AiConsolidation> consolidate(int op, String weekStart) =>
      _ai.consolidate(op: op, weekStart: weekStart);
  @override
  Future<String> applyProposal(AiProposal proposal) =>
      _ai.applyProposal(proposal: proposal);
  @override
  Future<AiRewrite> rewrite(int op, String blockId, String instruction) =>
      _ai.rewrite(op: op, blockId: blockId, instruction: instruction);
  @override
  Future<void> applyRewrite(String blockId, String original, String text) =>
      _ai.applyRewrite(blockId: blockId, original: original, text: text);
  @override
  Future<AiIndexStatus> indexStatus() async =>
      _ai.indexStatus(search: await _search());
  @override
  Future<int> indexBatch(int op) async =>
      _ai.indexBatch(search: await _search(), op: op);
  @override
  Future<bool> hasVectors() async => _ai.hasVectors(search: await _search());
  @override
  Future<NoteSearchResults> semanticSearch(
    int op,
    String query,
    NoteSearchOptions options, {
    int limit = 100,
  }) async => _ai.semanticSearch(
    search: await _search(),
    op: op,
    query: query,
    options: options,
    limit: limit,
  );
  @override
  Future<List<AiLink>> relatedPages(String blockId) async =>
      _ai.relatedPagesForBlock(search: await _search(), blockId: blockId);
}

AiBackend? openAiBackend(SynapseGraph graph) => FfiAiBackend(graph);
