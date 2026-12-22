import 'dart:async';

import 'package:synapse/src/backend/search_backend.dart';

NoteHit noteHit(
  String pageId,
  String title,
  List<(String, bool)> parts, {
  bool isPage = false,
}) => NoteHit(
  isPage: isPage,
  id: isPage ? pageId : 'block-of-$pageId',
  pageId: pageId,
  pageTitle: title,
  isJournal: false,
  snippet: [for (final (text, hit) in parts) SnippetPart(text: text, hit: hit)],
);

/// In-memory search: tests set what it answers and read what was asked.
class FakeSearch implements SearchBackend {
  var indexStatus = IndexStatus(
    indexedOps: 10,
    totalOps: 10,
    documents: BigInt.from(3),
    stemming: SearchStemming.none,
    ready: true,
  );
  var rebuilds = 0;

  /// Queries received by [search], with their options.
  final queries = <(String, NoteSearchOptions)>[];
  var results = <String, List<NoteHit>>{};

  /// Queries whose answer waits for [release].
  final held = <String, Completer<void>>{};
  Object? failure;
  QuickResults? quick;
  var mentions = <LinkHint>[];
  var mentionLoads = 0;
  final linked = <LinkHint>[];
  var stale = false;

  void hold(String query) => held[query] = Completer<void>();
  void release(String query) => held.remove(query)!.complete();

  @override
  Future<IndexStatus> syncStep() async => indexStatus;
  @override
  Future<IndexStatus> status() async => indexStatus;
  @override
  Future<void> rebuild() async => rebuilds++;

  @override
  Future<void> setStemming(SearchStemming stemming) async {
    indexStatus = IndexStatus(
      indexedOps: indexStatus.indexedOps,
      totalOps: indexStatus.totalOps,
      documents: indexStatus.documents,
      stemming: stemming,
      ready: true,
    );
  }

  @override
  Future<NoteSearchResults> search(
    String query,
    NoteSearchOptions options, {
    int limit = 50,
  }) async {
    queries.add((query, options));
    await held[query]?.future;
    if (failure != null) throw failure!;
    return NoteSearchResults(hits: results[query] ?? [], indexing: false);
  }

  @override
  Future<QuickResults?> quickSearch(
    String query, {
    int titles = 12,
    int blocks = 30,
  }) async {
    if (failure != null) throw failure!;
    return quick;
  }

  @override
  Future<LinkHints> unlinkedReferences(String pageId, {int limit = 100}) async {
    mentionLoads++;
    return LinkHints(hints: List.of(mentions), indexing: false);
  }

  @override
  Future<List<LinkHint>> linkSuggestions(String blockId) async => [];

  @override
  Future<bool> applyLink(LinkHint hint) async {
    linked.add(hint);
    mentions.remove(hint);
    return !stale;
  }
}
