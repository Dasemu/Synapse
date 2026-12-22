# Queries

A block containing `{{query <expression>}}` lists the matching blocks, grouped by page. Click a
page or a result to open it. Results refresh after every write. `/query` inserts one.

```
{{query (and (task TODO DOING) [[Project X]] (sort-by created desc) (limit 20))}}
```

## Expressions

| Expression | Matches blocks that |
|---|---|
| `[[Page]]` | link to the page (by title or alias) |
| `#tag`, `#[[two words]]` | mention the tag, or are on a page tagged with it |
| `"text"` | contain the text, ignoring case |
| `(and a b …)`, `(or a b …)` | match all / any of the terms |
| `(not a …)` | match none of the terms |
| `(task TODO DOING …)` | start with one of `TODO DOING NOW LATER DONE CANCELED CANCELLED` |
| `(priority A B …)` | have `[#A]`, `[#B]` or `[#C]` (after the task marker, if any) |
| `(between FROM TO)` | are on a journal in that range; other blocks by their creation day |
| `(property key)`, `(property key value)` | have the property (stored, or a `key:: value` line) |
| `(type name)` | are on a page of that type |

Dates are `YYYY-MM-DD`, `today`, `yesterday`, `tomorrow` or an offset from today: `-7d`, `+2w`,
`-1m`, `1y`.

Options, at the top level or directly inside the outer `and`:

- `(sort-by created|updated|title [asc|desc])`, default `updated desc` (`title` defaults to
  ascending and sorts by page title).
- `(limit n)`, default 100, at most 500.

Several top-level terms are combined with `and`. Errors are shown in the block.

## Behaviour

- Blocks containing a query never appear in results (so a query cannot find itself), nor do
  blocks of templates.
- `[[Page]]` and `#tag` inside an expression are ordinary references: they show up in linked
  references and are rewritten when the page is renamed.
- A module cannot render macros named `query` or `cloze`: the built-in ones come first.

## Implementation

`synapse-core::query` parses the expression and compiles it to one parameterised SQL statement
(with a few SQL functions for case folding, task markers and properties); the app calls it
through `ReviewService::run_query`.

## Known limits

- Braces cannot appear inside an expression.
- Text search and property filters scan all blocks.
