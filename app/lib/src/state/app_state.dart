import 'dart:ui' show PlatformDispatcher;

import 'package:flutter/foundation.dart' show mapEquals;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show HardwareKeyboard;

import '../backend/graph_backend.dart';
import '../graph/network_canvas.dart';
import '../platform/secret_store.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';
import 'ai_controller.dart';
import 'app_service.dart';
import 'calendar_controller.dart';
import 'capture_controller.dart';
import 'history_controller.dart';
import 'importer_controller.dart';
import 'keymap.dart';
import 'modules.dart';
import 'review_controller.dart';
import 'server_update_controller.dart';
import 'search_controller.dart';
import 'settings.dart';
import 'sync_controller.dart';
import 'undo_controller.dart';
import 'update_controller.dart';
import 'write_queue.dart';

sealed class AppRoute {
  const AppRoute();
}

class JournalsRoute extends AppRoute {
  const JournalsRoute();
}

class TimelineRoute extends AppRoute {
  const TimelineRoute();
}

class AllPagesRoute extends AppRoute {
  const AllPagesRoute();
}

class SettingsRoute extends AppRoute {
  const SettingsRoute();
}

/// Full search results.
class SearchRoute extends AppRoute {
  const SearchRoute({this.query = ''});
  final String query;
}

/// Questions answered by the AI from the user's notes.
class AskRoute extends AppRoute {
  const AskRoute();
}

/// Flashcards due and notes worth revisiting.
class ReviewRoute extends AppRoute {
  const ReviewRoute();
}

/// Manage the vocabulary: types (with their emoji) and tags.
class TagsTypesRoute extends AppRoute {
  const TagsTypesRoute();
}

/// A view contributed by a module (rendered from the UI tree the module returns).
class ModuleRoute extends AppRoute {
  const ModuleRoute(this.moduleId, this.viewId, {this.title = 'Module'});
  final String moduleId;
  final String viewId;

  /// The view's title when it was opened (shown in the tab).
  final String title;

  @override
  bool operator ==(Object other) =>
      other is ModuleRoute &&
      other.moduleId == moduleId &&
      other.viewId == viewId;

  @override
  int get hashCode => Object.hash(moduleId, viewId);
}

enum GraphMode {
  network('Network', Icons.hub_outlined),
  brain('Synapses', Icons.bolt_outlined),
  clusters('Clusters', Icons.bubble_chart_outlined),
  tree('Tree', Icons.account_tree_outlined),
  timeline('Timeline', Icons.timeline_rounded);

  const GraphMode(this.label, this.icon);
  final String label;
  final IconData icon;
}

/// The graph view in a given mode, optionally focused on a page.
class GraphRoute extends AppRoute {
  const GraphRoute(this.mode, {this.focusId});
  final GraphMode mode;
  final String? focusId;
}

/// A tag (a name, not a page): the pages carrying it, listed or through their type.
class TagRoute extends AppRoute {
  const TagRoute(this.name);
  final String name;

  @override
  bool operator ==(Object other) =>
      other is TagRoute && other.name.toLowerCase() == name.toLowerCase();

  @override
  int get hashCode => name.toLowerCase().hashCode;
}

/// A page, by id or (for links that may not exist yet) by title.
class PageTarget extends AppRoute {
  const PageTarget({this.id, this.title}) : assert(id != null || title != null);
  final String? id;
  final String? title;
}

/// One browser-like tab: its current route plus its own back/forward history.
class AppTab {
  AppTab(this.route, {this.label});

  AppRoute route;
  final back = <AppRoute>[];
  final forward = <AppRoute>[];

  /// Title of a page route (the route only has an id); set once the page is shown.
  String? label;

  /// Type of the page shown (for its emoji next to [title]); set with [label].
  String? pageType;

  /// Stable identity for widget keys (reordering, closing).
  final int uid = _nextUid++;
  static int _nextUid = 0;

  String get title => switch (route) {
    JournalsRoute() => 'Journals',
    TimelineRoute() => 'Timeline',
    AllPagesRoute() => 'All pages',
    SettingsRoute() => 'Settings',
    TagsTypesRoute() => 'Tags & types',
    SearchRoute() => 'Search',
    AskRoute() => 'Ask',
    ReviewRoute() => 'Review',
    ModuleRoute(:final title) => title,
    TagRoute(:final name) => '#$name',
    GraphRoute() => 'Graph',
    PageTarget(:final title) => label ?? title ?? 'Page',
  };

  IconData get icon => switch (route) {
    JournalsRoute() => Icons.calendar_today_outlined,
    TimelineRoute() => Icons.timeline_rounded,
    AllPagesRoute() => Icons.description_outlined,
    SettingsRoute() => Icons.settings_outlined,
    TagsTypesRoute() => Icons.style_outlined,
    SearchRoute() => Icons.search_rounded,
    AskRoute() => Icons.auto_awesome_outlined,
    ReviewRoute() => Icons.school_outlined,
    ModuleRoute() => Icons.extension_outlined,
    TagRoute() => Icons.sell_outlined,
    GraphRoute() => Icons.hub_outlined,
    PageTarget() => Icons.article_outlined,
  };
}

/// True while Ctrl (Cmd on macOS) is held: a click then opens in a new tab.
bool get newTabModifierHeld =>
    HardwareKeyboard.instance.isControlPressed ||
    HardwareKeyboard.instance.isMetaPressed;

Map<String, dynamic>? routeToJson(AppRoute r, {String? label}) => switch (r) {
  JournalsRoute() => {'t': 'journals'},
  TimelineRoute() => {'t': 'timeline'},
  AllPagesRoute() => {'t': 'all'},
  SettingsRoute() => {'t': 'settings'},
  TagsTypesRoute() => {'t': 'tags-types'},
  SearchRoute() => {'t': 'search', 'query': r.query},
  AskRoute() => {'t': 'ask'},
  ReviewRoute() => {'t': 'review'},
  ModuleRoute() => {
    't': 'module',
    'id': r.moduleId,
    'view': r.viewId,
    'title': r.title,
  },
  TagRoute() => {'t': 'tag', 'name': r.name},
  GraphRoute() => {
    't': 'graph',
    'mode': r.mode.name,
    if (r.focusId != null) 'focus': r.focusId,
  },
  PageTarget() => {
    't': 'page',
    'id': ?r.id,
    'title': ?r.title,
    'label': ?label,
  },
};

/// Null for unknown or broken entries.
AppRoute? routeFromJson(Object? j) {
  if (j is! Map) return null;
  switch (j['t']) {
    case 'journals':
      return const JournalsRoute();
    case 'timeline':
      return const TimelineRoute();
    case 'all':
      return const AllPagesRoute();
    case 'settings':
      return const SettingsRoute();
    case 'tags-types':
      return const TagsTypesRoute();
    case 'search':
      final query = j['query'];
      return SearchRoute(query: query is String ? query : '');
    case 'ask':
      return const AskRoute();
    case 'review':
      return const ReviewRoute();
    case 'module':
      final id = j['id'];
      final view = j['view'];
      final title = j['title'];
      if (id is! String || view is! String) return null;
      return ModuleRoute(id, view, title: title is String ? title : 'Module');
    case 'tag':
      final name = j['name'];
      return name is String && name.isNotEmpty ? TagRoute(name) : null;
    case 'graph':
      final mode = GraphMode.values.asNameMap()[j['mode']];
      if (mode == null) return null;
      final focus = j['focus'];
      return GraphRoute(mode, focusId: focus is String ? focus : null);
    case 'page':
      final id = j['id'];
      final title = j['title'];
      if (id is! String && title is! String) return null;
      return PageTarget(
        id: id is String ? id : null,
        title: title is String ? title : null,
      );
  }
  return null;
}

/// App-wide state: the open graph, navigation history, recents and theme.
///
/// State management is plain `ChangeNotifier`s: one for the app, one per open outline
/// (`OutlineController`) and a block-ref cache. The state is small and mostly local to a
/// page, so a framework (Riverpod, Bloc) would add a dependency and indirection without
/// paying for itself; rebuilds are scoped with `ListenableBuilder`.
class AppState extends ChangeNotifier {
  AppState(
    this.backend, {
    WriteQueue? queue,
    SettingsStore? settings,
    SecretStore? secrets,
  }) : refs = BlockRefCache(backend),
       queue = queue ?? WriteQueue(),
       secrets = secrets ?? MemorySecretStore(),
       _settings = settings ?? MemorySettings() {
    this.queue.onError = _writeFailed;
    undo; // hooks into the queue before the first write
    final saved = _settings.load();
    final custom = saved['customThemes'];
    if (custom is List) {
      for (final j in custom) {
        final t = customThemeFromJson(j);
        if (t != null && customThemes.every((c) => c.id != t.id)) {
          customThemes.add(t);
        }
      }
    }
    final prefs = saved['prefs'];
    if (prefs is Map<String, dynamic>) _prefs.addAll(prefs);
    final id = saved['theme'];
    if (id is String && (id == autoThemeId || resolveTheme(id) != null)) {
      themeId = id;
    }
    _restoreTabs(saved['tabs']);
    final keys = saved['keys'];
    keymap = Keymap(
      keys is Map
          ? {for (final e in keys.entries) '${e.key}': '${e.value}'}
          : {},
    );
  }

  final SettingsStore _settings;

  /// Tokens, passwords and API keys (OS keystore).
  final SecretStore secrets;

  final _prefs = <String, dynamic>{};

  /// JSON-encodable preference of a feature, e.g. `history.enabled`. Never for secrets.
  Object? pref(String key) => _prefs[key];

  /// Saves a preference (null removes it). `false` if it could not be written: it is lost when
  /// the app closes.
  bool setPref(String key, Object? value) {
    value == null ? _prefs.remove(key) : _prefs[key] = value;
    final saved = _saveSettings();
    notifyListeners();
    return saved;
  }

  late final history = HistoryController(this);
  late final sync = SyncController(this);
  late final serverUpdate = ServerUpdateController(this);
  late final search = NoteSearchController(this);
  late final ai = AiController(this);
  late final calendar = CalendarController(this);
  late final importer = ImporterController(this);
  late final review = ReviewController(this);
  late final capture = CaptureController(this);
  late final undo = UndoController(this);
  late final updates = UpdateController(this);

  late final List<AppService> services = [
    history,
    sync,
    serverUpdate,
    search,
    ai,
    calendar,
    importer,
    review,
    capture,
    undo,
    updates,
  ];

  /// Installed modules, their views, macros and effects.
  late final ModulesController modules = ModulesController(backend);

  /// Key bindings (defaults plus the user's overrides).
  late final Keymap keymap;

  /// Selected theme id (`auto` follows the system).
  String themeId = autoThemeId;

  /// The user's own themes, in creation order.
  final List<AppTheme> customThemes = [];

  bool _saveSettings() {
    return _settings.save({
      'theme': themeId,
      'prefs': _prefs,
      'customThemes': [for (final t in customThemes) t.toJson()],
      'keys': keymap.toJson(),
      'tabs': {
        'active': _active,
        'items': [
          for (final t in _tabs) routeToJson(t.route, label: t.label) as Object,
        ],
      },
    });
  }

  void _restoreTabs(Object? saved) {
    if (saved is! Map || saved['items'] is! List) return;
    final restored = <AppTab>[];
    for (final j in saved['items'] as List) {
      final r = routeFromJson(j);
      if (r == null) continue;
      final label = j is Map && j['label'] is String
          ? j['label'] as String
          : null;
      restored.add(AppTab(r, label: label));
    }
    if (restored.isEmpty) return;
    _tabs
      ..clear()
      ..addAll(restored);
    final a = saved['active'];
    _active = a is int && a >= 0 && a < _tabs.length ? a : 0;
  }

  /// A built-in or custom theme by id; null for `auto` and unknown ids.
  AppTheme? resolveTheme(String id) {
    final built = themeById(id);
    if (built != null) return built;
    for (final t in customThemes) {
      if (t.id == id) return t;
    }
    return null;
  }

  /// Duplicates theme `from` (default: the selected one; `auto` uses Paper light or dark by
  /// the platform brightness) as a new custom theme named "Custom", "Custom 2", ..., and
  /// selects it.
  AppTheme createCustomTheme({String? from}) {
    final srcId = from ?? themeId;
    final src =
        resolveTheme(srcId) ??
        themeById(
          PlatformDispatcher.instance.platformBrightness == Brightness.dark
              ? 'paper-dark'
              : 'paper',
        )!;
    final names = {for (final t in customThemes) t.label};
    var label = 'Custom';
    for (var n = 2; names.contains(label); n++) {
      label = 'Custom $n';
    }
    var millis = DateTime.now().millisecondsSinceEpoch;
    while (customThemes.any((t) => t.id == 'custom-$millis')) {
      millis++;
    }
    final t = AppTheme('custom-$millis', label, src.brightness, src.colors);
    customThemes.add(t);
    themeId = t.id;
    _saveSettings();
    notifyListeners();
    return t;
  }

  /// Replaces the custom theme with the same id (no-op for unknown ids).
  void updateCustomTheme(AppTheme t) {
    final i = customThemes.indexWhere((c) => c.id == t.id);
    if (i < 0) return;
    customThemes[i] = t;
    _saveSettings();
    notifyListeners();
  }

  /// Removes a custom theme; if it was selected the theme goes back to `auto`.
  void deleteCustomTheme(String id) {
    final before = customThemes.length;
    customThemes.removeWhere((t) => t.id == id);
    if (customThemes.length == before) return;
    if (themeId == id) themeId = autoThemeId;
    _saveSettings();
    notifyListeners();
  }

  void setTheme(String id) {
    themeId = id;
    _saveSettings();
    notifyListeners();
  }

  /// Binds `combo` to `action`; returns the action already using it (nothing changes then).
  AppAction? bindKey(AppAction action, Combo combo) {
    final owner = keymap.bind(action, combo);
    if (owner == null) {
      _saveSettings();
      notifyListeners();
    }
    return owner;
  }

  void resetKey(AppAction? action) {
    action == null ? keymap.resetAll() : keymap.reset(action);
    _saveSettings();
    notifyListeners();
  }

  final GraphBackend backend;
  final WriteQueue queue;
  final BlockRefCache refs;

  final List<AppTab> _tabs = [AppTab(const JournalsRoute())];
  int _active = 0;
  final List<PageBrief> recent = [];

  /// Node positions shared by the graph views (stable layouts across modes and filters).
  final graphPositions = PositionCache();

  /// Last page shown (for synapse reinforcement on navigation).
  String? _lastPageId;

  /// Bumped to make the current view reload from the core (failed writes, renames).
  int generation = 0;

  /// The [generation] the current view was built for: unlike it, it stays the same when the
  /// view takes the changes in place (see [graphChangedElsewhere]).
  int viewGeneration = 0;

  /// Emoji of each type, by lower-cased type name (types are names; see [typeIcon]).
  final Map<String, String> typeIcons = {};

  /// The emoji of a page type, if it has one.
  String? typeIcon(String? type) =>
      type == null ? null : typeIcons[type.trim().toLowerCase()];

  /// The type emoji of the page a tab shows (null for other routes).
  String? tabTypeIcon(AppTab t) =>
      t.route is PageTarget ? typeIcon(t.pageType) : null;

  /// Bumped whenever [typeIcons] changes (lets painters such as the tree view redraw).
  int iconsVersion = 0;

  /// Reloads [typeIcons] from the type catalogue (at start, after type edits and on every
  /// [reload]); listeners are only notified when something changed. Errors are logged.
  Future<void> loadTypeIcons() async {
    final List<TagDto> types;
    try {
      types = await backend.typeCatalog();
    } catch (e, st) {
      debugPrint('loading type icons failed: $e\n$st');
      return;
    }
    final next = {
      for (final t in types)
        if (t.icon != null) t.name.toLowerCase(): t.icon!,
    };
    if (mapEquals(next, typeIcons)) return;
    typeIcons
      ..clear()
      ..addAll(next);
    iconsVersion++;
    notifyListeners();
  }

  /// Views reload from the core: so do the type icons (they may have changed elsewhere).
  void _bumpGeneration() {
    generation++;
    viewGeneration = generation;
    loadTypeIcons().ignore();
  }

  /// Hubs expanded in the sidebar tree (kept here so it survives sidebar rebuilds).
  final expandedHubs = <String>{};

  /// Right sidebar of the page editor (local graph + related pages); collapsed by default.
  bool pageSidebar = false;

  void togglePageSidebar() {
    pageSidebar = !pageSidebar;
    notifyListeners();
  }

  /// Last write error, shown once by the shell.
  String? writeError;

  /// A message shown once by the shell.
  String? notice;

  void showNotice(String message) {
    notice = message;
    notifyListeners();
  }

  AppTab get tab => _tabs[_active];
  List<AppTab> get tabs => List.unmodifiable(_tabs);
  int get activeTab => _active;

  AppRoute get route => tab.route;
  bool get canGoBack => tab.back.isNotEmpty;
  bool get canGoForward => tab.forward.isNotEmpty;

  /// A failed write leaves the optimistic UI out of sync: reload the view from the core.
  void _writeFailed(Object e, StackTrace st) {
    debugPrint('graph write failed: $e\n$st');
    writeError = '$e';
    reload();
  }

  /// Rebuilds the current view from the core (after queued writes have run).
  void reload() {
    _bumpGeneration();
    notifyListeners();
  }

  /// Bumped to make the journals and page views read the graph again in place.
  final outsideChanges = ValueNotifier<int>(0);

  /// The graph changed outside this app (sync). The journals and pages take the changes
  /// without going blank or losing the scroll position; other views are rebuilt.
  void graphChangedElsewhere() {
    refs.refresh();
    if (route is! JournalsRoute && route is! PageTarget) return reload();
    generation++;
    loadTypeIcons().ignore();
    outsideChanges.value++;
    notifyListeners();
  }

  void go(AppRoute r) {
    final t = tab;
    t.back.add(t.route);
    if (t.back.length > 100) t.back.removeAt(0);
    t.forward.clear();
    t.route = r;
    t.label = null;
    t.pageType = null;
    _saveSettings();
    notifyListeners();
  }

  /// Opens `r` in a new tab (after the active one), optionally keeping the current tab.
  void openInNewTab(AppRoute r, {bool activate = true}) {
    _tabs.insert(_active + 1, AppTab(r));
    if (activate) _active++;
    _saveSettings();
    notifyListeners();
  }

  /// A plain click navigates the active tab; with Ctrl/Cmd held it opens a new tab.
  void navigate(AppRoute r) => newTabModifierHeld ? openInNewTab(r) : go(r);

  void newTab() => openInNewTab(const JournalsRoute());

  void activateTab(int i) {
    if (i < 0 || i >= _tabs.length || i == _active) return;
    _active = i;
    _saveSettings();
    notifyListeners();
  }

  void nextTab() => activateTab((_active + 1) % _tabs.length);
  void previousTab() =>
      activateTab((_active - 1 + _tabs.length) % _tabs.length);

  /// Closes tab `i` (default: the active one). The last tab is replaced by a Journals tab.
  void closeTab([int? i]) {
    final at = i ?? _active;
    if (at < 0 || at >= _tabs.length) return;
    _tabs.removeAt(at);
    if (_tabs.isEmpty) {
      _tabs.add(AppTab(const JournalsRoute()));
      _active = 0;
    } else if (at < _active || _active >= _tabs.length) {
      _active--;
    }
    _active = _active.clamp(0, _tabs.length - 1);
    _saveSettings();
    notifyListeners();
  }

  void moveTab(int from, int to) {
    if (from < 0 || from >= _tabs.length || to < 0 || to >= _tabs.length) {
      return;
    }
    final active = _tabs[_active];
    _tabs.insert(to, _tabs.removeAt(from));
    _active = _tabs.indexOf(active);
    _saveSettings();
    notifyListeners();
  }

  /// Points the current route and any history entry that opens `oldTitle` at the page `id`,
  /// without pushing history (the page was renamed or converted, so its old title no longer
  /// exists and opening it would create an empty duplicate).
  void replaceWithId(String id, String oldTitle) {
    final key = oldTitle.toLowerCase();
    AppRoute fix(AppRoute r) =>
        r is PageTarget && r.id == null && r.title!.toLowerCase() == key
        ? PageTarget(id: id)
        : r;
    for (final t in _tabs) {
      if (t.route is PageTarget) {
        final r = t.route as PageTarget;
        // Only the shown page of the active tab is known to be the renamed one.
        if (t == tab || (r.id == null && r.title!.toLowerCase() == key)) {
          t.route = PageTarget(id: id);
        }
      }
      for (final l in [t.back, t.forward]) {
        for (var i = 0; i < l.length; i++) {
          l[i] = fix(l[i]);
        }
      }
    }
    _bumpGeneration();
    _saveSettings();
    notifyListeners();
  }

  void back() {
    final t = tab;
    if (t.back.isEmpty) return;
    t.forward.add(t.route);
    t.route = t.back.removeLast();
    t.label = null;
    _saveSettings();
    notifyListeners();
  }

  void forward() {
    final t = tab;
    if (t.forward.isEmpty) return;
    t.back.add(t.route);
    t.route = t.forward.removeLast();
    t.label = null;
    _saveSettings();
    notifyListeners();
  }

  /// Pages were deleted: tabs showing them step back to the last surviving entry (or
  /// Journals) and the recents drop them.
  ///
  /// Routes that open a page by title count too: left open, they would recreate it.
  void pagesDeleted(
    Iterable<String> ids, {
    Iterable<String> titles = const [],
  }) {
    final gone = ids.toSet();
    final goneTitles = {for (final t in titles) t.toLowerCase()};
    bool dead(AppRoute r) =>
        r is PageTarget &&
        (gone.contains(r.id) ||
            (r.title != null && goneTitles.contains(r.title!.toLowerCase())));
    recent.removeWhere((p) => gone.contains(p.id));
    for (final t in _tabs) {
      t.back.removeWhere(dead);
      t.forward.removeWhere(dead);
      if (dead(t.route)) {
        t.route = t.back.isNotEmpty
            ? t.back.removeLast()
            : (t.forward.isNotEmpty
                  ? t.forward.removeLast()
                  : const JournalsRoute());
        t.label = null;
      }
    }
    _bumpGeneration();
    _saveSettings();
    notifyListeners();
  }

  /// Swaps the current route without touching history (a tag was renamed).
  void replaceRoute(AppRoute r) {
    tab
      ..route = r
      ..label = null;
    _bumpGeneration();
    _saveSettings();
    notifyListeners();
  }

  void openTag(String name) => go(TagRoute(name));
  void openTitle(String title) => go(PageTarget(title: title));
  void openId(String id) => go(PageTarget(id: id));
  void openTitleInNewTab(String title) =>
      openInNewTab(PageTarget(title: title));
  void openIdInNewTab(String id) => openInNewTab(PageTarget(id: id));

  /// Called by the page view once it knows which page it shows.
  void pageShown(PageDto page) {
    final from = _lastPageId;
    _lastPageId = page.id;
    if (from != page.id) {
      queue.run(() => backend.recordVisit(from, page.id)).ignore();
    }
    final shown = route;
    if (shown is PageTarget) {
      final label = page.journalDate != null
          ? longDate(page.title)
          : page.title;
      if (tab.label != label) {
        tab.label = label;
        _saveSettings();
      }
      tab.pageType = page.pageType;
    }
    recent.removeWhere((p) => p.id == page.id);
    // Hubs are folders and templates belong to their hub: neither shows up in recents.
    if (!page.isHub && !page.isTemplate) {
      recent.insert(
        0,
        PageBrief(
          id: page.id,
          title: page.title,
          isJournal: page.journalDate != null,
          isHub: false,
          pageType: page.pageType,
        ),
      );
      if (recent.length > 12) recent.removeLast();
    }
    notifyListeners();
  }

  /// Seeds the recents list with recently edited pages.
  Future<void> loadRecent() async {
    final pages = await backend.listPages(limit: 8);
    for (final p in pages) {
      if (!p.isHub && !recent.any((r) => r.id == p.id)) {
        recent.add(
          PageBrief(
            id: p.id,
            title: p.title,
            isJournal: false,
            isHub: p.isHub,
            pageType: p.pageType,
          ),
        );
      }
    }
    notifyListeners();
  }

  void renamed(String id, String title) {
    for (final t in _tabs) {
      final r = t.route;
      if (r is PageTarget && r.id == id) t.label = title;
    }
    final i = recent.indexWhere((p) => p.id == id);
    if (i >= 0) {
      recent[i] = PageBrief(
        id: id,
        title: title,
        isJournal: recent[i].isJournal,
        isHub: recent[i].isHub,
        pageType: recent[i].pageType,
      );
    }
    notifyListeners();
  }

  /// Top-bar shortcut: flips between the light and dark Paper themes.
  void toggleTheme(Brightness current) {
    setTheme(current == Brightness.dark ? 'paper' : 'paper-dark');
  }

  @override
  void dispose() {
    for (final s in services) {
      s.dispose();
    }
    modules.dispose();
    outsideChanges.dispose();
    super.dispose();
  }
}

/// Resolved `((block refs))`, loaded lazily and shared by every rendered block.
class BlockRefCache extends ChangeNotifier {
  BlockRefCache(this._backend);

  final GraphBackend _backend;
  final _cache = <String, BlockRefDto?>{};
  final _loading = <String>{};
  final _stale = <String>{};

  /// Cached target, or null while loading / when missing ([isMissing] tells them apart).
  BlockRefDto? get(String id) {
    if (_cache.containsKey(id) && !_stale.contains(id)) return _cache[id];
    if (_loading.add(id)) {
      _stale.remove(id);
      _backend
          .blockRef(id)
          .then(
            (r) {
              _cache[id] = r;
              _loading.remove(id);
              notifyListeners();
            },
            onError: (Object _) {
              _cache[id] = null;
              _loading.remove(id);
              notifyListeners();
            },
          );
    }
    return _cache[id];
  }

  bool isMissing(String id) => _cache.containsKey(id) && _cache[id] == null;

  void invalidate(String id) {
    if (_cache.remove(id) != null) notifyListeners();
  }

  /// Reads every target again when next used (the graph changed under the app). The known
  /// text is shown meanwhile.
  void refresh() {
    _stale
      ..addAll(_cache.keys)
      ..addAll(_loading);
    notifyListeners();
  }
}

/// Gives widgets access to the [AppState].
class AppScope extends InheritedNotifier<AppState> {
  const AppScope({super.key, required AppState state, required super.child})
    : super(notifier: state);

  static AppState of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<AppScope>()!.notifier!;

  /// Access without subscribing to changes.
  static AppState read(BuildContext context) =>
      context.getInheritedWidgetOfExactType<AppScope>()!.notifier!;
}
