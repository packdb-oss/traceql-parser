// Copyright 2026 PackDB Contributors
//
// Licensed under the Apache License, Version 2.0

//! Grafana Traces Drilldown query fixtures.
//!
//! The three fixture queries are the exact strings the Grafana Tempo
//! datasource plugin 13.5.0 sent from the Traces Drilldown Breakdown,
//! Comparison and Service structure tabs, captured from browser requests.
//! Each is asserted down to its full AST, so a regression in grouping,
//! precedence or projection order fails here rather than in a consumer.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use packdb_traceql_parser::ast::syntax::{
    AttributeScope, BoolOp, Comparison, ComparisonOp, Field, FieldExpr, Intrinsic, KindValue,
    MetricsFunction, MetricsQuery, Query, SearchQuery, Select, Spanset, SpansetExpr, SpansetOp,
    StatusValue, Value,
};
use packdb_traceql_parser::{ParseError, parse};

/// Breakdown tab, `GET /api/metrics/query_range`.
const BREAKDOWN: &str = "{nestedSetParent<0 && true && resource.service.name != nil} | rate() by(resource.service.name)";
/// Comparison tab, `GET /api/metrics/query_range`.
const COMPARISON: &str = "{nestedSetParent<0 && true} | compare({status = error}, 10)";
/// Service structure tab, `GET /api/search` (`q`).
const SERVICE_STRUCTURE: &str = "({nestedSetParent<0 && true } &>> { kind = server }) || ({nestedSetParent<0 && true }) | select(status, resource.service.name, name, nestedSetParent, nestedSetLeft, nestedSetRight)";

// ---------------------------------------------------------------------------
// AST builders
// ---------------------------------------------------------------------------

fn service_name() -> Field {
    Field::Attribute {
        scope: AttributeScope::Resource,
        name: "service.name".to_string(),
    }
}

fn span_attr(name: &str) -> Field {
    Field::Attribute {
        scope: AttributeScope::Span,
        name: name.to_string(),
    }
}

fn cmp(field: Field, op: ComparisonOp, value: Value) -> FieldExpr {
    FieldExpr::Comparison(Comparison { field, op, value })
}

fn and(lhs: FieldExpr, rhs: FieldExpr) -> FieldExpr {
    FieldExpr::Binary {
        op: BoolOp::And,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }
}

fn spanset(filter: FieldExpr) -> SpansetExpr {
    SpansetExpr::Spanset(Spanset {
        filter: Some(filter),
    })
}

fn binary(op: SpansetOp, lhs: SpansetExpr, rhs: SpansetExpr) -> SpansetExpr {
    SpansetExpr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    }
}

/// `nestedSetParent<0 && true`: the root-span filter every tab starts from.
fn root_filter() -> FieldExpr {
    and(
        cmp(
            Field::Intrinsic(Intrinsic::NestedSetParent),
            ComparisonOp::Lt,
            Value::Integer(0),
        ),
        FieldExpr::Bool(true),
    )
}

fn search(query: &str) -> SearchQuery {
    match parse(query) {
        Ok(Query::Search(search)) => search,
        other => panic!("{query}: expected a search query, got {other:?}"),
    }
}

fn metrics(query: &str) -> MetricsQuery {
    match parse(query) {
        Ok(Query::Metrics(metrics)) => metrics,
        other => panic!("{query}: expected a metrics query, got {other:?}"),
    }
}

/// The spanset of a plain selector: a search over one block, no projection.
fn selector(query: &str) -> Spanset {
    match search(query) {
        SearchQuery {
            expr: SpansetExpr::Spanset(spanset),
            select: None,
        } => spanset,
        other => panic!("{query}: expected a plain selector, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// The three fixtures
// ---------------------------------------------------------------------------

#[test]
fn breakdown_rate_by_service() {
    // `&&` is left-associative: ((parent < 0 && true) && service != nil).
    let expected = Query::Metrics(MetricsQuery {
        input: spanset(and(
            root_filter(),
            cmp(service_name(), ComparisonOp::Ne, Value::Nil),
        )),
        function: MetricsFunction::Rate,
        by: vec![service_name()],
    });
    assert_eq!(parse(BREAKDOWN).unwrap(), expected);
}

#[test]
fn comparison_against_error_spans() {
    let expected = Query::Metrics(MetricsQuery {
        input: spanset(root_filter()),
        function: MetricsFunction::Compare {
            selection: Spanset {
                filter: Some(cmp(
                    Field::Intrinsic(Intrinsic::SpanStatus),
                    ComparisonOp::Eq,
                    Value::Status(StatusValue::Error),
                )),
            },
            limit: Some(10),
        },
        by: vec![],
    });
    assert_eq!(parse(COMPARISON).unwrap(), expected);
}

#[test]
fn service_structure_union_with_projection() {
    let server = cmp(
        Field::Intrinsic(Intrinsic::SpanKind),
        ComparisonOp::Eq,
        Value::Kind(KindValue::Server),
    );
    // `&>>` belongs to the left branch of the union, and `select` projects
    // over the whole union.
    let expected = Query::Search(SearchQuery {
        expr: binary(
            SpansetOp::Union,
            binary(
                SpansetOp::UnionDescendant,
                spanset(root_filter()),
                spanset(server),
            ),
            spanset(root_filter()),
        ),
        select: Some(Select {
            fields: vec![
                Field::Intrinsic(Intrinsic::SpanStatus),
                service_name(),
                Field::Intrinsic(Intrinsic::SpanName),
                Field::Intrinsic(Intrinsic::NestedSetParent),
                Field::Intrinsic(Intrinsic::NestedSetLeft),
                Field::Intrinsic(Intrinsic::NestedSetRight),
            ],
        }),
    });
    let parsed = parse(SERVICE_STRUCTURE).unwrap();
    assert_eq!(parsed, expected);
    let Query::Search(SearchQuery {
        select: Some(select),
        ..
    }) = parsed
    else {
        panic!("expected a projection");
    };
    assert_eq!(select.fields.len(), 6);
}

// ---------------------------------------------------------------------------
// Plain selectors
// ---------------------------------------------------------------------------

#[test]
fn plain_selector_is_a_search_over_one_spanset() {
    assert_eq!(
        parse("{}").unwrap(),
        Query::Search(SearchQuery {
            expr: SpansetExpr::Spanset(Spanset { filter: None }),
            select: None,
        })
    );
    assert_eq!(
        selector(r#"{ resource.service.name = "api" }"#).filter,
        Some(cmp(
            service_name(),
            ComparisonOp::Eq,
            Value::String("api".to_string())
        ))
    );
}

// ---------------------------------------------------------------------------
// Field-level additions
// ---------------------------------------------------------------------------

#[test]
fn nested_set_intrinsics_parse() {
    for (name, intrinsic) in [
        ("nestedSetParent", Intrinsic::NestedSetParent),
        ("nestedSetLeft", Intrinsic::NestedSetLeft),
        ("nestedSetRight", Intrinsic::NestedSetRight),
    ] {
        assert_eq!(
            selector(&format!("{{ {name} >= 3 }}")).filter,
            Some(cmp(
                Field::Intrinsic(intrinsic),
                ComparisonOp::Gte,
                Value::Integer(3)
            ))
        );
    }
}

#[test]
fn standalone_booleans_parse() {
    assert_eq!(selector("{ true }").filter, Some(FieldExpr::Bool(true)));
    assert_eq!(selector("{false}").filter, Some(FieldExpr::Bool(false)));
    assert_eq!(
        selector("{ (true) || span.a = 1 }").filter,
        Some(FieldExpr::Binary {
            op: BoolOp::Or,
            lhs: Box::new(FieldExpr::Bool(true)),
            rhs: Box::new(cmp(span_attr("a"), ComparisonOp::Eq, Value::Integer(1))),
        })
    );
    // A boolean is still a value on the right of a comparison.
    assert_eq!(
        selector("{ span.ok = true }").filter,
        Some(cmp(span_attr("ok"), ComparisonOp::Eq, Value::Bool(true)))
    );
    // A constant cannot be compared.
    assert!(matches!(parse("{ true = 1 }"), Err(ParseError::Syntax(_))));
    // An identifier that merely starts with the keyword is not the keyword.
    assert!(matches!(
        parse("{ trueish = 1 }"),
        Err(ParseError::Unsupported(_))
    ));
}

#[test]
fn nil_literal_parses_for_equality_only() {
    for (query, op) in [
        ("{ resource.service.name != nil }", ComparisonOp::Ne),
        ("{ span.http.route = nil }", ComparisonOp::Eq),
        ("{ status != nil }", ComparisonOp::Ne),
        ("{ kind = nil }", ComparisonOp::Eq),
    ] {
        let Some(FieldExpr::Comparison(c)) = selector(query).filter else {
            panic!("{query}: expected a comparison");
        };
        assert_eq!((c.op, c.value), (op, Value::Nil), "{query}");
    }
    for query in [
        "{ span.a > nil }",
        "{ span.a <= nil }",
        "{ span.a =~ nil }",
        "{ span.a !~ nil }",
    ] {
        assert!(
            matches!(parse(query), Err(ParseError::Validation(_))),
            "{query}"
        );
    }
    // Quoted, it is a string, not the keyword.
    let Some(FieldExpr::Comparison(c)) = selector(r#"{ span.a = "nil" }"#).filter else {
        panic!("expected a comparison");
    };
    assert_eq!(c.value, Value::String("nil".to_string()));
}

// ---------------------------------------------------------------------------
// Search: spanset expressions and select
// ---------------------------------------------------------------------------

#[test]
fn union_descendant_binds_tighter_than_union() {
    // a &>> b || c  ==>  Union(UnionDescendant(a, b), c)
    let query = search("{ span.a = 1 } &>> { span.b = 2 } || { span.c = 3 }");
    let SpansetExpr::Binary {
        op: SpansetOp::Union,
        lhs,
        ..
    } = query.expr
    else {
        panic!("expected a top-level union, got {:?}", query.expr);
    };
    assert!(matches!(
        *lhs,
        SpansetExpr::Binary {
            op: SpansetOp::UnionDescendant,
            ..
        }
    ));

    // a || b &>> c  ==>  Union(a, UnionDescendant(b, c))
    let query = search("{ span.a = 1 } || { span.b = 2 } &>> { span.c = 3 }");
    let SpansetExpr::Binary {
        op: SpansetOp::Union,
        rhs,
        ..
    } = query.expr
    else {
        panic!("expected a top-level union, got {:?}", query.expr);
    };
    assert!(matches!(
        *rhs,
        SpansetExpr::Binary {
            op: SpansetOp::UnionDescendant,
            ..
        }
    ));
}

#[test]
fn parentheses_group_spanset_expressions() {
    // a &>> (b || c)
    let query = search("{ span.a = 1 } &>> ({ span.b = 2 } || { span.c = 3 })");
    let SpansetExpr::Binary {
        op: SpansetOp::UnionDescendant,
        rhs,
        ..
    } = query.expr
    else {
        panic!(
            "expected a top-level union descendant, got {:?}",
            query.expr
        );
    };
    assert!(matches!(
        *rhs,
        SpansetExpr::Binary {
            op: SpansetOp::Union,
            ..
        }
    ));
    // Redundant parentheses leave no node.
    assert_eq!(
        parse("(({ span.a = 1 }))").unwrap(),
        parse("{ span.a = 1 }").unwrap()
    );
}

#[test]
fn operators_are_left_associative() {
    let SpansetExpr::Binary { lhs, rhs, .. } = search("{} || {} || {}").expr else {
        panic!("expected a binary expression");
    };
    assert!(matches!(*lhs, SpansetExpr::Binary { .. }));
    assert!(matches!(*rhs, SpansetExpr::Spanset(_)));
}

#[test]
fn select_without_combination() {
    let query = search("{ status = error } | select( span.http.route , duration )");
    assert_eq!(
        query.select,
        Some(Select {
            fields: vec![
                span_attr("http.route"),
                Field::Intrinsic(Intrinsic::SpanDuration),
            ]
        })
    );
}

#[test]
fn unsupported_constructs() {
    for query in [
        // Spanset `&&` and the other structural operators stay out of scope.
        "{ span.a = 1 } && { span.b = 2 }",
        "({ span.a = 1 } && { span.b = 2 })",
        "{ span.a = 1 } >> { span.b = 2 }",
        "{ span.a = 1 } > { span.b = 2 }",
        "{ span.a = 1 } &<< { span.b = 2 }",
        "{ span.a = 1 } !>> { span.b = 2 }",
        "{ span.a = 1 } ~ { span.b = 2 }",
        // Pipeline stages other than one select or one metrics function.
        "{ span.a = 1 } | count() > 2",
        "{ span.a = 1 } | select(name) | select(status)",
        "({ span.a = 1 } | select(name))",
        "{ span.a = 1 } with (most_recent=true)",
        "{ span.a = 1 } | select(name) with (most_recent=true)",
        "{ event.name = \"x\" } | select(name)",
        "{ span.a = 1 } | select(event.name)",
        // Metrics outside the subset.
        "{} | count_over_time()",
        "{} | quantile_over_time(duration, .99)",
        "{} | histogram_over_time(duration)",
        "{} | rate() | topk(5)",
        "{} | rate() with (sample=true)",
        "{} | compare({ status = error }, 10, 1700000000000000000, 1700000003600000000)",
        "{} | compare({ status = error }, 10) by (name)",
        "{} && {} | rate()",
    ] {
        let err = parse(query).unwrap_err();
        assert!(
            matches!(err, ParseError::Unsupported(_)),
            "{query}: expected Unsupported, got {err:?}"
        );
    }
}

#[test]
fn malformed_queries() {
    for query in [
        "",
        "(",
        "({ span.a = 1 }",
        "{ span.a = 1 })",
        "{ span.a = 1 } ||",
        "{ span.a = 1 } &>>",
        "|| { span.a = 1 }",
        "{ span.a = 1 } |",
        "{ span.a = 1 } | select",
        "{ span.a = 1 } | select()",
        "{ span.a = 1 } | select(name,)",
        "{ span.a = 1 } | select(name status)",
        "{ span.a = 1 } | select(name",
        "( span.a = 1 )",
        "{ span.a = 1 } { span.b = 2 }",
        "{} | rate",
        "{} | rate(name)",
        "{} | rate() by",
        "{} | rate() by ()",
        "{} | rate() by (name",
        "{} | rate() extra",
        "{} | compare",
        "{} | compare()",
        "{} | compare(status = error)",
        "{} | compare({ status = error }",
        "{} | compare({ status = error }, ten)",
        "{} | compare({ status = error }, 1.5)",
    ] {
        let err = parse(query).unwrap_err();
        assert!(
            matches!(err, ParseError::Syntax(_)),
            "{query:?}: expected Syntax, got {err:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

#[test]
fn rate_forms() {
    for (query, by) in [
        ("{} | rate()", vec![]),
        ("{} | rate ( )", vec![]),
        (
            "{} | rate() by (resource.service.name, span:name)",
            vec![service_name(), Field::Intrinsic(Intrinsic::SpanName)],
        ),
    ] {
        let query = metrics(query);
        assert_eq!((query.function, query.by), (MetricsFunction::Rate, by));
    }
}

#[test]
fn compare_limit_is_optional_and_bounded() {
    let MetricsFunction::Compare { limit, .. } =
        metrics("{} | compare({ status = error })").function
    else {
        panic!("expected compare");
    };
    assert_eq!(limit, None);
    for expected in [1, 1000] {
        let query = format!("{{}} | compare({{ status = error }}, {expected})");
        assert!(matches!(metrics(&query).function,
            MetricsFunction::Compare { limit: Some(n), .. } if n == expected));
    }

    for query in [
        "{} | compare({ status = error }, 0)",
        "{} | compare({ status = error }, -1)",
        "{} | compare({ status = error }, 1001)",
        "{} | compare({ status = error }, 99999999999)",
    ] {
        assert!(
            matches!(parse(query), Err(ParseError::Validation(_))),
            "{query}"
        );
    }
}

#[test]
fn metrics_input_may_be_a_spanset_expression() {
    assert!(matches!(
        metrics("({ span.a = 1 } || { span.b = 2 }) | rate()").input,
        SpansetExpr::Binary {
            op: SpansetOp::Union,
            ..
        }
    ));
}

/// The shared nesting budget bounds spanset-level grouping and chains too.
#[test]
fn spanset_nesting_is_bounded() {
    let deep_parens = format!("{}{{}}{}", "(".repeat(10_000), ")".repeat(10_000));
    let long_union = format!("{{}}{}", " || {}".repeat(10_000));
    let long_descendants = format!("{{}}{}", " &>> {}".repeat(10_000));
    for query in [deep_parens, long_union, long_descendants] {
        std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(move || {
                for q in [query.clone(), format!("{query} | rate()")] {
                    assert!(
                        matches!(parse(&q), Err(ParseError::Syntax(ref m)) if m.contains("maximum depth"))
                    );
                }
            })
            .unwrap()
            .join()
            .expect("parser overflowed its stack");
    }
    assert!(parse(&format!("{{}}{}", " || {}".repeat(32))).is_ok());
}
