import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:synapse/src/backend/editing_backend.dart';
import 'package:synapse/src/state/app_state.dart';
import 'package:synapse/src/views/image_viewer.dart';

import 'support/editing_fake.dart';
import 'support/memory_backend.dart';
import 'undo_test.dart' show pump, settle, texts;

/// An 80x60 PNG.
const _png =
    'iVBORw0KGgoAAAANSUhEUgAAAFAAAAA8CAAAAADUTGJQAAAALElEQVR42u3MMQEAAAwCIKMb3RI7dkAA0mMRCoVCoVAoFAqFQqFQKBQKf4QDihpgiDzjUskAAAAASUVORK5CYII=';

class _WithImage extends MemoryBackend {
  _WithImage(this.path);
  final String path;

  @override
  String? assetPath(String hash) => hash == 'pic' ? path : null;
}

Future<void> loadImages(WidgetTester tester) async {
  for (var i = 0; i < 5; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 40)),
    );
    await tester.pump(const Duration(milliseconds: 100));
  }
  await settle(tester);
}

/// Waits for the image in the outline to be read and decoded, then opens it.
Future<void> openImage(WidgetTester tester) async {
  final image = find.byType(Image);
  for (var i = 0; i < 20 && tester.getSize(image).isEmpty; i++) {
    await loadImages(tester);
  }
  await tester.tap(image);
  await viewerReady(tester);
}

/// Waits for the viewer to have read the image.
Future<void> viewerReady(WidgetTester tester) async {
  await loadImages(tester);
  final image = find.byKey(const ValueKey('annotated-image'));
  for (var i = 0; i < 20 && image.evaluate().isEmpty; i++) {
    await loadImages(tester);
  }
}

void main() {
  late Directory dir;
  late _WithImage b;
  late FakeEditing fake;
  late String page;
  late String imageBlock;

  setUp(() {
    dir = Directory.systemTemp.createTempSync('synapse-annotations');
    final file = File('${dir.path}/pic')..writeAsBytesSync(base64Decode(_png));
    b = _WithImage(file.path);
    fake = FakeEditing(b);
    page = b.createPage('Page').id;
    imageBlock = b.seed(page, [(0, '![pic](asset://pic)')]).single;
  });
  tearDown(() => dir.deleteSync(recursive: true));

  testWidgets('draw a region, write its note, find it again and delete it', (
    tester,
  ) async {
    await pump(
      tester,
      b,
      route: PageTarget(id: page),
      size: const Size(400, 800),
    );
    await loadImages(tester);
    await openImage(tester);
    expect(find.byType(ImageViewer), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('annotation-draw')));
    await settle(tester, 200);
    final box = tester.getRect(find.byKey(const ValueKey('annotated-image')));
    final drag = await tester.startGesture(
      box.topLeft + Offset(box.width * 0.75, box.height * 0.5),
    );
    await drag.moveTo(
      box.topLeft + Offset(box.width * 0.25, box.height * 0.25),
    );
    await drag.up();
    await settle(tester, 200);
    await tester.enterText(
      find.byKey(const ValueKey('annotation-note')),
      'The corner',
    );
    await tester.tap(find.byKey(const ValueKey('annotation-save')));
    await loadImages(tester);
    expect(texts(b, page), ['![pic](asset://pic)', 'The corner']);
    final a = fake.annotationList.values.single;
    expect((a.imageBlockId, a.image), (imageBlock, 'asset://pic'));
    expect(a.region.x, closeTo(0.25, 0.01));
    expect(a.region.y, closeTo(0.25, 0.01));
    expect(a.region.x + a.region.width, closeTo(0.75, 0.01));
    expect(a.region.height, closeTo(0.25, 0.01));

    // From the outline, the note opens the image with its region selected.
    await tester.tap(find.byType(CloseButton));
    await loadImages(tester);
    expect(find.byIcon(Icons.highlight_alt_rounded), findsOneWidget);
    await tester.tap(find.text('The corner'));
    await viewerReady(tester);
    final note = find.byKey(const ValueKey('annotation-note'));
    expect(tester.widget<TextField>(note).controller!.text, 'The corner');
    await tester.enterText(note, 'Edited');
    await tester.tap(find.byKey(const ValueKey('annotation-save')));
    await loadImages(tester);
    expect(texts(b, page).last, 'Edited');

    // Outside every region nothing is selected; inside, it is again.
    final image = tester.getRect(find.byKey(const ValueKey('annotated-image')));
    await tester.tapAt(image.topLeft + const Offset(5, 5));
    await settle(tester, 500);
    expect(note, findsNothing);
    final whole = tester.getRect(find.byKey(const ValueKey('annotated-image')));
    await tester.tapAt(
      whole.topLeft + Offset(whole.width * 0.4, whole.height * 0.4),
    );
    await settle(tester, 500);
    expect(note, findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('annotation-delete')));
    await loadImages(tester);
    expect(texts(b, page), ['![pic](asset://pic)']);
    expect(tester.takeException(), isNull);
  });

  testWidgets('the block text can still be edited from the viewer', (
    tester,
  ) async {
    await pump(tester, b, route: PageTarget(id: page));
    await loadImages(tester);
    await openImage(tester);
    await tester.tap(find.byKey(const ValueKey('image-edit-block')));
    await loadImages(tester);
    expect(
      find.widgetWithText(TextField, '![pic](asset://pic)'),
      findsOneWidget,
    );
  });

  testWidgets('an annotation whose image is not here is edited as text', (
    tester,
  ) async {
    final note = b.seed(page, [(1, 'note')]).single;
    fake.annotationList[note] = ImageAnnotation(
      blockId: note,
      imageBlockId: imageBlock,
      image: 'asset://gone',
      region: const ImageRegion(x: 0, y: 0, width: 1, height: 1),
      note: 'note',
    );
    await pump(tester, b, route: PageTarget(id: page));
    await loadImages(tester);
    await tester.tap(find.text('note'));
    await loadImages(tester);
    expect(find.byType(ImageViewer), findsNothing);
    expect(find.widgetWithText(TextField, 'note'), findsOneWidget);
  });
}
