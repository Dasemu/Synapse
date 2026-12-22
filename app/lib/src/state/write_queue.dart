import 'dart:async';
import 'dart:collection';

import 'package:flutter/foundation.dart';

import 'outline_controller.dart';

/// Runs graph writes one at a time, in submission order. FFI calls are async and run on a
/// Rust thread pool, so without this two quick edits could reach the core out of order.
class WriteQueue {
  WriteQueue({this.onError});

  /// Called with any error a task throws; the task's own future also completes with it.
  void Function(Object error, StackTrace stack)? onError;

  /// Bumped after each successful write (reads pass `report: false` and do not count).
  final revision = ValueNotifier<int>(0);

  /// Run around every task, so that all it writes is one undo step. Their errors are logged:
  /// losing an undo step must not fail the write.
  Future<void> Function()? onBefore;
  Future<void> Function()? onAfter;

  /// Outlines being shown: they may hold unsaved text and need a refresh when an undo changes
  /// their page.
  final outlines = <OutlineController>{};

  final _tasks = Queue<Future<void> Function()>();
  bool _running = false;
  Completer<void>? _idle;

  bool get isIdle => !_running && _tasks.isEmpty;

  /// Completes when every queued task has run.
  Future<void> get idle {
    if (isIdle) return Future.value();
    return (_idle ??= Completer<void>()).future;
  }

  /// Queues `task`. Reads pass `report: false` so their errors do not reach [onError].
  Future<T> run<T>(Future<T> Function() task, {bool report = true}) {
    final done = Completer<T>();
    _tasks.add(() async {
      try {
        final T out;
        await _guard(onBefore);
        try {
          out = await task();
        } finally {
          await _guard(onAfter);
        }
        if (report) revision.value++;
        done.complete(out);
      } catch (e, st) {
        if (report) onError?.call(e, st);
        done.completeError(e, st);
      }
    });
    _pump();
    return done.future;
  }

  static Future<void> _guard(Future<void> Function()? hook) async {
    if (hook == null) return;
    try {
      await hook();
    } catch (e, st) {
      debugPrint('undo step failed: $e\n$st');
    }
  }

  Future<void> _pump() async {
    if (_running) return;
    _running = true;
    while (_tasks.isNotEmpty) {
      await _tasks.removeFirst()();
    }
    _running = false;
    final idle = _idle;
    _idle = null;
    idle?.complete();
  }

  @visibleForTesting
  int get pending => _tasks.length;
}
