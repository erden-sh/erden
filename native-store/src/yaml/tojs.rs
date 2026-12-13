// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! `document.toJS({ maxAliasCount })` (nodes/toJS.js, Alias.js, addPairToJSMap.js).

use std::collections::HashMap;

use erden_package_format::js::number_to_string;

use super::{Document, Key, Node, NodeKind, Pair, ScalarValue, SeqItem, ToJsError, Value};

struct AnchorData {
    count: i64,
    alias_count: i64,
    /// None while the anchored collection is still being built.
    res: Option<Value>,
}

struct Ctx<'a> {
    /// Anchored nodes and aliases in document order (the `aliasResolveCache`).
    nodes: Vec<&'a Node>,
    anchors: HashMap<*const Node, AnchorData>,
    max_alias_count: i64,
}

fn reference(message: impl Into<String>) -> ToJsError {
    ToJsError {
        message: message.into(),
    }
}

fn collect<'a>(node: &'a Node, nodes: &mut Vec<&'a Node>) {
    if matches!(node.kind, NodeKind::Alias(_)) || node.anchor.is_some() {
        nodes.push(node);
    }
    match &node.kind {
        NodeKind::Map(pairs) => pairs.iter().for_each(|pair| collect_pair(pair, nodes)),
        NodeKind::Seq(items) => items.iter().for_each(|item| match item {
            SeqItem::Node(node) => collect(node, nodes),
            SeqItem::Pair(pair) => collect_pair(pair, nodes),
        }),
        _ => {}
    }
}

fn collect_pair<'a>(pair: &'a Pair, nodes: &mut Vec<&'a Node>) {
    collect(&pair.key, nodes);
    if let Some(value) = &pair.value {
        collect(value, nodes);
    }
}

impl<'a> Ctx<'a> {
    /// `alias.resolve(doc)`: the last node before the alias with its anchor.
    fn find(&self, alias: &Node, source: &str) -> Option<&'a Node> {
        let mut found = None;
        for &node in &self.nodes {
            if std::ptr::eq(node, alias) {
                break;
            }
            if node.anchor.as_deref() == Some(source) {
                found = Some(node);
            }
        }
        found
    }

    fn alias_count(&self, node: &Node) -> i64 {
        match &node.kind {
            NodeKind::Alias(source) => {
                let Some(found) = self.find(node, source) else {
                    return 0;
                };
                self.anchors
                    .get(&(found as *const Node))
                    .map_or(0, |data| data.count * data.alias_count)
            }
            NodeKind::Map(pairs) => pairs
                .iter()
                .map(|pair| self.pair_alias_count(pair))
                .max()
                .unwrap_or(0),
            NodeKind::Seq(items) => items
                .iter()
                .map(|item| match item {
                    SeqItem::Node(node) => self.alias_count(node),
                    SeqItem::Pair(pair) => self.pair_alias_count(pair),
                })
                .max()
                .unwrap_or(0),
            NodeKind::Scalar(_) => 1,
        }
    }

    fn pair_alias_count(&self, pair: &Pair) -> i64 {
        let value = pair
            .value
            .as_ref()
            .map_or(1, |value| self.alias_count(value));
        self.alias_count(&pair.key).max(value)
    }

    /// `alias.resolve(doc, ctx)`: the anchored node, counted against the alias limit.
    fn resolve_node(
        &mut self,
        alias: &'a Node,
        source: &str,
    ) -> Result<Option<&'a Node>, ToJsError> {
        if self.max_alias_count == 0 {
            return Err(reference("Alias resolution is disabled"));
        }
        let Some(found) = self.find(alias, source) else {
            return Ok(None);
        };
        let key = found as *const Node;
        if !self.anchors.contains_key(&key) {
            self.convert(found)?;
        }
        if self.max_alias_count >= 0 {
            let alias_count = if self.anchors[&key].alias_count == 0 {
                self.alias_count(found)
            } else {
                self.anchors[&key].alias_count
            };
            let data = self.anchors.get_mut(&key).expect("anchor data");
            data.count += 1;
            data.alias_count = alias_count;
            if data.count.saturating_mul(data.alias_count) > self.max_alias_count {
                return Err(reference(
                    "Excessive alias count indicates a resource exhaustion attack",
                ));
            }
        }
        Ok(Some(found))
    }

    /// `alias.toJSON(arg, ctx)`.
    fn resolve_alias(&mut self, alias: &'a Node, source: &str) -> Result<Value, ToJsError> {
        let Some(found) = self.resolve_node(alias, source)? else {
            return Err(reference(format!(
                "Unresolved alias (the anchor must be set before the alias): {source}"
            )));
        };
        match &self.anchors[&(found as *const Node)].res {
            Some(res) => Ok(res.clone()),
            // The package hands back the collection it is still filling, which makes a cyclic value.
            None => Err(reference(
                "Cyclic alias references are not supported by the port",
            )),
        }
    }

    fn convert(&mut self, node: &'a Node) -> Result<Value, ToJsError> {
        let anchored = node.anchor.is_some() && !matches!(node.kind, NodeKind::Alias(_));
        if anchored {
            self.anchors.insert(
                node as *const Node,
                AnchorData {
                    count: 1,
                    alias_count: 0,
                    res: None,
                },
            );
        }
        let res = match &node.kind {
            NodeKind::Scalar(value) => Ok(scalar(value)),
            NodeKind::Alias(source) => self.resolve_alias(node, source),
            NodeKind::Seq(items) if node.tag.as_deref() == Some(OMAP_TAG) => self.omap(items),
            NodeKind::Map(pairs) if node.tag.as_deref() == Some(SET_TAG) => {
                // A Set of the converted keys; the values are not converted.
                for pair in pairs {
                    self.convert(&pair.key)?;
                }
                Ok(Value::Opaque("Set".to_owned()))
            }
            NodeKind::Seq(items) => {
                let mut seq = Vec::with_capacity(items.len());
                for item in items {
                    seq.push(match item {
                        SeqItem::Node(node) => self.convert(node)?,
                        SeqItem::Pair(pair) => {
                            let mut map = Vec::new();
                            self.add_pair(&mut map, pair)?;
                            Value::Map(map)
                        }
                    });
                }
                Ok(Value::Seq(seq))
            }
            NodeKind::Map(pairs) => {
                let mut map = Vec::with_capacity(pairs.len());
                for pair in pairs {
                    self.add_pair(&mut map, pair)?;
                }
                Ok(Value::Map(map))
            }
        }?;
        if anchored && let Some(data) = self.anchors.get_mut(&(node as *const Node)) {
            data.res = Some(res.clone());
        }
        Ok(res)
    }

    /// `YAMLOMap.toJSON`: a Map, which refuses a repeated key.
    fn omap(&mut self, items: &'a [SeqItem]) -> Result<Value, ToJsError> {
        let mut keys: Vec<Value> = Vec::new();
        for item in items {
            let key = match item {
                SeqItem::Pair(pair) => {
                    let key = self.convert(&pair.key)?;
                    if let Some(value) = &pair.value {
                        self.convert(value)?;
                    }
                    key
                }
                SeqItem::Node(node) => self.convert(node)?,
            };
            if keys.iter().any(|k| same_value_zero(k, &key)) {
                return Err(reference("Ordered maps must not include duplicate keys"));
            }
            keys.push(key);
        }
        Ok(Value::Opaque("Map".to_owned()))
    }

    /// `addMergeToJSMap`: the entries of the source map (or of each map of a source sequence) that the map lacks.
    fn merge(
        &mut self,
        map: &mut Vec<(Key, Value)>,
        value: Option<&'a Node>,
    ) -> Result<(), ToJsError> {
        let source = self.resolve_merge_source(value)?;
        match source.map(|node| &node.kind) {
            Some(NodeKind::Seq(items)) => {
                for item in items {
                    match item {
                        SeqItem::Node(node) => self.merge_value(map, Some(node))?,
                        SeqItem::Pair(_) => {
                            return Err(reference("Merge sources must be maps or map aliases"));
                        }
                    }
                }
                Ok(())
            }
            _ => self.merge_value(map, source),
        }
    }

    fn resolve_merge_source(
        &mut self,
        value: Option<&'a Node>,
    ) -> Result<Option<&'a Node>, ToJsError> {
        match value {
            Some(node) => match &node.kind {
                NodeKind::Alias(source) => self.resolve_node(node, source),
                _ => Ok(Some(node)),
            },
            None => Ok(None),
        }
    }

    fn merge_value(
        &mut self,
        map: &mut Vec<(Key, Value)>,
        value: Option<&'a Node>,
    ) -> Result<(), ToJsError> {
        let source = self.resolve_merge_source(value)?;
        let Some(Node {
            kind: NodeKind::Map(pairs),
            ..
        }) = source
        else {
            return Err(reference("Merge sources must be maps or map aliases"));
        };
        // `source.toJSON(null, ctx, Map)`, then each entry the map does not have yet.
        let mut entries: Vec<(Value, Value)> = Vec::new();
        for pair in pairs {
            let key = self.convert(&pair.key)?;
            let value = match &pair.value {
                Some(value) => self.convert(value)?,
                None => Value::Null,
            };
            match entries.iter_mut().find(|(k, _)| same_value_zero(k, &key)) {
                Some(entry) => entry.1 = value,
                None => entries.push((key, value)),
            }
        }
        for (key, value) in entries {
            let name = property_name(&key);
            if !map.iter().any(|(existing, _)| *existing == name) {
                map.push((name, value));
            }
        }
        Ok(())
    }

    fn add_pair(&mut self, map: &mut Vec<(Key, Value)>, pair: &'a Pair) -> Result<(), ToJsError> {
        if let NodeKind::Scalar(ScalarValue::Opaque(kind)) = &pair.key.kind
            && kind == "Symbol"
        {
            return self.merge(map, pair.value.as_ref());
        }
        let js_key = self.convert(&pair.key)?;
        let key = string_key(&pair.key, &js_key);
        let value = match &pair.value {
            Some(value) => self.convert(value)?,
            None => Value::Null,
        };
        match map.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) => entry.1 = value,
            None => map.push((key, value)),
        }
        Ok(())
    }
}

const SET_TAG: &str = "tag:yaml.org,2002:set";
const OMAP_TAG: &str = "tag:yaml.org,2002:omap";

/// `SameValueZero` of two converted values; objects are never the same here.
fn same_value_zero(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::IllFormed(x), Value::IllFormed(y)) => x == y,
        _ => false,
    }
}

/// The property name JavaScript makes of a value (`String(value)`).
fn property_name(value: &Value) -> Key {
    match value {
        Value::Null => Key::new("null"),
        Value::Bool(b) => Key::new(&b.to_string()),
        Value::Number(n) => Key::new(&number_to_string(*n)),
        Value::String(s) => Key::new(s),
        Value::IllFormed(units) => Key(units.clone()),
        Value::Seq(_) => Key::new("[array]"),
        Value::Map(_) => Key::new("[object Object]"),
        Value::Opaque(kind) => Key::new(&format!("[object {kind}]")),
        // `String(buffer)`: UTF-8, invalid sequences replaced.
        Value::Bytes(bytes) => Key::new(&String::from_utf8_lossy(bytes)),
    }
}

fn scalar(value: &ScalarValue) -> Value {
    match value {
        ScalarValue::Opaque(kind) => Value::Opaque(kind.clone()),
        ScalarValue::Bytes(bytes) => Value::Bytes(bytes.clone()),
        ScalarValue::IllFormed(units) => Value::IllFormed(units.clone()),
        ScalarValue::Null => Value::Null,
        ScalarValue::Bool(b) => Value::Bool(*b),
        ScalarValue::Number(n) => Value::Number(*n),
        ScalarValue::String(s) => Value::String(s.clone()),
    }
}

/// `stringifyKey`: the property name of a map key.
fn string_key(key: &Node, js_key: &Value) -> Key {
    match js_key {
        Value::Null => Key(Vec::new()),
        Value::Bool(b) => Key::new(&b.to_string()),
        Value::Number(n) => Key::new(&number_to_string(*n)),
        Value::String(s) => Key::new(s),
        Value::IllFormed(units) => Key(units.clone()),
        // The package stringifies a collection key as flow YAML; the port writes a close approximation.
        Value::Seq(_) | Value::Map(_) | Value::Opaque(_) | Value::Bytes(_) => match &key.kind {
            NodeKind::Alias(source) => Key::new(&format!("*{source}")),
            _ => Key::new(&flow_text(key)),
        },
    }
}

fn flow_text(node: &Node) -> String {
    match &node.kind {
        NodeKind::Scalar(value) => match value {
            ScalarValue::Null => String::new(),
            ScalarValue::Bool(b) => b.to_string(),
            ScalarValue::Number(n) => number_to_string(*n),
            ScalarValue::String(s) => s.clone(),
            ScalarValue::Opaque(kind) => kind.clone(),
            ScalarValue::Bytes(_) => "Uint8Array".to_owned(),
            ScalarValue::IllFormed(units) => String::from_utf16_lossy(units),
        },
        NodeKind::Alias(source) => format!("*{source}"),
        NodeKind::Seq(items) if items.is_empty() => "[]".to_owned(),
        NodeKind::Map(pairs) if pairs.is_empty() => "{}".to_owned(),
        NodeKind::Seq(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    SeqItem::Node(node) => flow_text(node),
                    SeqItem::Pair(pair) => pair_text(pair),
                })
                .collect();
            format!("[ {} ]", parts.join(", "))
        }
        NodeKind::Map(pairs) => {
            let parts: Vec<String> = pairs.iter().map(pair_text).collect();
            format!("{{ {} }}", parts.join(", "))
        }
    }
}

fn pair_text(pair: &Pair) -> String {
    match &pair.value {
        Some(value) => format!("{}: {}", flow_text(&pair.key), flow_text(value)),
        None => flow_text(&pair.key),
    }
}

/// `document.toJS({ maxAliasCount })`.
pub(super) fn to_js(document: &Document, max_alias_count: i64) -> Result<Value, ToJsError> {
    let Some(contents) = &document.contents else {
        return Ok(Value::Null);
    };
    let mut nodes = Vec::new();
    collect(contents, &mut nodes);
    let mut ctx = Ctx {
        nodes,
        anchors: HashMap::new(),
        max_alias_count,
    };
    ctx.convert(contents)
}
