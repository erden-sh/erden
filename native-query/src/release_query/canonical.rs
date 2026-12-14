//! Validation and canonical serialization of packages/contracts/src/release-query/canonical.ts.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use super::model::{
    Ast, Element, Expression, Group, GroupKey, ParsedReleaseQuery, Path, Predicate, Projection,
    Result, SelectQuery, Term, TriplePattern, limits as L, reject,
};
use super::parser::parse_ast;

fn quote(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\\' | '"' => {
                output.push('\\');
                output.push(character);
            }
            _ => output.push(character),
        }
    }
    output.push('"');
    output
}

fn utf16_length(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// One serialization. `emitted` is the module-level counter of canonical.ts: UTF-16 units emitted for terms, reset
/// at the start of every `serializeReleaseQuery`.
struct Serializer {
    emitted: usize,
}

impl Serializer {
    fn charge(&mut self, text: String) -> Result<String> {
        self.emitted += utf16_length(&text);
        if self.emitted > L::MAX_ENGINE_QUERY_BYTES {
            return reject("complexity-limit");
        }
        Ok(text)
    }

    fn term(&mut self, value: &Term) -> Result<String> {
        match value {
            Term::Variable(name) => Ok(format!("?{name}")),
            Term::Iri(iri) => self.charge(format!("<{iri}>")),
            Term::Literal {
                value,
                language,
                datatype,
            } => {
                let mut text = quote(value);
                if let Some(language) = language {
                    text.push('@');
                    text.push_str(language);
                }
                if let Some(datatype) = datatype {
                    text.push_str("^^<");
                    text.push_str(datatype);
                    text.push('>');
                }
                self.charge(text)
            }
        }
    }

    fn path(&mut self, value: &Path) -> Result<String> {
        Ok(match value {
            Path::Link(iri) => self.charge(format!("<{iri}>"))?,
            Path::Inverse(inner) => format!("^({})", self.path(inner)?),
            Path::ZeroOrOne(inner) => format!("({})?", self.path(inner)?),
            Path::Sequence(items) => format!("({})", self.join(items, " / ", Self::path)?),
            Path::Alternative(items) => format!("({})", self.join(items, " | ", Self::path)?),
        })
    }

    fn join<T>(
        &mut self,
        items: &[T],
        separator: &str,
        each: fn(&mut Self, &T) -> Result<String>,
    ) -> Result<String> {
        let mut parts = Vec::with_capacity(items.len());
        for item in items {
            parts.push(each(self, item)?);
        }
        Ok(parts.join(separator))
    }

    fn pattern(&mut self, value: &TriplePattern) -> Result<String> {
        let predicate = match &value.predicate {
            Predicate::Variable(name) => format!("?{name}"),
            Predicate::Path(path) => self.path(path)?,
        };
        let subject = self.term(&value.subject)?;
        let object = self.term(&value.object)?;
        Ok(format!("{subject} {predicate} {object} ."))
    }

    fn expression(&mut self, value: &Expression) -> Result<String> {
        Ok(match value {
            Expression::Term(term) => self.term(term)?,
            Expression::Call { name, args } => {
                let spelling = match *name {
                    "SAMETERM" => "sameTerm",
                    "ISIRI" => "isIRI",
                    other => other,
                };
                format!("{spelling}({})", self.join(args, ", ", Self::expression)?)
            }
            Expression::Cast { datatype, arg } => {
                format!("<{datatype}>({})", self.expression(arg)?)
            }
            Expression::Unary { operator, arg } => format!("({operator}{})", self.expression(arg)?),
            Expression::Chain { first, rest } => {
                let mut parts = vec![self.expression(first)?];
                for (operator, arg) in rest {
                    parts.push(format!("{operator} {}", self.expression(arg)?));
                }
                format!("({})", parts.join(" "))
            }
            Expression::In { negated, arg, list } => {
                let arg = self.expression(arg)?;
                let list = self.join(list, ", ", Self::expression)?;
                format!(
                    "({arg} {} ({list}))",
                    if *negated { "NOT IN" } else { "IN" }
                )
            }
            Expression::Exists { negated, group } => {
                format!(
                    "{} {}",
                    if *negated { "NOT EXISTS" } else { "EXISTS" },
                    self.group(group)?
                )
            }
            Expression::Aggregate {
                name,
                distinct,
                arg,
                separator,
            } => {
                let arg = match arg {
                    None => "*".to_owned(),
                    Some(arg) => self.expression(arg)?,
                };
                let separator = match separator {
                    None => String::new(),
                    Some(separator) => format!(" ; SEPARATOR = {}", quote(separator)),
                };
                format!(
                    "{name}({}{arg}{separator})",
                    if *distinct { "DISTINCT " } else { "" }
                )
            }
        })
    }

    fn element(&mut self, value: &Element) -> Result<String> {
        Ok(match value {
            Element::Triples(patterns) => self.join(patterns, " ", Self::pattern)?,
            Element::Group(group) => self.group(group)?,
            Element::Optional(group) => format!("OPTIONAL {}", self.group(group)?),
            Element::Union(groups) => self.join(groups, " UNION ", Self::group)?,
            Element::Minus(group) => format!("MINUS {}", self.group(group)?),
            Element::Graph { name, group } => {
                let name = self.term(name)?;
                format!("GRAPH {name} {}", self.group(group)?)
            }
            Element::Filter(expression) => format!("FILTER ({})", self.expression(expression)?),
            Element::Bind {
                expression,
                variable,
            } => format!("BIND ({} AS ?{variable})", self.expression(expression)?),
            Element::Values { variables, rows } => {
                let names: Vec<String> = variables.iter().map(|name| format!("?{name}")).collect();
                let mut serialized = Vec::with_capacity(rows.len());
                for row in rows {
                    let mut cells = Vec::with_capacity(row.len());
                    for cell in row {
                        cells.push(match cell {
                            None => "UNDEF".to_owned(),
                            Some(term) => self.term(term)?,
                        });
                    }
                    serialized.push(format!("({})", cells.join(" ")));
                }
                format!(
                    "VALUES ({}) {{ {} }}",
                    names.join(" "),
                    serialized.join(" ")
                )
            }
        })
    }

    fn group(&mut self, value: &Group) -> Result<String> {
        if value.elements.is_empty() {
            return Ok("{ }".to_owned());
        }
        Ok(format!(
            "{{ {} }}",
            self.join(&value.elements, " ", Self::element)?
        ))
    }

    fn select(&mut self, ast: &SelectQuery, limit_override: Option<u32>) -> Result<String> {
        let mut parts = vec![if ast.distinct {
            "SELECT DISTINCT".to_owned()
        } else {
            "SELECT".to_owned()
        }];
        parts.push(match &ast.projection {
            None => "*".to_owned(),
            Some(items) => {
                let mut serialized = Vec::with_capacity(items.len());
                for item in items {
                    serialized.push(match item {
                        Projection::Variable(name) => format!("?{name}"),
                        Projection::Expression { expression, name } => {
                            format!("({} AS ?{name})", self.expression(expression)?)
                        }
                    });
                }
                serialized.join(" ")
            }
        });
        parts.push(format!("WHERE {}", self.group(&ast.where_)?));
        if !ast.group_by.is_empty() {
            let mut keys = Vec::with_capacity(ast.group_by.len());
            for key in &ast.group_by {
                keys.push(match key {
                    GroupKey::Alias { expression, name } => {
                        format!("({} AS ?{name})", self.expression(expression)?)
                    }
                    GroupKey::Expression(Expression::Term(Term::Variable(name))) => {
                        format!("?{name}")
                    }
                    GroupKey::Expression(expression) => {
                        format!("({})", self.expression(expression)?)
                    }
                });
            }
            parts.push(format!("GROUP BY {}", keys.join(" ")));
        }
        if !ast.having.is_empty() {
            let mut entries = Vec::with_capacity(ast.having.len());
            for entry in &ast.having {
                entries.push(format!("({})", self.expression(entry)?));
            }
            parts.push(format!("HAVING {}", entries.join(" ")));
        }
        if !ast.order_by.is_empty() {
            let mut keys = Vec::with_capacity(ast.order_by.len());
            for key in &ast.order_by {
                let direction = if key.descending { "DESC" } else { "ASC" };
                keys.push(format!(
                    "{direction}({})",
                    self.expression(&key.expression)?
                ));
            }
            parts.push(format!("ORDER BY {}", keys.join(" ")));
        }
        if let Some(limit) = ast.limit.or(limit_override) {
            parts.push(format!("LIMIT {limit}"));
        }
        if let Some(offset) = ast.offset {
            parts.push(format!("OFFSET {offset}"));
        }
        Ok(parts.join(" "))
    }
}

/// `serializeReleaseQuery`: canonical SPARQL for a closed AST. `limit_override` replaces an absent LIMIT for the
/// engine text only.
pub fn serialize(ast: &Ast, limit_override: Option<u32>) -> Result<String> {
    let mut serializer = Serializer { emitted: 0 };
    match ast {
        Ast::Ask { where_ } => Ok(format!("ASK WHERE {}", serializer.group(where_)?)),
        Ast::Select(select) => serializer.select(select, limit_override),
    }
}

fn expression_variables(
    value: &Expression,
    output: &mut HashSet<String>,
    outside_aggregates: bool,
) {
    match value {
        Expression::Term(Term::Variable(name)) => {
            output.insert(name.clone());
        }
        Expression::Term(_) => {}
        Expression::Call { args, .. } => {
            for arg in args {
                expression_variables(arg, output, outside_aggregates);
            }
        }
        Expression::In { arg, list, .. } => {
            expression_variables(arg, output, outside_aggregates);
            for item in list {
                expression_variables(item, output, outside_aggregates);
            }
        }
        Expression::Cast { arg, .. } | Expression::Unary { arg, .. } => {
            expression_variables(arg, output, outside_aggregates);
        }
        Expression::Chain { first, rest } => {
            expression_variables(first, output, outside_aggregates);
            for (_, arg) in rest {
                expression_variables(arg, output, outside_aggregates);
            }
        }
        Expression::Exists { group, .. } => group_variables(group, output),
        Expression::Aggregate { arg, .. } => {
            if !outside_aggregates && let Some(arg) = arg {
                expression_variables(arg, output, false);
            }
        }
    }
}

fn element_variables(value: &Element, output: &mut HashSet<String>) {
    match value {
        Element::Triples(patterns) => {
            for entry in patterns {
                for item in [&entry.subject, &entry.object] {
                    if let Term::Variable(name) = item {
                        output.insert(name.clone());
                    }
                }
                if let Predicate::Variable(name) = &entry.predicate {
                    output.insert(name.clone());
                }
            }
        }
        Element::Group(group) | Element::Optional(group) | Element::Minus(group) => {
            group_variables(group, output)
        }
        Element::Union(groups) => {
            for group in groups {
                group_variables(group, output);
            }
        }
        Element::Graph { name, group } => {
            if let Term::Variable(name) = name {
                output.insert(name.clone());
            }
            group_variables(group, output);
        }
        Element::Filter(expression) => expression_variables(expression, output, false),
        Element::Bind {
            expression,
            variable,
        } => {
            expression_variables(expression, output, false);
            output.insert(variable.clone());
        }
        Element::Values { variables, .. } => {
            for name in variables {
                output.insert(name.clone());
            }
        }
    }
}

fn group_variables(value: &Group, output: &mut HashSet<String>) {
    for entry in &value.elements {
        element_variables(entry, output);
    }
}

/// Conservative scope rule: a BIND target must not occur anywhere earlier in its group.
fn check_bind_scopes(value: &Group) -> Result<()> {
    let mut seen = HashSet::new();
    for entry in &value.elements {
        if let Element::Bind { variable, .. } = entry
            && seen.contains(variable)
        {
            return reject("query-invalid");
        }
        element_variables(entry, &mut seen);
        for nested in nested_groups(entry) {
            check_bind_scopes(nested)?;
        }
    }
    Ok(())
}

fn nested_groups(value: &Element) -> Vec<&Group> {
    match value {
        Element::Group(group)
        | Element::Optional(group)
        | Element::Minus(group)
        | Element::Graph { group, .. } => {
            vec![group]
        }
        Element::Union(groups) => groups.iter().collect(),
        Element::Filter(expression) | Element::Bind { expression, .. } => exists_groups(expression),
        Element::Triples(_) | Element::Values { .. } => Vec::new(),
    }
}

fn exists_groups(value: &Expression) -> Vec<&Group> {
    match value {
        Expression::Exists { group, .. } => vec![group],
        Expression::Call { args, .. } => args.iter().flat_map(exists_groups).collect(),
        Expression::In { arg, list, .. } => std::iter::once(arg.as_ref())
            .chain(list.iter())
            .flat_map(exists_groups)
            .collect(),
        Expression::Cast { arg, .. } | Expression::Unary { arg, .. } => exists_groups(arg),
        Expression::Chain { first, rest } => std::iter::once(first.as_ref())
            .chain(rest.iter().map(|(_, arg)| arg))
            .flat_map(exists_groups)
            .collect(),
        Expression::Aggregate { arg, .. } => arg.as_deref().map(exists_groups).unwrap_or_default(),
        Expression::Term(_) => Vec::new(),
    }
}

/// Projection, GROUP BY, HAVING, and ORDER BY expressions: roots that are not inside the WHERE group.
fn solution_expressions(ast: &Ast) -> Vec<&Expression> {
    let Ast::Select(select) = ast else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for item in select.projection.iter().flatten() {
        if let Projection::Expression { expression, .. } = item {
            roots.push(expression);
        }
    }
    roots.extend(select.group_by.iter().map(GroupKey::expression));
    roots.extend(select.having.iter());
    roots.extend(select.order_by.iter().map(|key| &key.expression));
    roots
}

/// Every group pattern the query evaluates: WHERE plus each EXISTS group reached from a solution expression.
fn query_groups(ast: &Ast) -> Vec<&Group> {
    let mut groups = vec![ast.where_()];
    groups.extend(
        solution_expressions(ast)
            .into_iter()
            .flat_map(exists_groups),
    );
    groups
}

fn check_select(ast: &SelectQuery, grouped: bool) -> Result<()> {
    let mut where_variables = HashSet::new();
    group_variables(&ast.where_, &mut where_variables);
    let mut keys: HashSet<&str> = HashSet::new();
    for key in &ast.group_by {
        match key {
            GroupKey::Alias { name, .. } => {
                if where_variables.contains(name) || keys.contains(name.as_str()) {
                    return reject("query-invalid");
                }
                keys.insert(name);
            }
            GroupKey::Expression(Expression::Term(Term::Variable(name))) => {
                keys.insert(name);
            }
            GroupKey::Expression(_) => {}
        }
    }
    if grouped && ast.projection.is_none() {
        return reject("query-invalid");
    }
    let mut projected: HashSet<&str> = HashSet::new();
    for item in ast.projection.iter().flatten() {
        let name = item.name();
        if projected.contains(name) {
            return reject("query-invalid");
        }
        match item {
            Projection::Expression { expression, .. } => {
                if where_variables.contains(name) || keys.contains(name) {
                    return reject("query-invalid");
                }
                if grouped {
                    let mut free = HashSet::new();
                    expression_variables(expression, &mut free, true);
                    if free.iter().any(|name| {
                        !keys.contains(name.as_str()) && !projected.contains(name.as_str())
                    }) {
                        return reject("query-invalid");
                    }
                }
            }
            Projection::Variable(_) => {
                if grouped && !keys.contains(name) {
                    return reject("query-invalid");
                }
            }
        }
        projected.insert(name);
    }
    Ok(())
}

fn expression_depth(value: &Expression) -> usize {
    match value {
        Expression::Term(_) | Expression::Exists { .. } => 1,
        Expression::Aggregate { arg, .. } => 1 + arg.as_deref().map_or(0, expression_depth),
        Expression::Call { args, .. } => 1 + args.iter().map(expression_depth).max().unwrap_or(0),
        Expression::In { arg, list, .. } => {
            1 + std::iter::once(arg.as_ref())
                .chain(list.iter())
                .map(expression_depth)
                .max()
                .unwrap_or(0)
        }
        Expression::Cast { arg, .. } | Expression::Unary { arg, .. } => 1 + expression_depth(arg),
        Expression::Chain { first, rest } => {
            1 + std::iter::once(first.as_ref())
                .chain(rest.iter().map(|(_, arg)| arg))
                .map(expression_depth)
                .max()
                .unwrap_or(0)
        }
    }
}

fn group_expressions<'a>(value: &'a Group, output: &mut Vec<&'a Expression>) {
    for entry in &value.elements {
        if let Element::Filter(expression) | Element::Bind { expression, .. } = entry {
            output.push(expression);
        }
        for nested in nested_groups(entry) {
            group_expressions(nested, output);
        }
    }
}

fn check_expression_depth(ast: &Ast) -> Result<()> {
    let mut roots = Vec::new();
    for group in query_groups(ast) {
        group_expressions(group, &mut roots);
    }
    roots.extend(solution_expressions(ast));
    if roots
        .into_iter()
        .any(|root| expression_depth(root) > L::MAX_EXPRESSION_DEPTH)
    {
        return reject("depth-limit");
    }
    Ok(())
}

/// `parseReleaseQuery` over UTF-16 code units: parse, validate, and canonicalize.
pub fn parse_utf16(text: &[u16]) -> Result<ParsedReleaseQuery> {
    let parsed = parse_ast(text)?;
    let ast = parsed.ast;
    check_expression_depth(&ast)?;
    for group in query_groups(&ast) {
        check_bind_scopes(group)?;
    }
    if let Ast::Select(select) = &ast {
        check_select(select, parsed.grouped)?;
    }
    let canonical = serialize(&ast, None)?;
    let engine_query = match &ast {
        Ast::Select(select) if select.limit.is_none() => {
            serialize(&ast, Some(L::MAX_RESULT_ROWS + 1))?
        }
        _ => canonical.clone(),
    };
    if engine_query.len() > L::MAX_ENGINE_QUERY_BYTES {
        return reject("complexity-limit");
    }
    let digest = Sha256::digest(format!("{canonical}\n").as_bytes());
    let query_sha256 = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let projection = match &ast {
        Ast::Ask { .. } => Some(Vec::new()),
        Ast::Select(SelectQuery {
            projection: None, ..
        }) => None,
        Ast::Select(SelectQuery {
            projection: Some(items),
            ..
        }) => Some(items.iter().map(|item| item.name().to_owned()).collect()),
    };
    Ok(ParsedReleaseQuery {
        form: ast.form(),
        ast,
        canonical,
        query_sha256,
        engine_query,
        projection,
        variables: parsed.variables,
    })
}
