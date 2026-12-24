import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/graph_backend.dart';
import 'package:synapse/src/state/app_state.dart';

import 'support/memory_backend.dart';
import 'undo_test.dart' show pump;

void main() {
  testWidgets('stored properties are shown under their page and block', (
    tester,
  ) async {
    final b = MemoryBackend();
    final p = b.createPage('Infra');
    b.pages[p.id] = PageDto(
      id: p.id,
      title: p.title,
      createdAt: 0,
      updatedAt: 0,
      isHub: false,
      isTemplate: false,
      description: '',
      tags: const [],
      properties: const ['owner:: ops'],
    );
    b.seed(p.id, [(0, 'Server')]);
    b.outlines[p.id]!.single.properties = const ['despliegue:: LXC'];

    await pump(tester, b, route: PageTarget(id: p.id));

    expect(
      find.textContaining('owner: ops', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.textContaining('despliegue: LXC', findRichText: true),
      findsOneWidget,
    );
  });
}
