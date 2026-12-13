//! The closed language model of packages/contracts/src/release-query/model.ts: policy limits, rejection reasons,
//! and the internal AST (`erden.release-query-ast/v1`).

/// The policy limits the parser enforces (`RELEASE_QUERY_LIMITS` and `RELEASE_QUERY_ENGINE_LIMITS`).
pub mod limits {
    pub const MAX_QUERY_BYTES: usize = 8_192;
    pub const MAX_TOKENS: usize = 2_048;
    pub const MAX_AST_NODES: usize = 1_024;
    pub const MAX_GROUP_DEPTH: usize = 8;
    pub const MAX_EXPRESSION_DEPTH: usize = 16;
    pub const MAX_TRIPLE_PATTERNS: usize = 64;
    pub const MAX_OPTIONAL: usize = 16;
    pub const MAX_UNION_BRANCHES: usize = 16;
    pub const MAX_MINUS: usize = 16;
    pub const MAX_FILTER_BIND: usize = 32;
    pub const MAX_VALUES_VARIABLES: usize = 8;
    pub const MAX_VALUES_ROWS: usize = 128;
    pub const MAX_VARIABLES: usize = 64;
    pub const MAX_PROJECTION: usize = 32;
    pub const MAX_PREFIXES: usize = 32;
    pub const MAX_GROUP_KEYS: usize = 8;
    pub const MAX_ORDER_KEYS: usize = 8;
    pub const MAX_FUNCTION_ARGUMENTS: usize = 8;
    pub const MAX_PATH_IRIS: usize = 8;
    pub const MAX_PATH_DEPTH: usize = 4;
    pub const MAX_IRI_BYTES: usize = 4_096;
    pub const MAX_LITERAL_BYTES: usize = 1_024;
    pub const MAX_LANGUAGE_BYTES: usize = 35;
    pub const MAX_REGEX_BYTES: usize = 256;
    pub const MAX_SEPARATOR_BYTES: usize = 16;
    pub const MAX_VARIABLE_LENGTH: usize = 64;
    pub const MAX_LIMIT: u32 = 1_000;
    pub const MAX_OFFSET: u32 = 10_000;
    /// `RELEASE_QUERY_ENGINE_LIMITS.maxResultRows`.
    pub const MAX_RESULT_ROWS: u32 = 1_000;
    /// `RELEASE_QUERY_ENGINE_LIMITS.maxEngineQueryBytes`.
    pub const MAX_ENGINE_QUERY_BYTES: usize = 24 * 1_024;
}

pub const RELEASE_QUERY_LANGUAGE: &str = "erden.release-query-language/v1";
pub const GRAPH_DECLARED: &str = "urn:erden:release-query:v1:graph:declared";
pub const GRAPH_INFERRED: &str = "urn:erden:release-query:v1:graph:inferred";

/// `RELEASE_QUERY_REJECTION_REASONS`, in the TypeScript order.
pub const REJECTION_REASONS: [&str; 32] = [
    "syntax",
    "query-too-large",
    "encoding-invalid",
    "escape-forbidden",
    "form-forbidden",
    "base-forbidden",
    "relative-iri-forbidden",
    "unknown-prefix",
    "prefix-redeclared",
    "dataset-clause-forbidden",
    "unknown-graph",
    "blank-node-forbidden",
    "triple-term-forbidden",
    "subquery-forbidden",
    "unbounded-path-forbidden",
    "negated-path-forbidden",
    "path-limit",
    "regex-forbidden",
    "nondeterministic-function-forbidden",
    "extension-function-forbidden",
    "function-forbidden",
    "update-forbidden",
    "service-forbidden",
    "query-invalid",
    "token-limit",
    "complexity-limit",
    "depth-limit",
    "pattern-limit",
    "values-limit",
    "term-limit",
    "limit-exceeded",
    "offset-exceeded",
];

/// `RELEASE_QUERY_LIMIT_REASONS`: reported as `RELEASE_QUERY_LIMIT_EXCEEDED` by transports.
pub const LIMIT_REASONS: [&str; 9] = [
    "token-limit",
    "complexity-limit",
    "depth-limit",
    "pattern-limit",
    "values-limit",
    "term-limit",
    "path-limit",
    "limit-exceeded",
    "offset-exceeded",
];

/// `RELEASE_QUERY_CALLS`.
pub const CALLS: [&str; 28] = [
    "STR",
    "LANG",
    "LANGMATCHES",
    "DATATYPE",
    "BOUND",
    "SAMETERM",
    "ISIRI",
    "ISURI",
    "ISBLANK",
    "ISLITERAL",
    "ISNUMERIC",
    "STRLEN",
    "SUBSTR",
    "UCASE",
    "LCASE",
    "STRSTARTS",
    "STRENDS",
    "CONTAINS",
    "STRBEFORE",
    "STRAFTER",
    "CONCAT",
    "COALESCE",
    "IF",
    "ABS",
    "ROUND",
    "CEIL",
    "FLOOR",
    "REGEX",
];

/// `RELEASE_QUERY_AGGREGATES`.
pub const AGGREGATES: [&str; 7] = [
    "COUNT",
    "SUM",
    "MIN",
    "MAX",
    "AVG",
    "SAMPLE",
    "GROUP_CONCAT",
];

pub const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// `RELEASE_QUERY_CASTS`.
pub fn is_cast(iri: &str) -> bool {
    iri.strip_prefix(XSD).is_some_and(|name| {
        matches!(
            name,
            "string" | "boolean" | "integer" | "decimal" | "double"
        )
    })
}

/// A closed rejection: the reason is one of [`REJECTION_REASONS`]. Like `ReleaseQueryError`, it never carries the
/// query text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub reason: &'static str,
}

impl Rejection {
    pub fn is_limit(&self) -> bool {
        LIMIT_REASONS.contains(&self.reason)
    }
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The release query is outside the supported language or limits ({})",
            self.reason
        )
    }
}

impl std::error::Error for Rejection {}

pub type Result<T> = std::result::Result<T, Rejection>;

pub(crate) fn reject<T>(reason: &'static str) -> Result<T> {
    debug_assert!(REJECTION_REASONS.contains(&reason));
    Err(Rejection { reason })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Select,
    Ask,
}

impl Form {
    pub fn as_str(self) -> &'static str {
        match self {
            Form::Select => "select",
            Form::Ask => "ask",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    Variable(String),
    Iri(String),
    Literal {
        value: String,
        language: Option<String>,
        datatype: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Path {
    Link(String),
    Inverse(Box<Path>),
    Sequence(Vec<Path>),
    Alternative(Vec<Path>),
    ZeroOrOne(Box<Path>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    Variable(String),
    Path(Path),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriplePattern {
    pub subject: Term,
    pub predicate: Predicate,
    pub object: Term,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expression {
    Term(Term),
    Call {
        name: &'static str,
        args: Vec<Expression>,
    },
    Cast {
        datatype: String,
        arg: Box<Expression>,
    },
    Unary {
        operator: &'static str,
        arg: Box<Expression>,
    },
    Chain {
        first: Box<Expression>,
        rest: Vec<(&'static str, Expression)>,
    },
    In {
        negated: bool,
        arg: Box<Expression>,
        list: Vec<Expression>,
    },
    Exists {
        negated: bool,
        group: Group,
    },
    Aggregate {
        name: &'static str,
        distinct: bool,
        arg: Option<Box<Expression>>,
        separator: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Element {
    Triples(Vec<TriplePattern>),
    Group(Group),
    Optional(Group),
    Union(Vec<Group>),
    Minus(Group),
    Graph {
        name: Term,
        group: Group,
    },
    Filter(Expression),
    Bind {
        expression: Expression,
        variable: String,
    },
    Values {
        variables: Vec<String>,
        rows: Vec<Vec<Option<Term>>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Group {
    pub elements: Vec<Element>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Projection {
    Variable(String),
    Expression {
        expression: Expression,
        name: String,
    },
}

impl Projection {
    pub fn name(&self) -> &str {
        match self {
            Projection::Variable(name) | Projection::Expression { name, .. } => name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupKey {
    Expression(Expression),
    Alias {
        expression: Expression,
        name: String,
    },
}

impl GroupKey {
    pub fn expression(&self) -> &Expression {
        match self {
            GroupKey::Expression(expression) | GroupKey::Alias { expression, .. } => expression,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderKey {
    pub descending: bool,
    pub expression: Expression,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectQuery {
    pub distinct: bool,
    pub projection: Option<Vec<Projection>>,
    pub where_: Group,
    pub group_by: Vec<GroupKey>,
    pub having: Vec<Expression>,
    pub order_by: Vec<OrderKey>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// The closed AST; never crosses a transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ast {
    Select(SelectQuery),
    Ask { where_: Group },
}

impl Ast {
    pub fn form(&self) -> Form {
        match self {
            Ast::Select(_) => Form::Select,
            Ast::Ask { .. } => Form::Ask,
        }
    }
    pub fn where_(&self) -> &Group {
        match self {
            Ast::Select(select) => &select.where_,
            Ast::Ask { where_ } => where_,
        }
    }
}

/// `ParsedReleaseQuery`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedReleaseQuery {
    pub form: Form,
    pub ast: Ast,
    /// Canonical SPARQL without a final LF.
    pub canonical: String,
    /// SHA-256 (lowercase hex) over the canonical text plus one LF.
    pub query_sha256: String,
    /// Canonical text with the row sentinel limit applied; the only text an engine receives.
    pub engine_query: String,
    /// Ordered projected names, or `None` for `SELECT *`. Empty for ASK.
    pub projection: Option<Vec<String>>,
    /// Every variable name in the query, sorted by UTF-16 code unit (names are ASCII).
    pub variables: Vec<String>,
}
