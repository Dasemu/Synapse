import '../rust/api/graph.dart';
import 'ai_backend.dart';
import 'calendar_backend.dart';
import 'editing_backend.dart';
import 'history_backend.dart';
import 'importer_backend.dart';
import 'review_backend.dart';
import 'search_backend.dart';
import 'sync_backend.dart';
import 'update_backend.dart';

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
    this.editing,
    this.updates,
  });

  factory GraphServices.ffi(SynapseGraph g) => GraphServices(
    history: openHistoryBackend(g),
    sync: openSyncBackend(g),
    search: openSearchBackend(g),
    ai: openAiBackend(g),
    calendar: openCalendarBackend(g),
    importer: openImporterBackend(g),
    review: openReviewBackend(g),
    editing: openEditingBackend(g),
  );

  HistoryBackend? history;
  SyncBackend? sync;
  SearchBackend? search;
  AiBackend? ai;
  CalendarBackend? calendar;
  ImporterBackend? importer;
  ReviewBackend? review;
  EditingBackend? editing;

  /// Updates of the app itself: not tied to the graph, so set by `main`.
  UpdateBackend? updates;
}
