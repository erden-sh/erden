//! The parser of packages/contracts/src/release-query/parser.ts. Every peek and every AST node is taken in the
//! TypeScript order, so the first rejection (lexer, node budget, or language rule) is the same one.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::lexer::{Lexer, Token};
use super::model::{
    AGGREGATES, Ast, CALLS, Element, Expression, GRAPH_DECLARED, GRAPH_INFERRED, Group, GroupKey,
    OrderKey, Path, Predicate, Projection, Result, SelectQuery, Term, TriplePattern, XSD, is_cast,
    limits as L, reject,
};

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const UPDATE_WORDS: [&str; 11] = [
    "INSERT", "DELETE", "LOAD", "CLEAR", "CREATE", "DROP", "COPY", "MOVE", "ADD", "WITH", "USING",
];
const NONDETERMINISTIC: [&str; 5] = ["NOW", "RAND", "UUID", "STRUUID", "BNODE"];
const FORBIDDEN_FUNCTIONS: [&str; 28] = [
    "REPLACE",
    "MD5",
    "SHA1",
    "SHA256",
    "SHA384",
    "SHA512",
    "YEAR",
    "MONTH",
    "DAY",
    "HOURS",
    "MINUTES",
    "SECONDS",
    "TIMEZONE",
    "TZ",
    "IRI",
    "URI",
    "STRDT",
    "STRLANG",
    "ENCODE_FOR_URI",
    "LANGDIR",
    "HASLANG",
    "HASLANGDIR",
    "STRLANGDIR",
    "ISTRIPLE",
    "TRIPLE",
    "SUBJECT",
    "PREDICATE",
    "OBJECT",
];
const RELATIONAL: [&str; 6] = ["=", "!=", "<", ">", "<=", ">="];
const MULTIPLICATIVE: [&str; 2] = ["*", "/"];
const ADDITIVE: [&str; 2] = ["+", "-"];
const AND: [&str; 1] = ["&&"];
const OR: [&str; 1] = ["||"];
const MAX_PARENTHESES: usize = 16;
const MAX_EXPRESSION_NESTING: usize = 64;

fn arity(name: &str) -> (usize, usize) {
    match name {
        "LANGMATCHES" | "SAMETERM" | "STRSTARTS" | "STRENDS" | "CONTAINS" | "STRBEFORE"
        | "STRAFTER" => (2, 2),
        "SUBSTR" | "REGEX" => (2, 3),
        "CONCAT" | "COALESCE" => (0, L::MAX_FUNCTION_ARGUMENTS),
        "IF" => (3, 3),
        _ => (1, 1),
    }
}

fn find(list: &[&'static str], name: &str) -> Option<&'static str> {
    list.iter().copied().find(|candidate| *candidate == name)
}

fn is_word_in(token: &Token, list: &[&str]) -> bool {
    matches!(token, Token::Word { upper, .. } if list.contains(&upper.as_str()))
}

/// The parse of `parseReleaseQueryAst`.
pub struct ParsedAst {
    pub ast: Ast,
    pub variables: Vec<String>,
    pub grouped: bool,
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    prefixes: HashMap<String, String>,
    variables: BTreeSet<String>,
    nodes: usize,
    expanded_bytes: usize,
    triples: usize,
    optional: usize,
    union_branches: usize,
    minus: usize,
    filter_bind: usize,
    group_depth: usize,
    expression_depth: usize,
    aggregates: bool,
    saw_aggregate: bool,
}

impl Parser<'_> {
    /// `node()`: counts one AST node against the budget.
    fn node(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > L::MAX_AST_NODES {
            return reject("complexity-limit");
        }
        Ok(())
    }
    fn peek(&mut self) -> Result<Token> {
        self.lexer.peek()
    }
    fn next(&mut self) -> Result<Token> {
        self.lexer.next()
    }
    fn peek_punct(&mut self, value: &str) -> Result<bool> {
        Ok(self.peek()?.is_punct(value))
    }
    fn peek_word(&mut self, upper: &str) -> Result<bool> {
        Ok(self.peek()?.is_word(upper))
    }
    fn expect_punct(&mut self, value: &str) -> Result<()> {
        if !self.next()?.is_punct(value) {
            return reject("syntax");
        }
        Ok(())
    }
    fn expect_word(&mut self, upper: &str) -> Result<()> {
        if !self.next()?.is_word(upper) {
            return reject("syntax");
        }
        Ok(())
    }
    fn variable(&mut self, name: String) -> Result<String> {
        self.variables.insert(name.clone());
        if self.variables.len() > L::MAX_VARIABLES {
            return reject("complexity-limit");
        }
        self.node()?;
        Ok(name)
    }
    fn expect_variable(&mut self) -> Result<String> {
        match self.next()? {
            Token::Variable(name) => self.variable(name),
            _ => reject("syntax"),
        }
    }
    fn resolve(&mut self, token: &Token) -> Result<Option<String>> {
        match token {
            Token::Iri(value) => Ok(Some(value.clone())),
            Token::Pname { prefix, local } => {
                let Some(namespace) = self.prefixes.get(prefix) else {
                    return reject("unknown-prefix");
                };
                let value = format!("{namespace}{local}");
                let bytes = value.len();
                if bytes > L::MAX_IRI_BYTES {
                    return reject("term-limit");
                }
                self.expanded_bytes += bytes;
                if self.expanded_bytes > L::MAX_ENGINE_QUERY_BYTES {
                    return reject("complexity-limit");
                }
                Ok(Some(value))
            }
            _ => Ok(None),
        }
    }
    fn iri(&mut self, value: String) -> Result<Term> {
        self.node()?;
        Ok(Term::Iri(value))
    }

    fn literal(&mut self, token: &Token, sign: &str) -> Result<Option<Term>> {
        if let Token::Number { datatype, lexical } = token {
            self.node()?;
            return Ok(Some(Term::Literal {
                value: format!("{sign}{lexical}"),
                language: None,
                datatype: Some(format!("{XSD}{datatype}")),
            }));
        }
        if !sign.is_empty() {
            return Ok(None);
        }
        if let Token::Word { value, .. } = token
            && (value == "true" || value == "false")
        {
            self.node()?;
            return Ok(Some(Term::Literal {
                value: value.clone(),
                language: None,
                datatype: Some(format!("{XSD}boolean")),
            }));
        }
        let Token::Str(value) = token else {
            return Ok(None);
        };
        let after = self.peek()?;
        if let Token::Language(language) = after {
            self.next()?;
            self.node()?;
            return Ok(Some(Term::Literal {
                value: value.clone(),
                language: Some(language),
                datatype: None,
            }));
        }
        if after.is_punct("^^") {
            self.next()?;
            let token = self.next()?;
            let Some(datatype) = self.resolve(&token)? else {
                return reject("syntax");
            };
            self.node()?;
            let datatype = if datatype == format!("{XSD}string") {
                None
            } else {
                Some(datatype)
            };
            return Ok(Some(Term::Literal {
                value: value.clone(),
                language: None,
                datatype,
            }));
        }
        self.node()?;
        Ok(Some(Term::Literal {
            value: value.clone(),
            language: None,
            datatype: None,
        }))
    }

    /// Term in a triple, VALUES row, or GRAPH name. Signed numbers are accepted where SPARQL allows them.
    fn data_term(&mut self, allow_literal: bool) -> Result<Term> {
        let token = self.next()?;
        if let Token::Variable(name) = token {
            return Ok(Term::Variable(self.variable(name)?));
        }
        if let Some(resolved) = self.resolve(&token)? {
            return self.iri(resolved);
        }
        if token.is_punct("(") {
            return reject("blank-node-forbidden");
        }
        let signed = if (token.is_punct("+") || token.is_punct("-"))
            && matches!(self.peek()?, Token::Number { .. })
        {
            let number = self.next()?;
            let sign = if let Token::Punct(sign) = token {
                sign
            } else {
                ""
            };
            self.literal(&number, sign)?
        } else {
            None
        };
        let value = match signed {
            Some(value) => Some(value),
            None => self.literal(&token, "")?,
        };
        match value {
            Some(value) if allow_literal => Ok(value),
            _ => reject("syntax"),
        }
    }

    fn path_primary(&mut self, depth: usize, budget: &mut usize) -> Result<Path> {
        let token = self.next()?;
        if token.is_punct("!") {
            return reject("negated-path-forbidden");
        }
        if token.is_punct("(") {
            let inner = self.path(depth + 1, budget)?;
            self.expect_punct(")")?;
            return Ok(inner);
        }
        let resolved = match &token {
            Token::Word { value, .. } if value == "a" => Some(RDF_TYPE.to_owned()),
            _ => self.resolve(&token)?,
        };
        let Some(resolved) = resolved else {
            return reject("syntax");
        };
        *budget += 1;
        if *budget > L::MAX_PATH_IRIS {
            return reject("path-limit");
        }
        self.node()?;
        Ok(Path::Link(resolved))
    }
    fn path_element(&mut self, depth: usize, budget: &mut usize) -> Result<Path> {
        let inverse = self.peek_punct("^")?;
        if inverse {
            self.next()?;
        }
        let mut element = self.path_primary(depth, budget)?;
        let modifier = self.peek()?;
        if modifier.is_punct("*") || modifier.is_punct("+") || modifier.is_punct("{") {
            return reject("unbounded-path-forbidden");
        }
        if modifier.is_punct("?") {
            self.next()?;
            self.node()?;
            element = Path::ZeroOrOne(Box::new(element));
        }
        if inverse {
            self.node()?;
            return Ok(Path::Inverse(Box::new(element)));
        }
        Ok(element)
    }
    fn path(&mut self, depth: usize, budget: &mut usize) -> Result<Path> {
        // Parenthesis nesting only bounds recursion; the structural depth below is the policy limit.
        if depth > MAX_PARENTHESES {
            return reject("path-limit");
        }
        let mut alternatives = Vec::new();
        loop {
            let mut sequence = vec![self.path_element(depth, budget)?];
            while self.peek_punct("/")? {
                self.next()?;
                sequence.push(self.path_element(depth, budget)?);
            }
            if sequence.len() == 1 {
                alternatives.push(sequence.pop().expect("one element"));
            } else {
                self.node()?;
                alternatives.push(Path::Sequence(sequence));
            }
            if !self.peek_punct("|")? {
                break;
            }
            self.next()?;
        }
        if alternatives.len() == 1 {
            return Ok(alternatives.pop().expect("one alternative"));
        }
        self.node()?;
        Ok(Path::Alternative(alternatives))
    }
    fn verb(&mut self) -> Result<Predicate> {
        if let Token::Variable(name) = self.peek()? {
            self.next()?;
            return Ok(Predicate::Variable(self.variable(name)?));
        }
        let value = self.path(1, &mut 0)?;
        if path_depth(&value) > L::MAX_PATH_DEPTH {
            return reject("path-limit");
        }
        Ok(Predicate::Path(value))
    }

    fn triples(&mut self, output: &mut Vec<TriplePattern>) -> Result<()> {
        let subject = self.data_term(false)?;
        loop {
            let predicate = self.verb()?;
            loop {
                let object = self.data_term(true)?;
                self.triples += 1;
                if self.triples > L::MAX_TRIPLE_PATTERNS {
                    return reject("pattern-limit");
                }
                self.node()?;
                output.push(TriplePattern {
                    subject: subject.clone(),
                    predicate: predicate.clone(),
                    object,
                });
                if !self.peek_punct(",")? {
                    break;
                }
                self.next()?;
            }
            if !self.peek_punct(";")? {
                return Ok(());
            }
            while self.peek_punct(";")? {
                self.next()?;
            }
            let after = self.peek()?;
            if after.is_punct(".") || after.is_punct("}") {
                return Ok(());
            }
        }
    }

    fn values_cell(&mut self) -> Result<Option<Term>> {
        if self.peek_word("UNDEF")? {
            self.next()?;
            return Ok(None);
        }
        match self.data_term(true)? {
            Term::Variable(_) => reject("syntax"),
            term => Ok(Some(term)),
        }
    }
    fn values(&mut self) -> Result<Element> {
        let mut names = Vec::new();
        let single = matches!(self.peek()?, Token::Variable(_));
        if single {
            names.push(self.expect_variable()?);
        } else {
            self.expect_punct("(")?;
            while matches!(self.peek()?, Token::Variable(_)) {
                names.push(self.expect_variable()?);
                if names.len() > L::MAX_VALUES_VARIABLES {
                    return reject("values-limit");
                }
            }
            self.expect_punct(")")?;
        }
        if names.iter().collect::<HashSet<_>>().len() != names.len() {
            return reject("query-invalid");
        }
        self.expect_punct("{")?;
        let mut rows = Vec::new();
        while !self.peek_punct("}")? {
            let mut row = Vec::new();
            if single {
                row.push(self.values_cell()?);
            } else {
                self.expect_punct("(")?;
                while !self.peek_punct(")")? {
                    row.push(self.values_cell()?);
                    if row.len() > names.len() {
                        return reject("syntax");
                    }
                }
                self.expect_punct(")")?;
            }
            if row.len() != names.len() {
                return reject("syntax");
            }
            rows.push(row);
            if rows.len() > L::MAX_VALUES_ROWS {
                return reject("values-limit");
            }
        }
        self.expect_punct("}")?;
        self.node()?;
        Ok(Element::Values {
            variables: names,
            rows,
        })
    }

    fn graph_name(&mut self) -> Result<Term> {
        let token = self.next()?;
        if let Token::Variable(name) = token {
            return Ok(Term::Variable(self.variable(name)?));
        }
        let Some(resolved) = self.resolve(&token)? else {
            return reject("syntax");
        };
        if resolved != GRAPH_DECLARED && resolved != GRAPH_INFERRED {
            return reject("unknown-graph");
        }
        self.iri(resolved)
    }

    fn count_filter_bind(&mut self) -> Result<()> {
        self.filter_bind += 1;
        if self.filter_bind > L::MAX_FILTER_BIND {
            return reject("pattern-limit");
        }
        Ok(())
    }

    /// One element that is not a triples block, or `None` when the next token starts triples or closes the group.
    fn non_triples(&mut self) -> Result<Option<Element>> {
        let token = self.peek()?;
        if token.is_punct("{") {
            let first = self.group()?;
            if !self.peek_word("UNION")? {
                self.node()?;
                return Ok(Some(Element::Group(first)));
            }
            let mut groups = vec![first];
            self.union_branches += 1;
            while self.peek_word("UNION")? {
                self.next()?;
                groups.push(self.group()?);
                self.union_branches += 1;
                if self.union_branches > L::MAX_UNION_BRANCHES {
                    return reject("pattern-limit");
                }
            }
            self.node()?;
            return Ok(Some(Element::Union(groups)));
        }
        let Token::Word { upper, .. } = token else {
            return Ok(None);
        };
        match upper.as_str() {
            "OPTIONAL" => {
                self.next()?;
                self.optional += 1;
                if self.optional > L::MAX_OPTIONAL {
                    return reject("pattern-limit");
                }
                let group = self.group()?;
                self.node()?;
                Ok(Some(Element::Optional(group)))
            }
            "MINUS" => {
                self.next()?;
                self.minus += 1;
                if self.minus > L::MAX_MINUS {
                    return reject("pattern-limit");
                }
                let group = self.group()?;
                self.node()?;
                Ok(Some(Element::Minus(group)))
            }
            "GRAPH" => {
                self.next()?;
                let name = self.graph_name()?;
                let group = self.group()?;
                self.node()?;
                Ok(Some(Element::Graph { name, group }))
            }
            "SERVICE" => reject("service-forbidden"),
            "FILTER" => {
                self.next()?;
                self.count_filter_bind()?;
                let expression = self.constraint(false)?;
                self.node()?;
                Ok(Some(Element::Filter(expression)))
            }
            "BIND" => {
                self.next()?;
                self.count_filter_bind()?;
                self.expect_punct("(")?;
                let expression = self.expression_root(false)?;
                self.expect_word("AS")?;
                let variable = self.expect_variable()?;
                self.expect_punct(")")?;
                self.node()?;
                Ok(Some(Element::Bind {
                    expression,
                    variable,
                }))
            }
            "VALUES" => {
                self.next()?;
                self.values().map(Some)
            }
            "SELECT" => reject("subquery-forbidden"),
            other if UPDATE_WORDS.contains(&other) => reject("update-forbidden"),
            _ => Ok(None),
        }
    }

    fn flush(
        &mut self,
        elements: &mut Vec<Element>,
        pending: &mut Option<Vec<TriplePattern>>,
    ) -> Result<()> {
        if let Some(patterns) = pending.take() {
            self.node()?;
            elements.push(Element::Triples(patterns));
        }
        Ok(())
    }

    fn group(&mut self) -> Result<Group> {
        #[derive(PartialEq)]
        enum Mode {
            Start,
            Open,
            Closed,
            Element,
        }
        self.expect_punct("{")?;
        self.group_depth += 1;
        if self.group_depth > L::MAX_GROUP_DEPTH {
            return reject("depth-limit");
        }
        if self.peek_word("SELECT")? {
            return reject("subquery-forbidden");
        }
        let mut elements = Vec::new();
        let mut pending: Option<Vec<TriplePattern>> = None;
        // start | open (triples without a final dot) | closed (after a dot) | element (a dot may follow once)
        let mut mode = Mode::Start;
        loop {
            let token = self.peek()?;
            if token.is_punct("}") {
                break;
            }
            if token.is_punct(".") {
                if mode != Mode::Element {
                    return reject("syntax");
                }
                self.next()?;
                mode = Mode::Closed;
                continue;
            }
            if let Some(element) = self.non_triples()? {
                self.flush(&mut elements, &mut pending)?;
                elements.push(element);
                mode = Mode::Element;
                continue;
            }
            if mode == Mode::Open {
                return reject("syntax");
            }
            let mut patterns = pending.take().unwrap_or_default();
            let result = self.triples(&mut patterns);
            pending = Some(patterns);
            result?;
            if self.peek_punct(".")? {
                self.next()?;
                mode = Mode::Closed;
            } else {
                self.flush(&mut elements, &mut pending)?;
                mode = Mode::Open;
            }
        }
        self.flush(&mut elements, &mut pending)?;
        self.expect_punct("}")?;
        self.group_depth -= 1;
        self.node()?;
        Ok(Group { elements })
    }

    fn argument_list(&mut self) -> Result<Vec<Expression>> {
        self.expect_punct("(")?;
        let mut args = Vec::new();
        if self.peek_punct(")")? {
            self.next()?;
            return Ok(args);
        }
        loop {
            args.push(self.expression()?);
            if args.len() > L::MAX_FUNCTION_ARGUMENTS {
                return reject("complexity-limit");
            }
            let token = self.next()?;
            if token.is_punct(")") {
                return Ok(args);
            }
            if !token.is_punct(",") {
                return reject("syntax");
            }
        }
    }

    fn builtin(&mut self, name: &'static str) -> Result<Expression> {
        let args = self.argument_list()?;
        let (minimum, maximum) = arity(name);
        if args.len() < minimum || args.len() > maximum {
            return reject(if args.len() > L::MAX_FUNCTION_ARGUMENTS {
                "complexity-limit"
            } else {
                "syntax"
            });
        }
        if name == "BOUND" && !matches!(args.first(), Some(Expression::Term(Term::Variable(_)))) {
            return reject("syntax");
        }
        if name == "REGEX" {
            let pattern = simple_string(args.get(1));
            let flags = if args.len() == 3 {
                simple_string(args.get(2))
            } else {
                Some("")
            };
            let forbidden = match (pattern, flags) {
                (Some(pattern), Some(flags)) => {
                    pattern.len() > L::MAX_REGEX_BYTES
                        || flags.len() > 4
                        || !flags
                            .bytes()
                            .all(|byte| matches!(byte, b'i' | b'm' | b's' | b'x'))
                        || flags.bytes().collect::<HashSet<_>>().len() != flags.len()
                }
                _ => true,
            };
            if forbidden {
                return reject("regex-forbidden");
            }
        }
        self.node()?;
        Ok(Expression::Call { name, args })
    }

    fn aggregate(&mut self, name: &'static str) -> Result<Expression> {
        if !self.aggregates {
            return reject("query-invalid");
        }
        self.saw_aggregate = true;
        self.aggregates = false;
        self.expect_punct("(")?;
        let distinct = self.peek_word("DISTINCT")?;
        if distinct {
            self.next()?;
        }
        let mut arg = None;
        if name == "COUNT" && self.peek_punct("*")? {
            self.next()?;
        } else {
            arg = Some(Box::new(self.expression()?));
        }
        let mut separator = None;
        if name == "GROUP_CONCAT" && self.peek_punct(";")? {
            self.next()?;
            self.expect_word("SEPARATOR")?;
            self.expect_punct("=")?;
            let token = self.next()?;
            let Token::Str(value) = token else {
                return reject("syntax");
            };
            let after = self.peek()?;
            if matches!(after, Token::Language(_)) || after.is_punct("^^") {
                return reject("syntax");
            }
            if value.len() > L::MAX_SEPARATOR_BYTES {
                return reject("term-limit");
            }
            separator = Some(value);
        }
        self.expect_punct(")")?;
        self.aggregates = true;
        self.node()?;
        Ok(Expression::Aggregate {
            name,
            distinct,
            arg,
            separator,
        })
    }

    fn exists(&mut self, negated: bool) -> Result<Expression> {
        let saved = self.aggregates;
        self.aggregates = false;
        let group = self.group()?;
        self.aggregates = saved;
        self.node()?;
        Ok(Expression::Exists { negated, group })
    }

    fn named_call(&mut self, upper: &str) -> Result<Expression> {
        if upper == "EXISTS" {
            return self.exists(false);
        }
        if upper == "NOT" {
            self.expect_word("EXISTS")?;
            return self.exists(true);
        }
        if let Some(name) = find(&AGGREGATES, upper) {
            return self.aggregate(name);
        }
        if NONDETERMINISTIC.contains(&upper) {
            return reject("nondeterministic-function-forbidden");
        }
        if FORBIDDEN_FUNCTIONS.contains(&upper) {
            return reject("function-forbidden");
        }
        if let Some(name) = find(&CALLS, upper) {
            return self.builtin(name);
        }
        reject("syntax")
    }

    fn primary(&mut self) -> Result<Expression> {
        let token = self.next()?;
        if token.is_punct("(") {
            let inner = self.expression()?;
            self.expect_punct(")")?;
            return Ok(inner);
        }
        if let Token::Variable(name) = token {
            return Ok(Expression::Term(Term::Variable(self.variable(name)?)));
        }
        if let Some(resolved) = self.resolve(&token)? {
            if !self.peek_punct("(")? {
                return Ok(Expression::Term(self.iri(resolved)?));
            }
            if !is_cast(&resolved) {
                return reject("extension-function-forbidden");
            }
            let mut args = self.argument_list()?;
            if args.len() != 1 {
                return reject("syntax");
            }
            let arg = args.pop().expect("one argument");
            self.node()?;
            return Ok(Expression::Cast {
                datatype: resolved,
                arg: Box::new(arg),
            });
        }
        if let Some(value) = self.literal(&token, "")? {
            return Ok(Expression::Term(value));
        }
        if let Token::Word { upper, .. } = &token {
            return self.named_call(upper);
        }
        reject("syntax")
    }

    fn unary(&mut self) -> Result<Expression> {
        let token = self.peek()?;
        if let Token::Punct(operator @ ("!" | "+" | "-")) = token {
            self.next()?;
            let arg = self.primary()?;
            self.node()?;
            return Ok(Expression::Unary {
                operator,
                arg: Box::new(arg),
            });
        }
        self.primary()
    }

    fn chain(
        &mut self,
        operators: &[&str],
        operand: fn(&mut Self) -> Result<Expression>,
    ) -> Result<Expression> {
        let first = operand(self)?;
        let mut rest = Vec::new();
        loop {
            let operator = match self.peek()? {
                Token::Punct(value) if operators.contains(&value) => value,
                _ => break,
            };
            self.next()?;
            let arg = operand(self)?;
            self.node()?;
            rest.push((operator, arg));
        }
        if rest.is_empty() {
            return Ok(first);
        }
        self.node()?;
        Ok(Expression::Chain {
            first: Box::new(first),
            rest,
        })
    }

    fn multiplicative(&mut self) -> Result<Expression> {
        self.chain(&MULTIPLICATIVE, Self::unary)
    }
    fn additive(&mut self) -> Result<Expression> {
        self.chain(&ADDITIVE, Self::multiplicative)
    }
    fn relational(&mut self) -> Result<Expression> {
        let left = self.additive()?;
        let token = self.peek()?;
        if let Token::Punct(operator) = token
            && RELATIONAL.contains(&operator)
        {
            self.next()?;
            let right = self.additive()?;
            self.node()?;
            self.node()?;
            return Ok(Expression::Chain {
                first: Box::new(left),
                rest: vec![(operator, right)],
            });
        }
        let negated = token.is_word("NOT") && self.lexer.peek_at(1)?.is_word("IN");
        if negated || token.is_word("IN") {
            self.next()?;
            if negated {
                self.next()?;
            }
            let list = self.argument_list()?;
            self.node()?;
            return Ok(Expression::In {
                negated,
                arg: Box::new(left),
                list,
            });
        }
        Ok(left)
    }
    fn conjunction(&mut self) -> Result<Expression> {
        self.chain(&AND, Self::relational)
    }
    fn expression(&mut self) -> Result<Expression> {
        // Parenthesis nesting only bounds recursion; the structural depth check after parsing is the policy limit.
        self.expression_depth += 1;
        if self.expression_depth > MAX_EXPRESSION_NESTING {
            return reject("depth-limit");
        }
        let value = self.chain(&OR, Self::conjunction)?;
        self.expression_depth -= 1;
        Ok(value)
    }
    fn expression_root(&mut self, aggregates: bool) -> Result<Expression> {
        let saved = self.aggregates;
        self.aggregates = aggregates;
        let value = self.expression()?;
        self.aggregates = saved;
        Ok(value)
    }

    /// FILTER, HAVING, and ORDER BY constraint: a bracketed expression or a built-in call.
    fn constraint(&mut self, aggregates: bool) -> Result<Expression> {
        let token = self.peek()?;
        if token.is_punct("(") {
            self.next()?;
            let value = self.expression_root(aggregates)?;
            self.expect_punct(")")?;
            return Ok(value);
        }
        if matches!(
            token,
            Token::Word { .. } | Token::Iri(_) | Token::Pname { .. }
        ) {
            let saved = self.aggregates;
            self.aggregates = aggregates;
            let value = self.primary()?;
            self.aggregates = saved;
            if !matches!(
                value,
                Expression::Call { .. }
                    | Expression::Cast { .. }
                    | Expression::Exists { .. }
                    | Expression::Aggregate { .. }
            ) {
                return reject("syntax");
            }
            return Ok(value);
        }
        reject("syntax")
    }

    fn prologue(&mut self) -> Result<()> {
        loop {
            let token = self.peek()?;
            if token.is_word("BASE") {
                return reject("base-forbidden");
            }
            if !token.is_word("PREFIX") {
                return Ok(());
            }
            self.next()?;
            let Token::Pname { prefix, local } = self.next()? else {
                return reject("syntax");
            };
            if !local.is_empty() {
                return reject("syntax");
            }
            let Token::Iri(target) = self.next()? else {
                return reject("syntax");
            };
            if self.prefixes.contains_key(&prefix) {
                return reject("prefix-redeclared");
            }
            self.prefixes.insert(prefix, target);
            if self.prefixes.len() > L::MAX_PREFIXES {
                return reject("complexity-limit");
            }
        }
    }

    fn projection(&mut self) -> Result<Option<Vec<Projection>>> {
        if self.peek_punct("*")? {
            self.next()?;
            return Ok(None);
        }
        let mut items = Vec::new();
        loop {
            let token = self.peek()?;
            if let Token::Variable(_) = token {
                let name = self.expect_variable()?;
                self.node()?;
                items.push(Projection::Variable(name));
            } else if token.is_punct("(") {
                self.next()?;
                let expression = self.expression_root(true)?;
                self.expect_word("AS")?;
                let name = self.expect_variable()?;
                self.expect_punct(")")?;
                self.node()?;
                items.push(Projection::Expression { expression, name });
            } else {
                break;
            }
            if items.len() > L::MAX_PROJECTION {
                return reject("complexity-limit");
            }
        }
        if items.is_empty() {
            return reject("syntax");
        }
        Ok(Some(items))
    }

    fn dataset_and_where(&mut self) -> Result<Group> {
        if self.peek_word("FROM")? {
            return reject("dataset-clause-forbidden");
        }
        if self.peek_word("WHERE")? {
            self.next()?;
        }
        self.group()
    }

    fn bounded_integer(&mut self, reason: &'static str, maximum: u32) -> Result<u32> {
        let Token::Number {
            datatype: "integer",
            lexical,
        } = self.next()?
        else {
            return reject("syntax");
        };
        // `lexical.replace(/^0+(?=\d)/u, '')`: drop leading zeros but keep the last digit.
        let trimmed = lexical.trim_start_matches('0');
        let digits = if trimmed.is_empty() { "0" } else { trimmed };
        if digits.len() > 6 {
            return reject(reason);
        }
        let value: u32 = digits.parse().expect("at most six ASCII digits");
        if value > maximum {
            return reject(reason);
        }
        Ok(value)
    }

    fn group_keys(&mut self) -> Result<Vec<GroupKey>> {
        let mut keys = Vec::new();
        loop {
            let token = self.peek()?;
            if let Token::Variable(name) = token {
                self.next()?;
                let name = self.variable(name)?;
                self.node()?;
                keys.push(GroupKey::Expression(Expression::Term(Term::Variable(name))));
            } else if token.is_punct("(") {
                self.next()?;
                let expression = self.expression_root(false)?;
                let mut name = None;
                if self.peek_word("AS")? {
                    self.next()?;
                    name = Some(self.expect_variable()?);
                }
                self.expect_punct(")")?;
                self.node()?;
                keys.push(match name {
                    None => GroupKey::Expression(expression),
                    Some(name) => GroupKey::Alias { expression, name },
                });
            } else if is_word_in(&token, &CALLS) {
                let expression = self.constraint(false)?;
                self.node()?;
                keys.push(GroupKey::Expression(expression));
            } else {
                break;
            }
            if keys.len() > L::MAX_GROUP_KEYS {
                return reject("complexity-limit");
            }
        }
        if keys.is_empty() {
            return reject("syntax");
        }
        Ok(keys)
    }

    fn order_keys(&mut self) -> Result<Vec<OrderKey>> {
        let mut keys = Vec::new();
        loop {
            let token = self.peek()?;
            if token.is_word("ASC") || token.is_word("DESC") {
                self.next()?;
                self.expect_punct("(")?;
                let expression = self.expression_root(true)?;
                self.expect_punct(")")?;
                self.node()?;
                keys.push(OrderKey {
                    descending: token.is_word("DESC"),
                    expression,
                });
            } else if let Token::Variable(name) = token {
                self.next()?;
                let name = self.variable(name)?;
                self.node()?;
                keys.push(OrderKey {
                    descending: false,
                    expression: Expression::Term(Term::Variable(name)),
                });
            } else if token.is_punct("(")
                || is_word_in(&token, &CALLS)
                || is_word_in(&token, &AGGREGATES)
            {
                let expression = self.constraint(true)?;
                self.node()?;
                keys.push(OrderKey {
                    descending: false,
                    expression,
                });
            } else {
                break;
            }
            if keys.len() > L::MAX_ORDER_KEYS {
                return reject("complexity-limit");
            }
        }
        if keys.is_empty() {
            return reject("syntax");
        }
        Ok(keys)
    }

    fn select_query(&mut self) -> Result<Ast> {
        self.next()?;
        let modifier = self.peek()?;
        if modifier.is_word("REDUCED") {
            return reject("form-forbidden");
        }
        let distinct = modifier.is_word("DISTINCT");
        if distinct {
            self.next()?;
        }
        let projection = self.projection()?;
        let where_ = self.dataset_and_where()?;
        // solutionModifiers
        let mut group_by = Vec::new();
        let mut having = Vec::new();
        let mut order_by = Vec::new();
        if self.peek_word("GROUP")? {
            self.next()?;
            self.expect_word("BY")?;
            group_by = self.group_keys()?;
        }
        if self.peek_word("HAVING")? {
            self.next()?;
            loop {
                having.push(self.constraint(true)?);
                if !starts_constraint(&self.peek()?) {
                    break;
                }
            }
        }
        if self.peek_word("ORDER")? {
            self.next()?;
            self.expect_word("BY")?;
            order_by = self.order_keys()?;
        }
        let mut limit = None;
        let mut offset = None;
        for _ in 0..2 {
            if limit.is_none() && self.peek_word("LIMIT")? {
                self.next()?;
                limit = Some(self.bounded_integer("limit-exceeded", L::MAX_LIMIT)?);
            } else if offset.is_none() && self.peek_word("OFFSET")? {
                self.next()?;
                offset = Some(self.bounded_integer("offset-exceeded", L::MAX_OFFSET)?);
            }
        }
        self.node()?;
        Ok(Ast::Select(SelectQuery {
            distinct,
            projection,
            where_,
            group_by,
            having,
            order_by,
            limit,
            offset,
        }))
    }

    fn ask_query(&mut self) -> Result<Ast> {
        self.next()?;
        let where_ = self.dataset_and_where()?;
        self.node()?;
        Ok(Ast::Ask { where_ })
    }
}

fn starts_constraint(token: &Token) -> bool {
    token.is_punct("(")
        || is_word_in(token, &CALLS)
        || is_word_in(token, &AGGREGATES)
        || token.is_word("EXISTS")
        || token.is_word("NOT")
}

fn simple_string(value: Option<&Expression>) -> Option<&str> {
    match value {
        Some(Expression::Term(Term::Literal {
            value,
            language: None,
            datatype: None,
        })) => Some(value),
        _ => None,
    }
}

pub(crate) fn path_depth(value: &Path) -> usize {
    match value {
        Path::Link(_) => 0,
        Path::Inverse(inner) | Path::ZeroOrOne(inner) => 1 + path_depth(inner),
        Path::Sequence(items) | Path::Alternative(items) => {
            1 + items.iter().map(path_depth).max().unwrap_or(0)
        }
    }
}

/// `parseReleaseQueryAst` over UTF-16 code units. Pure: runs before, and independent of, any data access.
pub fn parse_ast(text: &[u16]) -> Result<ParsedAst> {
    let mut parser = Parser {
        lexer: Lexer::new(text)?,
        prefixes: HashMap::new(),
        variables: BTreeSet::new(),
        nodes: 0,
        expanded_bytes: 0,
        triples: 0,
        optional: 0,
        union_branches: 0,
        minus: 0,
        filter_bind: 0,
        group_depth: 0,
        expression_depth: 0,
        aggregates: false,
        saw_aggregate: false,
    };
    parser.prologue()?;
    let token = parser.peek()?;
    let ast = if token.is_word("SELECT") {
        parser.select_query()?
    } else if token.is_word("ASK") {
        parser.ask_query()?
    } else if token.is_word("CONSTRUCT") || token.is_word("DESCRIBE") {
        return reject("form-forbidden");
    } else if is_word_in(&token, &UPDATE_WORDS) {
        return reject("update-forbidden");
    } else {
        return reject("syntax");
    };
    let trailing = parser.next()?;
    if trailing.is_punct(";") {
        return reject("update-forbidden");
    }
    if trailing != Token::End {
        return reject("syntax");
    }
    let grouped = match &ast {
        Ast::Select(select) => !select.group_by.is_empty() || parser.saw_aggregate,
        Ast::Ask { .. } => false,
    };
    Ok(ParsedAst {
        ast,
        variables: parser.variables.into_iter().collect(),
        grouped,
    })
}
