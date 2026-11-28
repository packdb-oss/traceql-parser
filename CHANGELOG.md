# Changelog

## 0.2.0

Breaking: `parse` now returns a typed query instead of a single spanset.

| | Signature |
| --- | --- |
| 0.1.x | `parse(&str) -> Result<ast::syntax::Spanset, ParseError>` |
| 0.2.0 | `parse(&str) -> Result<ast::syntax::Query, ParseError>` |

- `Query::Search(SearchQuery)` holds a `SpansetExpr` and an optional `Select`
  projection. `SpansetExpr` is a single `Spanset` or a binary `||` (spanset
  union) or `&>>` (union descendant) node; parentheses group without adding a
  node. A plain selector is a search over one `Spanset` with no projection.
- `Query::Metrics(MetricsQuery)` holds the input `SpansetExpr`, a
  `MetricsFunction` (`Rate`, or `Compare` with its selection and optional
  limit) and the `by(...)` grouping fields.
- New intrinsics `nestedSetParent`, `nestedSetLeft` and `nestedSetRight`, the
  standalone `true`/`false` constants (`FieldExpr::Bool`) and the `nil`
  literal (`Value::Nil`, `=`/`!=` only). `FieldExpr`, `Intrinsic` and `Value`
  gain variants, so exhaustive matches over them must handle the new cases.
- Newly accepted: grouping, `||` across blocks, `&>>`, one trailing
  `| select(...)`, `| rate()` with optional `by(...)`, and
  `| compare({ … }, N)`. Still `Unsupported`: spanset `&&`, the other
  structural operators, other metrics functions and pipeline stages, and hints.
- Error changes: a query starting with `(` was a `Syntax` error and now parses
  (or reports why its group is invalid); `{ … } |` with no stage is now
  `Syntax`; an unknown pipeline stage is reported as such rather than as a
  metrics pipe.

Migrating a caller that accepts only selectors:

```rust
use packdb_traceql_parser::ast::syntax::{Query, SearchQuery, Spanset, SpansetExpr};
use packdb_traceql_parser::{ParseError, parse};

fn selector(query: &str) -> Result<Spanset, ParseError> {
    match parse(query)? {
        Query::Search(SearchQuery {
            expr: SpansetExpr::Spanset(spanset),
            select: None,
        }) => Ok(spanset),
        _ => Err(ParseError::Unsupported(
            "only a single spanset selector is supported here".to_string(),
        )),
    }
}
```

## 0.1.2

- Replace the LICENSE file with the verbatim Apache License 2.0 text. Earlier
  releases shipped an altered text: the Trademarks clause (section 6) was
  missing, sections 7 to 9 were renumbered 6 to 8, the copyright grant wording
  differed, and section 9 was retitled. The crate's licensing (Apache-2.0, as
  declared in `Cargo.toml` and the source headers) is unchanged. Earlier
  release archives keep their original text; this release supersedes them.

## 0.1.1

First release as a standalone crate.

- TraceQL parser covering the constructs in COMPATIBILITY.md, with the
  rejection category (`Unsupported` / `Syntax` / `Validation`) as part of the
  contract.
- Nesting depth is bounded by `MAX_NESTING_DEPTH`; deeper input returns
  `ParseError::Syntax` instead of overflowing the stack.
- Compatibility corpus, acceptance/rejection matrix and adversarial input tests.
