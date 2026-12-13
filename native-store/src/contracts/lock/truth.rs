//! truth.ts: the cross-field rules of a schema-valid lock, in the TypeScript's order and with its messages.

use std::collections::{HashMap, HashSet};

use erden_package_format::version_order::satisfies_range;

use super::model::*;
use super::projection::{ProjectionInput, manifest_dependency_projection_sha256};
use crate::contracts::identity::is_scoped_alias;
use crate::js::compare_utf16;

fn truth(message: impl Into<String>) -> LockfileError {
    LockfileError::new(LockfileErrorCode::Truth, message)
}

fn assert_strict_order<'a>(
    keys: impl Iterator<Item = &'a str>,
    label: &str,
) -> Result<(), LockfileError> {
    let mut previous: Option<&str> = None;
    for current in keys {
        if let Some(previous) = previous
            && compare_utf16(previous, current).is_ge()
        {
            return Err(truth(format!(
                "{label} must be strictly UTF-16 ordered and unique"
            )));
        }
        previous = Some(current);
    }
    Ok(())
}

fn assert_acyclic(
    order: &[&str],
    packages: &HashMap<&str, &LockPackageNode>,
) -> Result<(), LockfileError> {
    let mut complete: HashSet<&str> = HashSet::new();
    for &root in order {
        if complete.contains(root) {
            continue;
        }
        let mut active: HashSet<&str> = HashSet::from([root]);
        let mut stack: Vec<(&str, usize)> = vec![(root, 0)];
        while !stack.is_empty() {
            if stack.len() > limits::MAX_GRAPH_DEPTH {
                return Err(truth(
                    "The locked package graph exceeds the maximum dependency depth",
                ));
            }
            let (iri, next) = *stack.last().expect("non-empty");
            let edges: &[LockPackageEdge] =
                packages.get(iri).map_or(&[], |node| &node.dependencies);
            let Some(edge) = edges.get(next) else {
                stack.pop();
                active.remove(iri);
                complete.insert(iri);
                continue;
            };
            stack.last_mut().expect("non-empty").1 += 1;
            let target = edge.canonical_iri.as_str();
            if active.contains(target) {
                return Err(truth(format!(
                    "The locked package graph contains a dependency cycle at {target}"
                )));
            }
            if !complete.contains(target) {
                active.insert(target);
                stack.push((target, 0));
            }
        }
    }
    Ok(())
}

/// `assertLockfileTruth`.
pub fn assert_lockfile_truth(lock: &LockfileV1) -> Result<(), LockfileError> {
    if lock.direct_dependencies.len() > limits::MAX_DIRECT_DEPENDENCIES
        || lock.alias_mappings.len() > limits::MAX_ALIAS_MAPPINGS
        || lock.packages.len() > limits::MAX_PACKAGES
    {
        return Err(truth("The lockfile exceeds a closed v1 collection bound"));
    }
    let mut edge_count = 0usize;
    for node in &lock.packages {
        edge_count += node.dependencies.len();
        if edge_count > limits::MAX_EDGES {
            return Err(truth(
                "The lockfile exceeds the closed v1 dependency-edge bound",
            ));
        }
    }
    assert_strict_order(
        lock.direct_dependencies
            .iter()
            .map(|d| d.identifier.as_str()),
        "Direct dependencies",
    )?;
    assert_strict_order(
        lock.alias_mappings.iter().map(|m| m.alias.as_str()),
        "Alias mappings",
    )?;
    assert_strict_order(
        lock.packages.iter().map(|p| p.canonical_iri.as_str()),
        "Locked packages",
    )?;
    for node in &lock.packages {
        assert_strict_order(
            node.dependencies.iter().map(|e| e.canonical_iri.as_str()),
            &format!("Dependencies of {}", node.canonical_iri),
        )?;
    }
    if lock.counts.direct_dependencies != lock.direct_dependencies.len() as u64
        || lock.counts.alias_mappings != lock.alias_mappings.len() as u64
        || lock.counts.packages != lock.packages.len() as u64
        || lock.counts.edges != edge_count as u64
    {
        return Err(truth(
            "Lockfile counts do not match their canonical collections",
        ));
    }
    let projection = ProjectionInput {
        canonical_iri: lock.root.canonical_iri.clone(),
        alias: lock.root.alias.clone(),
        registry_origin: lock.registry_origin.clone(),
        dependencies: lock
            .direct_dependencies
            .iter()
            .map(|d| (d.identifier.clone(), d.requested.clone()))
            .collect(),
    };
    let digest = manifest_dependency_projection_sha256(&projection)?;
    if lock.manifest_dependency_sha256 != digest {
        return Err(truth(
            "The manifest dependency projection digest does not match the lockfile root and direct dependencies",
        ));
    }
    let has_direct = !lock.direct_dependencies.is_empty();
    let presence_wrong = if has_direct {
        lock.registry_origin.is_none() || lock.packages.is_empty()
    } else {
        lock.registry_origin.is_some()
            || !lock.alias_mappings.is_empty()
            || !lock.packages.is_empty()
    };
    if presence_wrong {
        return Err(truth(
            "Registry and graph presence must exactly match the nonempty direct dependency closure",
        ));
    }
    let expected: Vec<(&str, &str)> = lock
        .direct_dependencies
        .iter()
        .filter(|d| is_scoped_alias(&d.identifier))
        .map(|d| (d.identifier.as_str(), d.canonical_iri.as_str()))
        .collect();
    if expected.len() != lock.alias_mappings.len()
        || expected
            .iter()
            .zip(&lock.alias_mappings)
            .any(|((alias, iri), actual)| actual.alias != *alias || actual.canonical_iri != *iri)
    {
        return Err(truth(
            "Alias mappings must exactly match all authored alias dependencies",
        ));
    }
    let mut packages: HashMap<&str, &LockPackageNode> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for node in &lock.packages {
        if packages.insert(node.canonical_iri.as_str(), node).is_none() {
            order.push(node.canonical_iri.as_str());
        }
    }
    if packages.contains_key(lock.root.canonical_iri.as_str()) {
        return Err(truth(
            "The root project cannot appear in its own locked package graph",
        ));
    }
    for direct in &lock.direct_dependencies {
        if !is_scoped_alias(&direct.identifier) && direct.identifier != direct.canonical_iri {
            return Err(truth(
                "A canonical direct dependency identifier cannot retarget to another ontology IRI",
            ));
        }
        let matches = packages
            .get(direct.canonical_iri.as_str())
            .is_some_and(|node| {
                node.version == direct.version
                    && node.archive_sha256 == direct.archive_sha256
                    && satisfies_range(&node.version, &direct.requested)
            });
        if !matches {
            return Err(truth(format!(
                "Direct dependency {} does not match its canonical locked package",
                direct.identifier
            )));
        }
    }
    for node in &lock.packages {
        for edge in &node.dependencies {
            let matches = edge.canonical_iri != node.canonical_iri
                && packages
                    .get(edge.canonical_iri.as_str())
                    .is_some_and(|target| {
                        target.version == edge.version
                            && target.archive_sha256 == edge.archive_sha256
                            && satisfies_range(&target.version, &edge.requested)
                    });
            if !matches {
                return Err(truth(format!(
                    "Locked edge from {} does not match its canonical target",
                    node.canonical_iri
                )));
            }
        }
    }
    assert_acyclic(&order, &packages)?;
    let mut reachable: HashSet<&str> = HashSet::new();
    let mut pending: Vec<&str> = lock
        .direct_dependencies
        .iter()
        .map(|d| d.canonical_iri.as_str())
        .collect();
    while let Some(iri) = pending.pop() {
        if !reachable.insert(iri) {
            continue;
        }
        if let Some(node) = packages.get(iri) {
            pending.extend(node.dependencies.iter().map(|e| e.canonical_iri.as_str()));
        }
    }
    if reachable.len() != packages.len() || packages.keys().any(|iri| !reachable.contains(iri)) {
        return Err(truth(
            "The lockfile contains a package that is unreachable from the direct dependency set",
        ));
    }
    Ok(())
}
