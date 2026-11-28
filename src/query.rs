// Copyright 2026 PackDB Contributors
//
// Licensed under the Apache License, Version 2.0

//! Query-level parsing: the [`parse`] entry point, spanset expressions, the
//! search projection stage and metrics functions.
//!
//! Grammar, loosest binding first:
//!
//! ```text
//! query    := union [ '|' stage ]
//! stage    := 'select' '(' fields ')'
//!           | 'rate' '(' ')' [ 'by' '(' fields ')' ]
//!           | 'compare' '(' spanset [ ',' integer ] ')'
//! union    := chain { '||' chain }
//! chain    := primary { '&>>' primary }
//! primary  := spanset | '(' union ')'
//! fields   := field { ',' field }
//! ```
//!
//! Other spanset operators (`&&` across blocks and the remaining structural
//! operators), further pipeline stages, other metrics functions and hints are
//! valid TraceQL outside the subset and are rejected as
//! [`ParseError::Unsupported`].

use crate::ast::syntax::{
    Field, MetricsFunction, MetricsQuery, Query, SearchQuery, Select, SpansetExpr, SpansetOp,
};
use crate::error::ParseError;
use crate::parser::{
    NestingGuard, classify_trailing, parse_field, parse_spanset_block, pipeline_stage_name, preview,
};

/// Metrics functions Tempo documents that this crate does not implement.
const UNSUPPORTED_METRICS_FUNCTIONS: &[&str] = &[
    "count_over_time",
    "sum_over_time",
    "min_over_time",
    "max_over_time",
    "avg_over_time",
    "quantile_over_time",
    "histogram_over_time",
];

/// Parse a TraceQL query into a [`Query`].
///
/// A plain selector such as `{ status = error }` parses to a
/// [`Query::Search`] whose expression is a single [`SpansetExpr::Spanset`] and
/// whose `select` is `None`.
///
/// # Errors
///
/// Returns [`ParseError::Syntax`] for malformed input,
/// [`ParseError::Unsupported`] for valid TraceQL outside the supported subset,
/// and [`ParseError::Validation`] for a comparison whose value type does not
/// match its operator or a `compare()` limit outside 1..=1000.
pub fn parse(input: &str) -> Result<Query, ParseError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ParseError::Syntax("empty query".to_string()));
    }

    let (expr, rest) = parse_union(trimmed)?;
    let rest = rest.trim();
    if rest.is_empty() {
        return Ok(Query::Search(SearchQuery { expr, select: None }));
    }

    let Some(stage) = rest.strip_prefix('|') else {
        return Err(classify_trailing(rest));
    };
    let stage = stage.trim_start();
    let name = pipeline_stage_name(stage);
    let after_name = stage.get(name.len()..).unwrap_or("").trim_start();

    match name {
        "" => Err(ParseError::Syntax(format!(
            "expected a pipeline stage after '|', got: '{}'",
            preview(stage)
        ))),
        "select" => {
            let (fields, after) = parse_field_list(after_name, "select")?;
            check_query_end(
                after,
                "a search query has at most one '| select(...)' stage",
            )?;
            Ok(Query::Search(SearchQuery {
                expr,
                select: Some(Select { fields }),
            }))
        }
        "rate" => {
            let after_args = after_name.strip_prefix('(').map(str::trim_start);
            let Some(after_close) = after_args.and_then(|a| a.strip_prefix(')')) else {
                return Err(ParseError::Syntax(
                    "rate() takes no arguments: expected 'rate()'".to_string(),
                ));
            };
            let (by, after) = parse_optional_by(after_close)?;
            metrics(expr, MetricsFunction::Rate, by, after)
        }
        "compare" => {
            let (function, after) = parse_compare(after_name)?;
            metrics(expr, function, Vec::new(), after)
        }
        _ if UNSUPPORTED_METRICS_FUNCTIONS.contains(&name) => Err(ParseError::Unsupported(
            format!("metrics function '{name}' is not supported"),
        )),
        _ => Err(ParseError::Unsupported(format!(
            "pipeline stage '{}' is not supported",
            preview(stage)
        ))),
    }
}

/// Build a metrics query once the rest of the input is known to be empty.
fn metrics(
    input: SpansetExpr,
    function: MetricsFunction,
    by: Vec<Field>,
    after: &str,
) -> Result<Query, ParseError> {
    check_query_end(
        after,
        "second-stage metrics functions ('| ... | ...') are not supported",
    )?;
    Ok(Query::Metrics(MetricsQuery {
        input,
        function,
        by,
    }))
}

/// Parse `compare(` arguments: `({ ... } [, <limit>])`. `input` starts at the
/// opening parenthesis.
fn parse_compare(input: &str) -> Result<(MetricsFunction, &str), ParseError> {
    let args = input
        .strip_prefix('(')
        .ok_or_else(|| ParseError::Syntax("expected '(' after 'compare'".to_string()))?;
    let args = args.trim_start();
    if !args.starts_with('{') {
        return Err(ParseError::Syntax(
            "compare() takes a spanset selector as its first argument".to_string(),
        ));
    }
    let (selection, rest) = parse_spanset_block(args)?;
    let mut rest = rest.trim_start();

    let mut limit = None;
    if let Some(after_comma) = rest.strip_prefix(',') {
        let after_comma = after_comma.trim_start();
        let end = after_comma
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.' | '_')))
            .unwrap_or(after_comma.len());
        let token = after_comma.get(..end).unwrap_or("");
        let value: i64 = token.parse().map_err(|_| {
            ParseError::Syntax(format!(
                "compare() limit must be an integer, got: '{}'",
                preview(token)
            ))
        })?;
        let value = u32::try_from(value)
            .ok()
            .filter(|limit| (1..=1000).contains(limit))
            .ok_or_else(|| {
                ParseError::Validation(format!(
                    "compare() limit must be an integer between 1 and 1000, got {value}"
                ))
            })?;
        limit = Some(value);
        rest = after_comma.get(end..).unwrap_or("").trim_start();
        if rest.starts_with(',') {
            return Err(ParseError::Unsupported(
                "compare() start and end arguments are not supported".to_string(),
            ));
        }
    }

    let after = rest
        .strip_prefix(')')
        .ok_or_else(|| ParseError::Syntax("missing closing ')' for compare()".to_string()))?;
    if starts_with_keyword(after.trim_start(), "by") {
        return Err(ParseError::Unsupported(
            "by() is not supported with compare()".to_string(),
        ));
    }
    Ok((MetricsFunction::Compare { selection, limit }, after))
}

/// Parse an optional `by(<field>, ...)` clause.
fn parse_optional_by(input: &str) -> Result<(Vec<Field>, &str), ParseError> {
    let trimmed = input.trim_start();
    if !starts_with_keyword(trimmed, "by") {
        return Ok((Vec::new(), input));
    }
    parse_field_list(trimmed.get(2..).unwrap_or(""), "by")
}

/// `true` when `input` starts with `keyword` as a whole word.
fn starts_with_keyword(input: &str, keyword: &str) -> bool {
    input
        .strip_prefix(keyword)
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
}

/// Parse a parenthesized, comma-separated, non-empty field list such as
/// `(status, resource.service.name)`. `what` names the clause for errors.
fn parse_field_list<'a>(input: &'a str, what: &str) -> Result<(Vec<Field>, &'a str), ParseError> {
    let mut rest = input
        .trim_start()
        .strip_prefix('(')
        .ok_or_else(|| ParseError::Syntax(format!("expected '(' after '{what}'")))?;
    if rest.trim_start().starts_with(')') {
        return Err(ParseError::Syntax(format!(
            "{what}() requires at least one field"
        )));
    }

    let mut fields = Vec::new();
    loop {
        let (field, after) = parse_field(rest)?;
        fields.push(field);
        let after = after.trim_start();
        if let Some(next) = after.strip_prefix(',') {
            rest = next;
        } else if let Some(end) = after.strip_prefix(')') {
            return Ok((fields, end));
        } else {
            return Err(ParseError::Syntax(format!(
                "expected ',' or ')' in {what}(), got: '{}'",
                preview(after)
            )));
        }
    }
}

/// Require the end of the query after its last supported stage.
fn check_query_end(rest: &str, extra_stage: &str) -> Result<(), ParseError> {
    let rest = rest.trim();
    if rest.is_empty() {
        return Ok(());
    }
    if rest.starts_with('|') {
        return Err(ParseError::Unsupported(extra_stage.to_string()));
    }
    Err(classify_trailing(rest))
}

// ===========================================================================
// Spanset expressions
// ===========================================================================

/// `union := chain { '||' chain }`
fn parse_union(input: &str) -> Result<(SpansetExpr, &str), ParseError> {
    let mut nesting = NestingGuard::enter()?;
    let (mut lhs, mut rest) = parse_chain(input)?;
    while let Some(after_op) = rest.trim_start().strip_prefix("||") {
        // Each fold deepens the left-deep tree by one level; dropping it
        // recurses once per level, so it costs budget like a frame.
        nesting.descend()?;
        let (rhs, after_rhs) = parse_chain(after_op)?;
        lhs = SpansetExpr::Binary {
            op: SpansetOp::Union,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        };
        rest = after_rhs;
    }
    Ok((lhs, rest))
}

/// `chain := primary { '&>>' primary }`
fn parse_chain(input: &str) -> Result<(SpansetExpr, &str), ParseError> {
    let mut nesting = NestingGuard::enter()?;
    let (mut lhs, mut rest) = parse_primary(input)?;
    while let Some(after_op) = rest.trim_start().strip_prefix("&>>") {
        nesting.descend()?;
        let (rhs, after_rhs) = parse_primary(after_op)?;
        lhs = SpansetExpr::Binary {
            op: SpansetOp::UnionDescendant,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        };
        rest = after_rhs;
    }
    Ok((lhs, rest))
}

/// `primary := spanset | '(' union ')'`
fn parse_primary(input: &str) -> Result<(SpansetExpr, &str), ParseError> {
    let _nesting = NestingGuard::enter()?;
    let input = input.trim_start();

    if let Some(after_open) = input.strip_prefix('(') {
        let (expr, rest) = parse_union(after_open)?;
        let rest = rest.trim_start();
        return match rest.strip_prefix(')') {
            Some(after_close) => Ok((expr, after_close)),
            None if rest.is_empty() => Err(ParseError::Syntax(
                "missing closing ')' for grouped spanset expression".to_string(),
            )),
            // An operator here is one the grammar does not combine (`&&`, a
            // structural form, a pipeline inside the group); classify it
            // rather than report a missing `)`.
            None => Err(classify_trailing(rest)),
        };
    }

    if input.starts_with('{') {
        let (spanset, rest) = parse_spanset_block(input)?;
        return Ok((SpansetExpr::Spanset(spanset), rest));
    }

    if input.is_empty() {
        return Err(ParseError::Syntax(
            "expected a spanset selector after an operator".to_string(),
        ));
    }
    Err(ParseError::Syntax(format!(
        "expected '{{' to start a spanset selector, got: '{}'",
        preview(input)
    )))
}
