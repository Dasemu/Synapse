import 'package:flutter/widgets.dart';

/// Search.
class SearchView extends StatelessWidget {
  const SearchView({super.key, this.query = ''});
  final String query;

  @override
  Widget build(BuildContext context) => const SizedBox.shrink();
}
