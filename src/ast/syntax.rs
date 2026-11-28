// Copyright 2026 PackDB Contributors
//
// Licensed under the Apache License, Version 2.0

//! Syntax-level AST for the supported TraceQL subset.
//!
//! These types represent the direct output of the parser before any semantic
//! analysis, lowering, or query planning. They map to documented TraceQL
//! grammar productions and carry no evaluation semantics.
//!
//! [`Query`] is the root. A search query is a [`SpansetExpr`] over one or more
//! `{ ... }` blocks ([`Spanset`]) with an optional [`Select`] projection; a
//! plain selector such as `{ status = error }` is a search query whose
//! expression is a single block and which has no projection. A metrics query
//! is a [`SpansetExpr`] input followed by a [`MetricsFunction`].

use std::time::Duration;

/// A parsed TraceQL query.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    /// A search query, including a plain spanset selector.
    Search(SearchQuery),
    /// A metrics query: `<spanset expression> | <function> [by(...)]`.
    Metrics(MetricsQuery),
}

/// A search query: a spanset expression and an optional trailing projection.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchQuery {
    /// The spanset expression that selects spans.
    pub expr: SpansetExpr,
    /// The `| select(...)` stage, when present. It applies to the result of
    /// the whole of `expr`.
    pub select: Option<Select>,
}

/// The `| select(<field>, ...)` search projection: extra span fields to
/// return with every matched span.
#[derive(Debug, Clone, PartialEq)]
pub struct Select {
    /// The projected fields, in query order. Never empty.
    pub fields: Vec<Field>,
}

/// An expression whose operands are whole spansets.
///
/// Parentheses group but leave no node behind: the tree shape records the
/// grouping.
#[derive(Debug, Clone, PartialEq)]
pub enum SpansetExpr {
    /// A single `{ ... }` block.
    Spanset(Spanset),
    /// Two spanset expressions combined by a spanset operator.
    Binary {
        /// The combining operator.
        op: SpansetOp,
        /// The left operand.
        lhs: Box<SpansetExpr>,
        /// The right operand.
        rhs: Box<SpansetExpr>,
    },
}

/// Operators that combine two spanset expressions.
///
/// Precedence, loosest first: `||`, then the structural operators. Both are
/// left-associative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpansetOp {
    /// `||` (spanset union): the spans of either operand, within one trace.
    Union,
    /// `&>>` (union descendant): within one trace, the spans of the left
    /// operand that have a descendant matching the right operand, together
    /// with those descendants.
    UnionDescendant,
}

/// A metrics query: an input spanset expression, one metrics function and its
/// grouping fields.
#[derive(Debug, Clone, PartialEq)]
pub struct MetricsQuery {
    /// The spans the function is computed over.
    pub input: SpansetExpr,
    /// The metrics function and its typed arguments.
    pub function: MetricsFunction,
    /// The `by(<field>, ...)` grouping fields, in query order. Empty without
    /// `by(...)`; always empty for `compare`, which does not accept one.
    pub by: Vec<Field>,
}

/// The supported metrics functions.
#[derive(Debug, Clone, PartialEq)]
pub enum MetricsFunction {
    /// `rate()`: matching spans per second.
    Rate,
    /// `compare({ <selection> }, <limit>)`: attribute-value frequencies of the
    /// spans matching `selection` against the rest of the input's spans.
    Compare {
        /// The spans being compared against the baseline.
        selection: Spanset,
        /// The number of values to keep per attribute, when given. Always
        /// positive. The default when it is absent is the caller's choice.
        limit: Option<u32>,
    },
}

/// A parsed TraceQL spanset filter: the contents of a single `{ ... }` block.
///
/// `{}` (the empty spanset selector) parses to `Spanset { filter: None }` and
/// matches every span.
#[derive(Debug, Clone, PartialEq)]
pub struct Spanset {
    /// The field expression inside the braces, or `None` for `{}`.
    pub filter: Option<FieldExpr>,
}

/// A field expression: a single comparison, a boolean constant, or a boolean
/// combination.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldExpr {
    /// A leaf comparison: `span.http.status_code >= 400`.
    Comparison(Comparison),
    /// A standalone boolean constant: `{ true }` matches every span and
    /// `{ false }` matches none. Grafana's Traces Drilldown emits
    /// `{ nestedSetParent < 0 && true }` as its root-span selector.
    Bool(bool),
    /// A boolean combination: `<lhs> && <rhs>` or `<lhs> || <rhs>`.
    Binary {
        /// The combining operator.
        op: BoolOp,
        /// The left operand.
        lhs: Box<FieldExpr>,
        /// The right operand.
        rhs: Box<FieldExpr>,
    },
}

/// Boolean combination operators within a spanset filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolOp {
    /// `&&`
    And,
    /// `||`
    Or,
}

/// A single comparison between a field and a literal value.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The attribute or intrinsic being compared.
    pub field: Field,
    /// The comparison operator.
    pub op: ComparisonOp,
    /// The literal the field is compared against.
    pub value: Value,
}

/// The left-hand side of a comparison: a scoped attribute or an intrinsic.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    /// A scoped attribute: `resource.<name>` or `span.<name>`.
    Attribute {
        /// Whether the attribute is `resource`- or `span`-scoped.
        scope: AttributeScope,
        /// The attribute name after the scope, e.g. `http.status_code`.
        name: String,
    },
    /// A built-in intrinsic field (`span:name`, `trace:id`, ...).
    Intrinsic(Intrinsic),
}

/// Attribute scope prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeScope {
    /// `resource.<name>`
    Resource,
    /// `span.<name>`
    Span,
}

/// Supported TraceQL intrinsic fields.
///
/// Grafana's Search query builder emits the unscoped spellings `name`,
/// `duration`, `status`, and `kind`; these are accepted as aliases of the
/// span-scoped intrinsics. `SpanName`/`SpanDuration` therefore
/// cover both `name` and `span:name`, etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intrinsic {
    /// `name` / `span:name`
    SpanName,
    /// `trace:id`
    TraceId,
    /// `duration` / `span:duration`
    SpanDuration,
    /// `trace:duration`
    TraceDuration,
    /// `status` / `span:status`
    SpanStatus,
    /// `kind` / `span:kind`
    SpanKind,
    /// `nestedSetParent`: the nested-set number of the span's parent. A root
    /// span has a negative value, so `nestedSetParent < 0` selects roots.
    NestedSetParent,
    /// `nestedSetLeft`: the span's left nested-set number. A span's
    /// descendants have left numbers strictly between its left and right.
    NestedSetLeft,
    /// `nestedSetRight`: the span's right nested-set number.
    NestedSetRight,
}

/// Comparison operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonOp {
    /// `=`
    Eq,
    /// `!=`
    Ne,
    /// `=~` (regex match)
    Re,
    /// `!~` (regex non-match)
    Nre,
    /// `>`
    Gt,
    /// `>=`
    Gte,
    /// `<`
    Lt,
    /// `<=`
    Lte,
}

impl ComparisonOp {
    /// Returns `true` for the ordering operators (`< <= > >=`), which require a
    /// numeric or duration right-hand side.
    pub fn is_ordering(self) -> bool {
        matches!(self, Self::Gt | Self::Gte | Self::Lt | Self::Lte)
    }

    /// Returns `true` for the regex operators (`=~`, `!~`), which require a
    /// string right-hand side.
    pub fn is_regex(self) -> bool {
        matches!(self, Self::Re | Self::Nre)
    }
}

/// A literal value on the right-hand side of a comparison.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A quoted string literal: `"api"`.
    String(String),
    /// An integral numeric literal: `500`, `-3`, `9007199254740993`. Kept as
    /// `i64` (not folded into [`Value::Number`]) so a comparison against a large
    /// integer attribute stays exact — `f64` would round values above `2^53`.
    Integer(i64),
    /// A non-integral numeric literal: `0.5`, `1e3`.
    Number(f64),
    /// A duration literal: `100ms`, `1s`.
    Duration(Duration),
    /// A boolean literal: `true`, `false`.
    Bool(bool),
    /// A span-status enum literal: `status = error`.
    Status(StatusValue),
    /// A span-kind enum literal: `kind = server`.
    Kind(KindValue),
    /// The `nil` literal. `<field> != nil` tests that the field is present and
    /// `<field> = nil` that it is absent; no other operator accepts it.
    Nil,
}

/// Span-status enum values (`status = ok | error | unset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusValue {
    /// `unset`: no status was recorded.
    Unset,
    /// `ok`: the span completed successfully.
    Ok,
    /// `error`: the span failed.
    Error,
}

impl StatusValue {
    /// Parse a status enum keyword. Returns `None` for unknown values.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unset" => Some(Self::Unset),
            "ok" => Some(Self::Ok),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    /// The set of accepted status keywords, for error messages.
    pub const KEYWORDS: &'static [&'static str] = &["ok", "error", "unset"];
}

/// Span-kind enum values (`kind = server | client | ...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindValue {
    /// `unspecified`: no kind was recorded.
    Unspecified,
    /// `internal`: work inside a service, with no remote peer.
    Internal,
    /// `server`: handling an inbound request.
    Server,
    /// `client`: issuing an outbound request.
    Client,
    /// `producer`: publishing a message.
    Producer,
    /// `consumer`: receiving a message.
    Consumer,
}

impl KindValue {
    /// Parse a kind enum keyword. Returns `None` for unknown values.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "unspecified" => Some(Self::Unspecified),
            "internal" => Some(Self::Internal),
            "server" => Some(Self::Server),
            "client" => Some(Self::Client),
            "producer" => Some(Self::Producer),
            "consumer" => Some(Self::Consumer),
            _ => None,
        }
    }

    /// The set of accepted kind keywords, for error messages.
    pub const KEYWORDS: &'static [&'static str] = &[
        "unspecified",
        "internal",
        "server",
        "client",
        "producer",
        "consumer",
    ];
}
