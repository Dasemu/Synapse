import '../rust/api/graph.dart';
import '../rust/api/search_service.dart';

export '../rust/api/search_service.dart'
    show
        IndexStatus,
        LinkHint,
        LinkHints,
        NoteHit,
        NoteSearchOptions,
        NoteSearchResults,
        QuickResults,
        SearchJournals,
        SearchScope,
        SearchStemming,
        SnippetPart;

/// Full-text search and link suggestions (`synapse-search`). Null in [GraphServices] when unavailable.
abstract class SearchBackend {
  /// Indexes the next batch of pending changes.
  Future<IndexStatus> syncStep();
  Future<IndexStatus> status();

  /// Empties the index; [syncStep] fills it again.
  Future<void> rebuild();

  /// Changes the stemming language, which empties the index.
  Future<void> setStemming(SearchStemming stemming);

  Future<NoteSearchResults> search(
    String query,
    NoteSearchOptions options, {
    int limit = 50,
  });

  /// Null while the index is far behind the graph.
  Future<QuickResults?> quickSearch(
    String query, {
    int titles = 12,
    int blocks = 30,
  });

  Future<LinkHints> unlinkedReferences(String pageId, {int limit = 100});

  /// Unlinked page names in the text of one block.
  Future<List<LinkHint>> linkSuggestions(String blockId);

  /// Writes the link; false if the block changed and nothing was written.
  Future<bool> applyLink(LinkHint hint);
}

SearchBackend? openSearchBackend(SynapseGraph graph) => FfiSearchBackend(graph);

class FfiSearchBackend implements SearchBackend {
  FfiSearchBackend(this._graph);

  final SynapseGraph _graph;
  Future<SearchService>? _service;

  /// Opened on first use; a failure is not remembered, so the next call retries.
  Future<SearchService> get _open =>
      _service ??= SearchService.open(graph: _graph).onError<Object>((e, st) {
        _service = null;
        Error.throwWithStackTrace(e, st);
      });

  @override
  Future<IndexStatus> syncStep() async => (await _open).syncStep();

  @override
  Future<IndexStatus> status() async => (await _open).status();

  @override
  Future<void> rebuild() async => (await _open).rebuild();

  @override
  Future<void> setStemming(SearchStemming stemming) async =>
      (await _open).setStemming(stemming: stemming);

  @override
  Future<NoteSearchResults> search(
    String query,
    NoteSearchOptions options, {
    int limit = 50,
  }) async =>
      (await _open).search(query: query, options: options, limit: limit);

  @override
  Future<QuickResults?> quickSearch(
    String query, {
    int titles = 12,
    int blocks = 30,
  }) async =>
      (await _open).quickSearch(query: query, titles: titles, blocks: blocks);

  @override
  Future<LinkHints> unlinkedReferences(
    String pageId, {
    int limit = 100,
  }) async => (await _open).unlinkedReferences(pageId: pageId, limit: limit);

  @override
  Future<List<LinkHint>> linkSuggestions(String blockId) async =>
      (await _open).linkSuggestions(blockId: blockId);

  @override
  Future<bool> applyLink(LinkHint hint) async =>
      (await _open).applyLink(hint: hint);
}
