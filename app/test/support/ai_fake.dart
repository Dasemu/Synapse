import 'dart:async';

import 'package:synapse/src/backend/ai_backend.dart';
import 'package:synapse/src/backend/search_backend.dart';

final tokens = AiTokens(input: BigInt.from(9), output: BigInt.from(4));

/// Records every call that would reach a provider or write to the graph.
class FakeAi implements AiBackend {
  final calls = <String>[];
  AiProvider? chat;
  AiProvider? embeddings;
  StreamController<AiAskEvent>? stream;
  final cancelled = <int>[];
  int pending = 3;

  /// Holds model calls open until completed.
  Completer<void>? gate;

  @override
  Future<void> configure({AiProvider? chat, AiProvider? embeddings}) async {
    this.chat = chat;
    this.embeddings = embeddings;
  }

  @override
  void cancel(int op) => cancelled.add(op);

  @override
  Future<String> testChat(int op) async {
    calls.add('testChat');
    return 'OK';
  }

  @override
  Future<int> testEmbeddings(int op) async => 768;

  @override
  Stream<AiAskEvent> ask(int op, String question) {
    calls.add('ask $question');
    return (stream = StreamController<AiAskEvent>()).stream;
  }

  void emit(
    String delta, {
    bool done = false,
    String? error,
    List<AiCitation> citations = const [],
  }) => stream!.add(
    AiAskEvent(
      delta: delta,
      done: done,
      cancelled: false,
      error: error,
      citations: citations,
      contextNotes: citations.length,
      tokens: tokens,
    ),
  );

  @override
  Future<AiText> summarize(int op, String from, String to) async {
    calls.add('summarize $from $to');
    return AiText(text: 'A quiet week.', tokens: tokens);
  }

  @override
  Future<AiSuggestions> suggest(int op, String pageId) async {
    calls.add('suggest');
    return AiSuggestions(
      links: const [AiLink(target: 'Lisbon', reason: 'City', exists: false)],
      tags: const [AiTag(tag: 'travel', reason: 'A trip')],
      tokens: tokens,
    );
  }

  @override
  Future<void> applyLink(String pageId, String? blockId, String target) async =>
      calls.add('applyLink $target');

  @override
  Future<AiTasks> extractTasks(int op, String blockId) async {
    calls.add('extractTasks');
    await gate?.future;
    return AiTasks(
      tasks: const [
        AiTask(text: 'Book flights', due: '2026-12-30'),
        AiTask(text: 'Pack'),
      ],
      tokens: tokens,
    );
  }

  @override
  Future<void> insertTasks(String blockId, List<AiTask> tasks) async =>
      calls.add('insertTasks ${tasks.map((t) => t.text).join(',')}');

  @override
  Future<AiConsolidation> consolidate(int op, String weekStart) async {
    calls.add('consolidate $weekStart');
    return AiConsolidation(
      proposal: const AiProposal(
        title: 'Week notes',
        blocks: ['An insight'],
        tags: [],
        sources: [],
      ),
      tokens: tokens,
    );
  }

  @override
  Future<String> applyProposal(AiProposal proposal) async {
    calls.add('applyProposal ${proposal.title}');
    return 'created';
  }

  @override
  Future<AiRewrite> rewrite(int op, String blockId, String instruction) async {
    calls.add('rewrite $instruction');
    return AiRewrite(original: 'teh', text: 'the', tokens: tokens);
  }

  @override
  Future<void> applyRewrite(
    String blockId,
    String original,
    String text,
  ) async => calls.add('applyRewrite $text');

  @override
  Future<AiIndexStatus> indexStatus() async => AiIndexStatus(
    model: 'openai_compatible/m',
    pages: 0,
    blocks: 3 - pending,
    pending: pending,
  );

  @override
  Future<int> indexBatch(int op) async {
    calls.add('indexBatch');
    final n = pending > 2 ? 2 : pending;
    pending -= n;
    return n;
  }

  @override
  Future<bool> hasVectors() async => pending == 0;

  /// Fails the next semantic searches with this.
  String? searchError;

  @override
  Future<NoteSearchResults> semanticSearch(
    int op,
    String query,
    NoteSearchOptions options, {
    int limit = 100,
  }) async {
    calls.add('semantic $query');
    if (searchError != null) throw Exception(searchError);
    return const NoteSearchResults(hits: [], indexing: false);
  }

  @override
  Future<List<AiLink>> relatedPages(String blockId) async => const [
    AiLink(target: 'Lisbon', reason: '80 % similar', exists: true),
  ];
}
