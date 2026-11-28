# TraceQL compatibility

Target: the TraceQL syntax of Grafana Tempo v2.6. The parser accepts the subset
below and rejects everything else with a typed error; it never guesses at an
unrecognised construct.

Rejections carry a category, and the category is part of the contract:

| Category | Meaning |
| --- | --- |
| `ParseError::Unsupported` | Valid TraceQL this parser does not implement |
| `ParseError::Syntax` | Malformed input |
| `ParseError::Validation` | Well formed, but the value type or enum keyword does not match the operator or field |

The split matters. A caller writing a structural query needs "not supported",
not "your query is broken", so a deferred construct must never be reported as
malformed. `tests/acceptance_matrix.rs` is the parity table for this, readable
end to end.

## Return type

`parse(&str) -> Result<Query, ParseError>`. `Query` has two variants:

| Variant | Accepts |
| --- | --- |
| `Query::Search(SearchQuery)` | a spanset expression with an optional trailing `\| select(...)` |
| `Query::Metrics(MetricsQuery)` | a spanset expression followed by one metrics function |

A plain selector such as `{ status = error }` is
`Query::Search(SearchQuery { expr: SpansetExpr::Spanset(spanset), select: None })`.
Releases before 0.2.0 returned that `Spanset` directly and rejected everything
else; `tests/corpus.rs` checks that every accepted plain-selector case still
parses to exactly that shape.

## Supported

| Area | Constructs |
| --- | --- |
| Spanset selector | `{}` and a single `{ <field-expr> }` block |
| Scoped attributes | `resource.<name>`, `span.<name>` |
| Intrinsics | `span:name`, `trace:id`, `span:duration`, `trace:duration`, `span:status`, `span:kind`, and the bare nested-set numbers `nestedSetParent`, `nestedSetLeft`, `nestedSetRight` |
| Bare aliases | `name`, `duration`, `status`, `kind` — the unscoped spellings Grafana's Search builder emits, treated as the span-scoped intrinsics |
| Comparisons | `=`, `!=`, `=~`, `!~`, `<`, `<=`, `>`, `>=` |
| Boolean combinations | `&&`, `||` and parentheses, with `&&` binding tighter, and the standalone constants `true` and `false` (`{ true }`) |
| Literals | double-quoted and backtick strings, integers, decimals, durations (`100ms`, `2.5s`), booleans, `nil` (with `=`/`!=` only), and the `status`/`kind` enum keywords quoted or bare (`status = error`, `status = "ok"`) |
| Spanset expressions | parentheses, `\|\|` across blocks, and the `&>>` union-descendant operator; `&>>` binds tighter than `\|\|`, both left-associative |
| Search projection | one trailing `\| select(<field>, …)` over the whole expression, fields kept in order |
| Metrics functions | `rate()`, `rate() by(<field>, …)`, `compare({ … })` and `compare({ … }, <integer from 1 to 1000>)` |

Integer literals are kept exact rather than being routed through a float, so a
64-bit id compared with `=` does not lose precision.

## Regex patterns are not compiled here

`=~` and `!~` store their pattern verbatim. The parser checks only that the
operand is a string; it does not compile the pattern or check it against RE2.
Lookaround, backreferences and other non-RE2 constructs therefore *parse*, and
the caller's regex engine rejects them when it compiles the pattern. This keeps
regex-engine knowledge out of a syntactic parser, at the cost of one extra
failure point for callers that accept untrusted patterns.

## Not supported

| Construct | Result |
| --- | --- |
| Structural operators: `>>`, `<<`, `>`, `<`, `~` and their `!`/`&` forms other than `&>>` | `Unsupported` |
| Spanset `&&` across blocks: `{…} && {…}` | `Unsupported` |
| Nested spanset selectors: `{ { … } }` | `Unsupported` |
| Other metrics functions (`count_over_time`, `quantile_over_time`, …), second-stage functions, and `compare()` start/end arguments | `Unsupported` |
| Other pipeline stages (`\| count() > 2`, a second `\| select(...)`), and a pipeline inside a block or group | `Unsupported` |
| Query hints: `{…} with (most_recent=true)` | `Unsupported` |
| `event.` and `link.` scopes | `Unsupported` |
| Unscoped attributes: `{ service = "x" }` | `Unsupported` |
| Unknown intrinsics: `{ span:foo = "x" }` | `Unsupported` |

A field expression may nest at most `MAX_NESTING_DEPTH` (128) levels. A
parenthesised group costs one level; each `&&`/`||` operator in a chain also
costs one, because the resulting left-deep tree is as deep as the chain is long
and *dropping* it recurses once per node. Beyond the limit the query is a
`Syntax` error, so hostile input cannot exhaust the stack — an overflow would
abort the process rather than fail the query. Spanset expressions draw on the
same budget: a parenthesised spanset group costs three levels, and each `||` or
`&>>` in a chain costs one.

## Test corpus

`tests/corpus/parser_cases.jsonl` holds the compatibility cases, one JSON object
per line: `id`, `query`, `expect` (`accept`, `unsupported`, `syntax` or
`validation`), `source`, `tags` and an optional `error_contains` substring.
Every case must hold; there is no skip or expected-failure list, so a regression
cannot be hidden by reclassifying it. `tests/corpus/MANIFEST.sha256` records the
corpus checksum.

`source` records why a case exists: `tempo_docs` cases exercise syntax described
in public TraceQL documentation, `grafana_search` cases have the shape of
queries the Grafana Search builder produces, and `packdb_regression` cases pin
fixed defects.

## Provenance

Grafana Tempo is licensed AGPL-3.0; this parser is Apache-2.0. It is a
clean-room behavioural implementation: no source file and no test fixture is
copied or mechanically ported from Tempo. The corpus was authored from public
TraceQL documentation and from observed Grafana Search query-builder output.

This was checked, not assumed. Every corpus query longer than 12 characters was
searched for, whitespace-normalised, in Tempo's `pkg/traceql` tree at the
documented commit: none occurs. The Traces Drilldown fixtures in
`tests/drilldown.rs` and the corpus cases tagged `drilldown` are query strings
observed on the wire from the Grafana Tempo datasource plugin, not copied from
any source tree. The handful of queries that do appear in
Tempo's *documentation* are canonical one-line examples of the syntax itself,
such as `{ status = error }`, and are recorded as `tempo_docs`.
