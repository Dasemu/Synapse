import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart'
    show kBackMouseButton, kForwardMouseButton;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show SystemUiOverlayStyle;

import '../state/app_state.dart';
import '../state/keymap.dart';
import '../theme/theme.dart';
import '../widgets/dates.dart';
import '../widgets/sync_indicator.dart';
import 'all_pages_view.dart';
import 'ask_view.dart';
import 'journals_view.dart';
import 'module_view.dart';
import 'page_screen.dart';
import 'hubs_tree.dart';
import 'quick_switcher.dart';
import 'graph_view.dart';
import 'review_view.dart';
import 'search_view.dart';
import 'settings_view.dart';
import 'tab_strip.dart';
import 'tag_view.dart';
import 'tags_types_view.dart';
import '../widgets/type_icon.dart';
import '../widgets/update_banner.dart';

/// App frame: sidebar (navigation, hubs, recents), top bar (history, search, theme,
/// settings) and the current view.
class Shell extends StatefulWidget {
  const Shell({super.key});

  @override
  State<Shell> createState() => _ShellState();
}

class _ShellState extends State<Shell> {
  bool _sidebar = true;
  final _scaffold = GlobalKey<ScaffoldState>();

  /// Holds the focus when nothing else does: the shortcuts only hear keys from below them.
  final _focus = FocusNode();
  late final _lifecycle = AppLifecycleListener(onResume: _reclaimFocus);

  @override
  void initState() {
    super.initState();
    _lifecycle;
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    _focus.dispose();
    super.dispose();
  }

  /// On desktop Flutter parks the focus at the root while the window is away and hands it back
  /// afterwards. If the focused view was rebuilt meanwhile (a sync), it stays at the root.
  void _reclaimFocus() {
    WidgetsBinding.instance
      ..addPostFrameCallback((_) {
        final manager = FocusManager.instance;
        if (mounted && manager.primaryFocus == manager.rootScope) {
          _focus.requestFocus();
        }
      })
      ..ensureVisualUpdate();
  }

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final colors = context.colors;
    final route = app.route;
    final error = app.writeError;
    if (error != null) {
      app.writeError = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!context.mounted) return;
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('Could not save a change; reloaded. ($error)'),
          ),
        );
      });
    }
    final notice = app.notice;
    if (notice != null) {
      app.notice = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!context.mounted) return;
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(notice)));
      });
    }
    final actions = <AppAction, VoidCallback>{
      AppAction.quickSwitcher: () => showQuickSwitcher(context),
      AppAction.search: () {
        if (app.search.backend != null && app.route is! SearchRoute) {
          app.go(const SearchRoute());
        }
      },
      AppAction.journals: () => app.go(const JournalsRoute()),
      AppAction.graph: () => app.go(const GraphRoute(GraphMode.network)),
      AppAction.timeline: () => app.go(const TimelineRoute()),
      AppAction.sidebar: () => setState(() => _sidebar = !_sidebar),
      AppAction.pageSidebar: app.togglePageSidebar,
      AppAction.settings: () => app.go(const SettingsRoute()),
      AppAction.capture: app.capture.openDialog,
      AppAction.back: app.back,
      AppAction.forward: app.forward,
      AppAction.newTab: app.newTab,
      AppAction.closeTab: app.closeTab,
      AppAction.nextTab: app.nextTab,
      AppAction.previousTab: app.previousTab,
    };
    return CallbackShortcuts(
      bindings: {
        for (final e in actions.entries)
          ...Map.fromEntries(activators(app.keymap.of(e.key), e.value)),
      },
      // The mouse's back/forward side buttons work like the arrows, as in a browser.
      child: Listener(
        onPointerDown: (e) {
          if (e.buttons & kBackMouseButton != 0) app.back();
          if (e.buttons & kForwardMouseButton != 0) app.forward();
        },
        child: Focus(
          focusNode: _focus,
          autofocus: true,
          onKeyEvent: (_, e) => app.undo.onKey(e),
          // Its own scope: the focus held above would make fields inside ignore `autofocus`.
          child: FocusScope(
            child: LayoutBuilder(
              builder: (context, box) {
                final narrow = box.maxWidth < 760;
                final sidebar = _Sidebar(
                  onNavigate: () {
                    if (narrow) _scaffold.currentState?.closeDrawer();
                  },
                );
                // Android draws the app behind the system bars: their icons follow the theme.
                final icons = Theme.of(context).brightness == Brightness.dark
                    ? Brightness.light
                    : Brightness.dark;
                return AnnotatedRegion<SystemUiOverlayStyle>(
                  value: SystemUiOverlayStyle(
                    statusBarColor: Colors.transparent,
                    statusBarIconBrightness: icons,
                    systemNavigationBarColor: colors.paper,
                    systemNavigationBarIconBrightness: icons,
                  ),
                  child: Scaffold(
                    key: _scaffold,
                    drawer: narrow
                        ? Drawer(
                            backgroundColor: colors.surface,
                            child: sidebar,
                          )
                        : null,
                    body: Row(
                      children: [
                        if (!narrow)
                          AnimatedContainer(
                            duration: const Duration(milliseconds: 180),
                            curve: Curves.easeOutCubic,
                            width: _sidebar ? 248 : 0,
                            child: ClipRect(
                              child: OverflowBox(
                                alignment: Alignment.topLeft,
                                minWidth: 248,
                                maxWidth: 248,
                                child: sidebar,
                              ),
                            ),
                          ),
                        Expanded(
                          child: SafeArea(
                            // An open sidebar already covers the left inset.
                            left: narrow || !_sidebar,
                            child: Column(
                              children: [
                                _TopBar(
                                  narrow: narrow,
                                  onMenu: () => narrow
                                      ? _scaffold.currentState?.openDrawer()
                                      : setState(() => _sidebar = !_sidebar),
                                ),
                                if (!narrow) const TabStrip(),
                                const UpdateBanner(),
                                Expanded(
                                  child: KeyedSubtree(
                                    key: ValueKey((
                                      app.tab.uid,
                                      route,
                                      app.viewGeneration,
                                    )),
                                    child: switch (route) {
                                      JournalsRoute() => const JournalsView(),
                                      TimelineRoute() => const GraphView(
                                        mode: GraphMode.timeline,
                                      ),
                                      GraphRoute() => GraphView(
                                        mode: route.mode,
                                        focusId: route.focusId,
                                      ),
                                      AllPagesRoute() => const AllPagesView(),
                                      SettingsRoute() => const SettingsView(),
                                      TagsTypesRoute() => const TagsTypesView(),
                                      SearchRoute() => SearchView(
                                        query: route.query,
                                      ),
                                      AskRoute() => const AskView(),
                                      ReviewRoute() => const ReviewView(),
                                      ModuleRoute() => ModuleView(
                                        moduleId: route.moduleId,
                                        viewId: route.viewId,
                                      ),
                                      TagRoute() => TagView(name: route.name),
                                      PageTarget() => PageScreen(target: route),
                                    },
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}

class _TopBar extends StatelessWidget {
  const _TopBar({required this.onMenu, required this.narrow});
  final VoidCallback onMenu;
  final bool narrow;

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final colors = context.colors;
    final brightness = Theme.of(context).brightness;
    Widget icon(IconData i, String tip, VoidCallback? f) => IconButton(
      tooltip: tip,
      onPressed: f,
      iconSize: 18,
      color: colors.muted,
      disabledColor: colors.line,
      icon: Icon(i),
    );
    return Container(
      height: 48,
      padding: const EdgeInsets.symmetric(horizontal: 8),
      child: Row(
        children: [
          icon(
            Icons.menu_rounded,
            'Toggle sidebar (${app.keymap.of(AppAction.sidebar).label})',
            onMenu,
          ),
          icon(
            Icons.arrow_back_rounded,
            'Back (${app.keymap.of(AppAction.back).label})',
            app.canGoBack ? app.back : null,
          ),
          icon(
            Icons.arrow_forward_rounded,
            'Forward (${app.keymap.of(AppAction.forward).label})',
            app.canGoForward ? app.forward : null,
          ),
          const Spacer(),
          if (narrow) const TabCountButton(),
          const SyncIndicator(),
          // Phones: an icon instead of the pill keeps the bar from overflowing.
          if (MediaQuery.sizeOf(context).width < 600)
            icon(
              Icons.search_rounded,
              'Search (${app.keymap.of(AppAction.quickSwitcher).label})',
              () => showQuickSwitcher(context),
            )
          else
            _SearchPill(onTap: () => showQuickSwitcher(context)),
          const SizedBox(width: 4),
          icon(
            brightness == Brightness.dark
                ? Icons.light_mode_outlined
                : Icons.dark_mode_outlined,
            'Toggle theme',
            () => app.toggleTheme(brightness),
          ),
          icon(
            app.route is SettingsRoute
                ? Icons.settings_rounded
                : Icons.settings_outlined,
            'Settings (${app.keymap.of(AppAction.settings).label})',
            () => app.go(const SettingsRoute()),
          ),
        ],
      ),
    );
  }
}

class _SearchPill extends StatelessWidget {
  const _SearchPill({required this.onTap});
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        decoration: BoxDecoration(
          border: Border.all(color: colors.line),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(Icons.search_rounded, size: 16, color: colors.muted),
            const SizedBox(width: 8),
            Text('Search', style: TextStyle(fontSize: 13, color: colors.muted)),
            const SizedBox(width: 18),
            Text(
              AppScope.of(context).keymap.of(AppAction.quickSwitcher).label,
              style: TextStyle(fontSize: 11, color: colors.faint),
            ),
          ],
        ),
      ),
    );
  }
}

class _Sidebar extends StatelessWidget {
  const _Sidebar({required this.onNavigate});
  final VoidCallback onNavigate;

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final colors = context.colors;
    final route = app.route;
    // Ctrl/Cmd-click opens in a new tab, middle-click always does.
    void go(AppRoute r) {
      app.navigate(r);
      onNavigate();
    }

    void newTab(AppRoute r) {
      app.openInNewTab(r);
      onNavigate();
    }

    return Container(
      color: colors.surface,
      child: SafeArea(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 18, 20, 22),
              child: Row(
                children: [
                  CustomPaint(
                    size: const Size(20, 20),
                    painter: _Logo(colors.accent),
                  ),
                  const SizedBox(width: 10),
                  Text(
                    'Synapse',
                    style: TextStyle(
                      fontFamily: titleFont,
                      fontSize: 18,
                      fontWeight: FontWeight.w600,
                      color: colors.ink,
                    ),
                  ),
                ],
              ),
            ),
            _NavItem(
              icon: Icons.calendar_today_outlined,
              label: 'Journals',
              selected: route is JournalsRoute,
              onTap: () => go(const JournalsRoute()),
              onMiddle: () => newTab(const JournalsRoute()),
            ),
            _NavItem(
              icon: Icons.hub_outlined,
              label: 'Graph',
              selected: route is GraphRoute,
              onTap: () => go(const GraphRoute(GraphMode.network)),
              onMiddle: () => newTab(const GraphRoute(GraphMode.network)),
            ),
            _NavItem(
              icon: Icons.description_outlined,
              label: 'All pages',
              selected: route is AllPagesRoute,
              onTap: () => go(const AllPagesRoute()),
              onMiddle: () => newTab(const AllPagesRoute()),
            ),
            _NavItem(
              icon: Icons.style_outlined,
              label: 'Tags & types',
              selected: route is TagsTypesRoute,
              onTap: () => go(const TagsTypesRoute()),
              onMiddle: () => newTab(const TagsTypesRoute()),
            ),
            if (app.review.backend != null)
              _NavItem(
                icon: Icons.school_outlined,
                label: 'Review',
                selected: route is ReviewRoute,
                onTap: () => go(const ReviewRoute()),
                onMiddle: () => newTab(const ReviewRoute()),
              ),
            if (app.ai.backend != null)
              _NavItem(
                icon: Icons.auto_awesome_outlined,
                label: 'Ask',
                selected: route is AskRoute,
                onTap: () => go(const AskRoute()),
                onMiddle: () => newTab(const AskRoute()),
              ),
            // Views of enabled modules.
            ListenableBuilder(
              listenable: app.modules,
              builder: (context, _) => Column(
                children: [
                  for (final m in app.modules.enabled)
                    for (final v in m.views)
                      _NavItem(
                        icon: v.icon == null ? Icons.extension_outlined : null,
                        leading: v.icon == null
                            ? null
                            : Padding(
                                padding: const EdgeInsets.only(right: 10),
                                child: Text(
                                  v.icon!,
                                  style: const TextStyle(fontSize: 14),
                                ),
                              ),
                        label: v.title,
                        selected:
                            route is ModuleRoute &&
                            route.moduleId == m.id &&
                            route.viewId == v.id,
                        onTap: () =>
                            go(ModuleRoute(m.id, v.id, title: v.title)),
                        onMiddle: () =>
                            newTab(ModuleRoute(m.id, v.id, title: v.title)),
                      ),
                ],
              ),
            ),
            const SizedBox(height: 22),
            Expanded(
              child: ListView(
                padding: EdgeInsets.zero,
                children: [
                  HubsSection(
                    selectedId: route is PageTarget ? route.id : null,
                    onOpen: (id) => go(PageTarget(id: id)),
                  ),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(20, 0, 20, 6),
                    child: Text(
                      'RECENT',
                      style: Theme.of(context).textTheme.labelSmall,
                    ),
                  ),
                  for (final p in app.recent)
                    _NavItem(
                      label: p.isJournal ? longDate(p.title) : p.title,
                      leading: TypeIcon(p.pageType),
                      selected: route is PageTarget && route.id == p.id,
                      dense: true,
                      onTap: () => go(PageTarget(id: p.id)),
                      onMiddle: () => newTab(PageTarget(id: p.id)),
                    ),
                ],
              ),
            ),
            if (app.undo.backend != null) _UndoBar(onUsed: onNavigate),
          ],
        ),
      ),
    );
  }
}

/// Undo and redo buttons (the only way in on phones).
class _UndoBar extends StatelessWidget {
  const _UndoBar({required this.onUsed});
  final VoidCallback onUsed;

  @override
  Widget build(BuildContext context) {
    final app = AppScope.of(context);
    final colors = context.colors;
    Widget button(
      AppAction a,
      IconData icon,
      bool enabled,
      Future<void> Function() run,
    ) => Tooltip(
      message: '${a.label} (${app.keymap.of(a).label})',
      child: TextButton.icon(
        key: ValueKey('${a.name}-button'),
        style: TextButton.styleFrom(foregroundColor: colors.muted),
        onPressed: enabled
            ? () {
                run().ignore();
                onUsed();
              }
            : null,
        icon: Icon(icon, size: 16),
        label: Text(a.label),
      ),
    );
    return ListenableBuilder(
      listenable: app.undo,
      builder: (context, _) => Padding(
        padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
        child: Row(
          children: [
            button(
              AppAction.undo,
              Icons.undo_rounded,
              app.undo.canUndo,
              app.undo.undo,
            ),
            button(
              AppAction.redo,
              Icons.redo_rounded,
              app.undo.canRedo,
              app.undo.redo,
            ),
          ],
        ),
      ),
    );
  }
}

class _NavItem extends StatefulWidget {
  const _NavItem({
    this.icon,
    this.leading,
    required this.label,
    required this.selected,
    required this.onTap,
    this.onMiddle,
    this.dense = false,
  });
  final IconData? icon;

  /// Shown before the label (a page's type emoji).
  final Widget? leading;
  final String label;
  final bool selected;
  final VoidCallback onTap;
  final VoidCallback? onMiddle;
  final bool dense;

  @override
  State<_NavItem> createState() => _NavItemState();
}

class _NavItemState extends State<_NavItem> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final colors = context.colors;
    final active = widget.selected;
    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      child: GestureDetector(
        onTap: widget.onTap,
        onTertiaryTapUp: widget.onMiddle == null
            ? null
            : (_) => widget.onMiddle!(),
        child: Container(
          margin: const EdgeInsets.symmetric(horizontal: 10, vertical: 1),
          padding: EdgeInsets.symmetric(
            horizontal: 10,
            vertical: widget.dense ? 6 : 8,
          ),
          decoration: BoxDecoration(
            color: active
                ? colors.accentSoft
                : _hover
                ? colors.line.withAlpha(0x66)
                : null,
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            children: [
              if (widget.icon != null) ...[
                Icon(
                  widget.icon,
                  size: 16,
                  color: active ? colors.accent : colors.muted,
                ),
                const SizedBox(width: 10),
              ],
              ?widget.leading,
              Expanded(
                child: Text(
                  widget.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: widget.dense ? 13 : 14,
                    fontWeight: active ? FontWeight.w600 : FontWeight.w500,
                    color: active
                        ? colors.ink
                        : (widget.dense ? colors.muted : colors.ink),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Two linked nodes: the mark.
class _Logo extends CustomPainter {
  _Logo(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final p = Paint()..color = color;
    final a = Offset(size.width * 0.25, size.height * 0.68);
    final b = Offset(size.width * 0.75, size.height * 0.32);
    canvas.drawLine(
      a,
      b,
      Paint()
        ..color = color.withAlpha(0x99)
        ..strokeWidth = 2,
    );
    canvas.drawCircle(a, size.width * 0.18, p);
    canvas.drawCircle(b, size.width * 0.14, p);
  }

  @override
  bool shouldRepaint(_Logo old) => old.color != color;
}

/// The shortcut activators for `combo` (Ctrl also answers to Cmd on macOS).
List<MapEntry<ShortcutActivator, VoidCallback>> activators(
  Combo combo,
  VoidCallback run,
) => [
  MapEntry(
    SingleActivator(
      combo.key,
      control: combo.ctrl,
      shift: combo.shift,
      alt: combo.alt,
    ),
    run,
  ),
  if (combo.ctrl && defaultTargetPlatform == TargetPlatform.macOS)
    MapEntry(
      SingleActivator(
        combo.key,
        meta: true,
        shift: combo.shift,
        alt: combo.alt,
      ),
      run,
    ),
];
