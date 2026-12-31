import 'package:flutter_test/flutter_test.dart';
import 'package:pdf2mdbook_app/main.dart';

void main() {
  testWidgets('App widget type is exported', (WidgetTester tester) async {
    expect(Pdf2MdBookApp, isNotNull);
  });
}
