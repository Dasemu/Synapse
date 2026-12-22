import '../rust/api/graph.dart';
import '../rust/api/search_service.dart';
import 'ai_backend.dart';
import 'calendar_backend.dart';
import 'history_backend.dart';
import 'importer_backend.dart';
import 'review_backend.dart';
import 'search_backend.dart';
import 'sync_backend.dart';

/// Optional features on top of the notes graph, each behind its own interface so the UI can
/// be tested with fakes. A null service hides its UI.
class GraphServices {
  GraphServices({
    this.history,
    this.sync,
    this.search,
    this.ai,
    this.calendar,
    this.importer,
    this.review,
  });

  factory GraphServices.ffi(SynapseGraph g) {
    // One index per graph (a single tantivy writer): every feature that searches shares it.
    Future<SearchService>? index;
    Future<SearchService> searchIndex() =>
        index ??= SearchService.open(graph: g);
    return GraphServices(
      history: openHistoryBackend(g),
      sync: openSyncBackend(g),
      search: openSearchBackend(g),
      ai: openAiBackend(g, searchIndex),
      calendar: openCalendarBackend(g),
      importer: openImporterBackend(g),
      review: openReviewBackend(g),
    );
  }

  HistoryBackend? history;
  SyncBackend? sync;
  SearchBackend? search;
  AiBackend? ai;
  CalendarBackend? calendar;
  ImporterBackend? importer;
  ReviewBackend? review;
}
