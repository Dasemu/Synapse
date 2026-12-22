import 'dart:async';

import 'package:flutter/foundation.dart';

import '../backend/calendar_backend.dart';
import 'app_service.dart';

/// A configured CalDAV account. The app password lives in `AppState.secrets`.
class CalendarAccount {
  const CalendarAccount({
    required this.id,
    required this.name,
    required this.url,
    required this.username,
    this.caPem,
  });

  factory CalendarAccount.fromJson(Map<String, dynamic> j) => CalendarAccount(
    id: j['id'] as String,
    name: j['name'] as String,
    url: j['url'] as String,
    username: j['username'] as String,
    caPem: j['caPem'] as String?,
  );

  final String id;
  final String name;
  final String url;
  final String username;

  /// Extra trusted CA certificate (public), PEM.
  final String? caPem;

  String get secretName => 'calendar.password.$id';

  Map<String, dynamic> toJson() => {
    'id': id,
    'name': name,
    'url': url,
    'username': username,
    if (caPem != null) 'caPem': caPem,
  };
}

/// Where new journal tasks are uploaded.
typedef TaskList = ({String account, String href});

/// CalDAV accounts, events and tasks: state and background work behind the UI.
class CalendarController extends AppService {
  CalendarController(super.app);

  CalendarBackend? get backend => app.backend.services.calendar;

  /// Minutes between automatic syncs; 0 means only by hand.
  static const intervals = [0, 5, 15, 30, 60];

  /// Bumped when a sync or an edit changed blocks: open editors re-read them.
  final graphChanged = ValueNotifier<int>(0);

  /// Calendars known from past syncs.
  List<CalendarSourceData> sources = [];
  bool syncing = false;
  String? error;
  DateTime? lastSync;

  final _events = <String, List<CalendarEventData>>{};
  final _fresh = <String>{};
  final _loading = <String>{};
  int _version = 0;
  Timer? _timer;
  bool _disposed = false;

  // ------------------------------------------------------------ settings

  List<CalendarAccount> get accounts {
    final saved = app.pref('calendar.accounts');
    if (saved is! List) return const [];
    return [
      for (final j in saved)
        if (j is Map<String, dynamic>) CalendarAccount.fromJson(j),
    ];
  }

  CalendarAccount? account(String id) {
    for (final a in accounts) {
      if (a.id == id) return a;
    }
    return null;
  }

  int get intervalMinutes {
    final v = app.pref('calendar.interval');
    return v is int && intervals.contains(v) ? v : 15;
  }

  set intervalMinutes(int minutes) {
    app.setPref('calendar.interval', minutes);
    if (_timer != null || accounts.isNotEmpty) _schedule();
    _notify();
  }

  TaskList? get taskList {
    final v = app.pref('calendar.taskList');
    if (v is! Map) return null;
    final account = v['account'];
    final href = v['href'];
    return account is String && href is String
        ? (account: account, href: href)
        : null;
  }

  set taskList(TaskList? list) {
    app.setPref(
      'calendar.taskList',
      list == null ? null : {'account': list.account, 'href': list.href},
    );
    _notify();
  }

  /// Connection data for a call. [password] overrides the stored one (testing the form).
  Future<CalendarAccountData> connection(
    CalendarAccount a, {
    String? password,
  }) async {
    final secret = password != null && password.isNotEmpty
        ? password
        : await app.secrets.read(a.secretName);
    if (secret == null) throw StateError('No password stored for ${a.name}.');
    return CalendarAccountData(
      id: a.id,
      url: a.url,
      username: a.username,
      password: secret,
      caPem: a.caPem,
    );
  }

  /// Adds or changes an account. An empty [password] keeps the stored one.
  Future<void> saveAccount(CalendarAccount a, {String? password}) async {
    final old = account(a.id);
    if (old != null && (old.url != a.url || old.username != a.username)) {
      // What was cached belongs to another server or user.
      await backend!.removeAccount(a.id);
      if (taskList?.account == a.id) taskList = null;
    }
    if (password != null && password.isNotEmpty) {
      await app.secrets.write(a.secretName, password);
    }
    final list = accounts;
    final at = list.indexWhere((x) => x.id == a.id);
    final next = [...list];
    at < 0 ? next.add(a) : next[at] = a;
    app.setPref('calendar.accounts', [for (final x in next) x.toJson()]);
    _schedule();
    await loadSources();
  }

  Future<void> removeAccount(CalendarAccount a) async {
    await backend!.removeAccount(a.id);
    await app.secrets.delete(a.secretName);
    final next = [
      for (final x in accounts)
        if (x.id != a.id) x.toJson(),
    ];
    app.setPref('calendar.accounts', next.isEmpty ? null : next);
    if (taskList?.account == a.id) taskList = null;
    if (next.isEmpty) {
      _timer?.cancel();
      error = null;
      lastSync = null;
    }
    _invalidate();
    await loadSources();
  }

  Future<void> loadSources() async {
    final b = backend;
    if (b == null) return;
    try {
      sources = await b.sources();
    } catch (e) {
      error = calendarError(e);
    }
    _notify();
  }

  Future<void> setSourceEnabled(CalendarSourceData s, bool enabled) async {
    try {
      await backend!.setSourceEnabled(s.account, s.href, enabled);
    } catch (e) {
      error = calendarError(e);
      _notify();
      return;
    }
    if (!enabled && taskList == (account: s.account, href: s.href)) {
      taskList = null;
    }
    _invalidate();
    await loadSources();
    if (enabled) await syncNow();
  }

  // ------------------------------------------------------------ sync

  /// The one account that receives new journal tasks.
  String? _taskAccount() {
    final chosen = taskList?.account;
    if (chosen != null) return chosen;
    for (final a in accounts) {
      if (sources.any((s) => s.account == a.id && s.tasks && s.enabled)) {
        return a.id;
      }
    }
    return accounts.firstOrNull?.id;
  }

  Future<void> syncNow() async {
    final b = backend;
    if (b == null || syncing || accounts.isEmpty) return;
    syncing = true;
    error = null;
    _notify();
    final problems = <String>[];
    var changed = false;
    try {
      await app.queue.idle;
      sources = await b.sources();
      final creator = _taskAccount();
      for (final a in accounts) {
        try {
          final out = await b.sync(
            await connection(a),
            createTasks: a.id == creator,
            taskList: a.id == taskList?.account ? taskList!.href : null,
          );
          changed = changed || out.changed;
          problems.addAll(out.warnings.map((w) => '${a.name}: $w'));
        } catch (e) {
          // One unreachable server does not stop the others. It may have changed
          // blocks before failing.
          changed = true;
          problems.add('${a.name}: ${calendarError(e)}');
        }
      }
      sources = await b.sources();
    } catch (e) {
      problems.add(calendarError(e));
    }
    if (_disposed) return;
    syncing = false;
    lastSync = DateTime.now();
    error = problems.isEmpty ? null : problems.join('\n');
    _invalidate();
    if (changed) _blocksChanged();
    _notify();
  }

  void _blocksChanged() {
    app.queue.revision.value++;
    graphChanged.value++;
  }

  // ------------------------------------------------------------ events

  /// Cached events of a day; loads (or reloads) them in the background.
  List<CalendarEventData> eventsOn(String day) {
    if (!_fresh.contains(day) && _loading.add(day)) _load(day);
    return _events[day] ?? const [];
  }

  Future<void> _load(String day) async {
    final version = _version;
    try {
      final events = await backend!.events(day);
      _events[day] = events;
    } catch (e) {
      error = calendarError(e);
    }
    _loading.remove(day);
    // Invalidated meanwhile: the next build asks again.
    if (version == _version) _fresh.add(day);
    _notify();
  }

  void _invalidate() {
    _version++;
    _fresh.clear();
    _notify();
  }

  Future<void> createEvent(
    String accountId,
    String calendar,
    CalendarEventFields fields,
  ) async {
    await backend!.createEvent(
      await connection(account(accountId)!),
      calendar,
      fields,
    );
    _invalidate();
  }

  Future<CalendarSaveResult> updateEvent(
    CalendarEventData event,
    CalendarEventFields fields, {
    required bool series,
  }) async {
    final result = await backend!.updateEvent(
      await connection(account(event.account)!),
      event,
      fields,
      series: series,
    );
    _invalidate();
    if (result == CalendarSaveResult.conflict) _blocksChanged();
    return result;
  }

  Future<CalendarSaveResult> deleteEvent(
    CalendarEventData event, {
    required bool series,
  }) async {
    final result = await backend!.deleteEvent(
      await connection(account(event.account)!),
      event,
      series: series,
    );
    _invalidate();
    return result;
  }

  // ------------------------------------------------------------ lifecycle

  void _schedule() {
    _timer?.cancel();
    final minutes = intervalMinutes;
    if (minutes > 0) {
      _timer = Timer.periodic(Duration(minutes: minutes), (_) => syncNow());
    }
  }

  @override
  void start() {
    if (backend == null || accounts.isEmpty) return;
    _schedule();
    syncNow();
  }

  /// Timers do not run while a phone app is paused: catch up.
  @override
  void onResume() {
    final last = lastSync;
    final minutes = intervalMinutes;
    if (last != null &&
        minutes > 0 &&
        DateTime.now().difference(last).inMinutes >= minutes) {
      syncNow();
    }
  }

  void _notify() {
    if (!_disposed) notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    graphChanged.dispose();
    super.dispose();
  }
}

/// Error text for the UI.
String calendarError(Object e) {
  final s = '$e';
  return s.startsWith('Exception: ') ? s.substring(11) : s;
}
