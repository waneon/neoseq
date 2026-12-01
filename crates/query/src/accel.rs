//! Physical rewrites that narrow work before Oxigraph evaluates the full query.
//!
//! Each rewrite is equivalent to the authored algebra: Oxigraph still evaluates
//! the complete query over the narrowed input, so it remains the final check.

use crate::api::term_error;
use crate::index::postings::{Comparison, PropertyIndex, ordered_value};
use crate::index::text::TextIndex;
use crate::sandbox::{TextCall, TextNeedle, binding_literal, resolve_text_needle};
use crate::vocab::{NEO_CONTENT, NEO_NAME, named, text_function};
use crate::{QueryError, RdfTerm};
use oxigraph::model::{Literal, Term, Variable, vocab::rdf};
use roaring::RoaringBitmap;
use spargebra::Query;
use spargebra::algebra::{Expression, Function, GraphPattern, OrderExpression};
use spargebra::term::{GroundTerm, NamedNodePattern, TermPattern, TriplePattern};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};

pub(crate) const MIN_TOP_K_ENTITY_COUNT: usize = 12_000;
pub(crate) const MIN_TOP_K_CANDIDATE_COUNT: u64 = 5_000;
/// The optimizer sizes a pattern with a bound predicate and object at 10,000
/// rows whatever the graph holds. A larger candidate table stops leading the
/// join and is re-scanned once per scanned entity instead, so beyond this a
/// filtered scan is the faster plan.
pub(crate) const MAX_INJECTED_TEXT_CANDIDATES: usize = 5_000;

pub(crate) struct SimpleCore<'a> {
    mandatory: Vec<&'a TriplePattern>,
    optional: Vec<&'a TriplePattern>,
    filters: Vec<&'a Expression>,
}

pub(crate) enum TopKOrder {
    Subject { descending: bool },
    Property { predicate: String, descending: bool },
}

pub(crate) fn select_top_k_candidates(
    query: &Query,
    bindings: &BTreeMap<String, RdfTerm>,
    text_index: &TextIndex,
    property_index: &PropertyIndex,
    normalized_text: &HashMap<String, String>,
) -> Result<Option<Vec<String>>, QueryError> {
    // Below this measured crossover, even analyzing and intersecting sidecar
    // postings costs more than letting Oxigraph execute the full query.
    if text_index.len() < MIN_TOP_K_ENTITY_COUNT {
        return Ok(None);
    }
    let pattern = match query {
        Query::Select { pattern, .. } => pattern,
        Query::Ask { .. } | Query::Construct { .. } | Query::Describe { .. } => return Ok(None),
    };
    let Some((core, order, take)) = top_k_parts(pattern) else {
        return Ok(None);
    };
    let Some(simple) = simple_core(core) else {
        return Ok(None);
    };
    let Some(root) = simple_root(&simple) else {
        return Ok(None);
    };
    if !optional_connected(&simple.optional, &root) {
        return Ok(None);
    }

    let mut variable_predicates = HashMap::<Variable, String>::new();
    let mut optional_predicates = HashMap::<Variable, String>::new();
    let mut candidates = None::<RoaringBitmap>;
    let mut deferred = Vec::new();
    let mut has_type = false;
    for triple in &simple.mandatory {
        let TermPattern::Variable(subject) = &triple.subject else {
            return Ok(None);
        };
        if *subject != root {
            return Ok(None);
        }
        let NamedNodePattern::NamedNode(predicate) = &triple.predicate else {
            return Ok(None);
        };
        let predicate = predicate.as_str().to_owned();
        if predicate == rdf::TYPE.as_str() {
            has_type = true;
        }
        match &triple.object {
            TermPattern::NamedNode(value) => intersect_candidates(
                &mut candidates,
                property_index.exact(&predicate, &value.clone().into()),
            ),
            TermPattern::Literal(value) => intersect_candidates(
                &mut candidates,
                property_index.exact(&predicate, &value.clone().into()),
            ),
            TermPattern::Variable(variable) => {
                if let Some(value) = binding_term(variable, bindings)? {
                    intersect_candidates(&mut candidates, property_index.exact(&predicate, &value));
                } else {
                    if variable_predicates
                        .insert(variable.clone(), predicate.clone())
                        .is_some_and(|previous| previous != predicate)
                    {
                        return Ok(None);
                    }
                    deferred.push((variable.clone(), predicate));
                }
            }
            TermPattern::BlankNode(_) => return Ok(None),
        }
    }
    if !has_type {
        return Ok(None);
    }
    for triple in &simple.optional {
        let (
            TermPattern::Variable(subject),
            NamedNodePattern::NamedNode(predicate),
            TermPattern::Variable(variable),
        ) = (&triple.subject, &triple.predicate, &triple.object)
        else {
            continue;
        };
        if *subject == root {
            optional_predicates
                .entry(variable.clone())
                .or_insert_with(|| predicate.as_str().to_owned());
        }
    }

    let mut used_variables = HashSet::new();
    for filter in &simple.filters {
        let mut leaves = Vec::new();
        if !filter_leaves(filter, &mut leaves) {
            return Ok(None);
        }
        for leaf in leaves {
            match leaf {
                Expression::FunctionCall(Function::Custom(function), arguments)
                    if text_function(function.as_str()).is_some() =>
                {
                    let [Expression::Variable(content), needle] = arguments.as_slice() else {
                        return Ok(None);
                    };
                    let Some(predicate) = variable_predicates.get(content) else {
                        return Ok(None);
                    };
                    if predicate != NEO_CONTENT && predicate != NEO_NAME {
                        return Ok(None);
                    }
                    let Some(needle) = expression_literal(needle, bindings)? else {
                        return Ok(None);
                    };
                    // Text that starts or ends with the needle also contains
                    // it, so the containing candidates cover every position.
                    let Some(matches) = text_index.candidate_ids(&needle, normalized_text) else {
                        return Ok(None);
                    };
                    intersect_candidates(&mut candidates, matches);
                    used_variables.insert(content.clone());
                }
                Expression::Equal(left, right)
                | Expression::Less(left, right)
                | Expression::LessOrEqual(left, right)
                | Expression::Greater(left, right)
                | Expression::GreaterOrEqual(left, right) => {
                    let comparison = match leaf {
                        Expression::Equal(_, _) => Comparison::Equal,
                        Expression::Less(_, _) => Comparison::Less,
                        Expression::LessOrEqual(_, _) => Comparison::LessOrEqual,
                        Expression::Greater(_, _) => Comparison::Greater,
                        Expression::GreaterOrEqual(_, _) => Comparison::GreaterOrEqual,
                        _ => unreachable!(),
                    };
                    let Some((variable, value, comparison)) =
                        comparison_parts(left, right, comparison, bindings)?
                    else {
                        return Ok(None);
                    };
                    let Some(predicate) = variable_predicates.get(&variable) else {
                        return Ok(None);
                    };
                    let matches = if let Some(value) = ordered_value(&value) {
                        property_index.compare(predicate, comparison, &value)
                    } else if matches!(comparison, Comparison::Equal) {
                        property_index.exact(predicate, &value)
                    } else {
                        return Ok(None);
                    };
                    intersect_candidates(&mut candidates, matches);
                    used_variables.insert(variable);
                }
                Expression::In(left, values) => {
                    let Expression::Variable(variable) = left.as_ref() else {
                        return Ok(None);
                    };
                    let Some(predicate) = variable_predicates.get(variable) else {
                        return Ok(None);
                    };
                    let mut matches = RoaringBitmap::new();
                    for value in values {
                        let Some(value) = expression_term(value, bindings)? else {
                            return Ok(None);
                        };
                        if let Some(value) = ordered_value(&value) {
                            matches |= property_index.compare(predicate, Comparison::Equal, &value);
                        } else {
                            matches |= property_index.exact(predicate, &value);
                        }
                    }
                    intersect_candidates(&mut candidates, matches);
                    used_variables.insert(variable.clone());
                }
                _ => return Ok(None),
            }
        }
    }
    for (variable, predicate) in deferred {
        if used_variables.contains(&variable) {
            continue;
        }
        if predicate == NEO_CONTENT || predicate == NEO_NAME {
            continue;
        }
        intersect_candidates(&mut candidates, property_index.presence(&predicate));
    }
    let Some(candidates) = candidates else {
        return Ok(None);
    };
    let order = match top_k_order(
        order,
        &root,
        &variable_predicates,
        &optional_predicates,
        property_index,
    ) {
        Some(order) => order,
        None => return Ok(None),
    };
    // Building the bounded RDF dataset has a fixed cost. For small candidate
    // sets Oxigraph's native top-k is cheaper; the sidecar wins beyond this
    // measured crossover.
    if candidates.len() < MIN_TOP_K_CANDIDATE_COUNT {
        return Ok(None);
    }
    let selected = match order {
        TopKOrder::Subject { descending } => {
            if descending {
                let mut subjects = BinaryHeap::<Reverse<String>>::new();
                for subject in candidates.iter().filter_map(|id| text_index.subject(id)) {
                    if subjects.len() < take {
                        subjects.push(Reverse(subject.to_owned()));
                    } else if subjects
                        .peek()
                        .is_some_and(|smallest| subject > smallest.0.as_str())
                    {
                        subjects.pop();
                        subjects.push(Reverse(subject.to_owned()));
                    }
                }
                let mut subjects = subjects
                    .into_iter()
                    .map(|Reverse(subject)| subject)
                    .collect::<Vec<_>>();
                subjects.sort_by(|left, right| right.cmp(left));
                subjects
            } else {
                let mut subjects = BinaryHeap::<String>::new();
                for subject in candidates.iter().filter_map(|id| text_index.subject(id)) {
                    if subjects.len() < take {
                        subjects.push(subject.to_owned());
                    } else if subjects
                        .peek()
                        .is_some_and(|largest| subject < largest.as_str())
                    {
                        subjects.pop();
                        subjects.push(subject.to_owned());
                    }
                }
                let mut subjects = subjects.into_vec();
                subjects.sort();
                subjects
            }
        }
        TopKOrder::Property {
            predicate,
            descending,
        } => property_index.ordered_subjects(&predicate, &candidates, descending, take, text_index),
    };
    Ok(Some(selected))
}

pub(crate) fn top_k_parts(
    pattern: &GraphPattern,
) -> Option<(&GraphPattern, &[OrderExpression], usize)> {
    let mut current = pattern;
    let mut order = None;
    let mut slice = None;
    loop {
        current = match current {
            GraphPattern::Slice {
                inner,
                start,
                length: Some(length),
            } if slice.is_none() => {
                slice = start.checked_add(*length);
                inner
            }
            GraphPattern::OrderBy { inner, expression } if order.is_none() => {
                order = Some(expression.as_slice());
                inner
            }
            GraphPattern::Project { inner, .. } => inner,
            GraphPattern::Distinct { .. }
            | GraphPattern::Reduced { .. }
            | GraphPattern::Group { .. } => return None,
            _ => break,
        };
    }
    Some((current, order?, slice?))
}

pub(crate) fn simple_core(pattern: &GraphPattern) -> Option<SimpleCore<'_>> {
    let mut result = SimpleCore {
        mandatory: Vec::new(),
        optional: Vec::new(),
        filters: Vec::new(),
    };
    if collect_simple_core(pattern, &mut result) {
        Some(result)
    } else {
        None
    }
}

pub(crate) fn collect_simple_core<'a>(
    pattern: &'a GraphPattern,
    result: &mut SimpleCore<'a>,
) -> bool {
    match pattern {
        GraphPattern::Bgp { patterns } => result.mandatory.extend(patterns),
        GraphPattern::Join { left, right } => {
            return collect_simple_core(left, result) && collect_simple_core(right, result);
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            if expression.is_some() {
                return false;
            }
            if !collect_simple_core(left, result)
                || !collect_optional_triples(right, &mut result.optional)
            {
                return false;
            }
        }
        GraphPattern::Filter { expr, inner } => {
            if !collect_simple_core(inner, result) {
                return false;
            }
            result.filters.push(expr);
        }
        GraphPattern::Extend { inner, .. } => return collect_simple_core(inner, result),
        GraphPattern::Path { .. }
        | GraphPattern::Values { .. }
        | GraphPattern::Lateral { .. }
        | GraphPattern::Union { .. }
        | GraphPattern::Graph { .. }
        | GraphPattern::Minus { .. }
        | GraphPattern::Service { .. }
        | GraphPattern::OrderBy { .. }
        | GraphPattern::Project { .. }
        | GraphPattern::Distinct { .. }
        | GraphPattern::Reduced { .. }
        | GraphPattern::Slice { .. }
        | GraphPattern::Group { .. } => return false,
    }
    true
}

pub(crate) fn collect_optional_triples<'a>(
    pattern: &'a GraphPattern,
    triples: &mut Vec<&'a TriplePattern>,
) -> bool {
    match pattern {
        GraphPattern::Bgp { patterns } => triples.extend(patterns),
        GraphPattern::Join { left, right } => {
            return collect_optional_triples(left, triples)
                && collect_optional_triples(right, triples);
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            if expression.is_some() {
                return false;
            }
            return collect_optional_triples(left, triples)
                && collect_optional_triples(right, triples);
        }
        _ => return false,
    }
    true
}

pub(crate) fn optional_connected(triples: &[&TriplePattern], root: &Variable) -> bool {
    let mut depths = HashMap::from([(root.clone(), 0_u8)]);
    let mut remaining = (0..triples.len()).collect::<BTreeSet<_>>();
    loop {
        let mut resolved = Vec::new();
        for index in &remaining {
            let triple = triples[*index];
            let (TermPattern::Variable(subject), NamedNodePattern::NamedNode(_)) =
                (&triple.subject, &triple.predicate)
            else {
                return false;
            };
            let Some(depth) = depths.get(subject).copied() else {
                continue;
            };
            if depth > 2 {
                return false;
            }
            if let TermPattern::Variable(object) = &triple.object {
                depths.entry(object.clone()).or_insert(depth + 1);
            }
            resolved.push(*index);
        }
        if resolved.is_empty() {
            return remaining.is_empty();
        }
        for index in resolved {
            remaining.remove(&index);
        }
    }
}

pub(crate) fn simple_root(simple: &SimpleCore<'_>) -> Option<Variable> {
    let mut root = None;
    for triple in &simple.mandatory {
        let (
            TermPattern::Variable(subject),
            NamedNodePattern::NamedNode(predicate),
            TermPattern::NamedNode(kind),
        ) = (&triple.subject, &triple.predicate, &triple.object)
        else {
            continue;
        };
        if predicate.as_str() != rdf::TYPE.as_str()
            || !matches!(
                kind.as_str(),
                "urn:neoseq:vocab:v1:Block"
                    | "urn:neoseq:vocab:v1:Page"
                    | "urn:neoseq:vocab:v1:Tag"
            )
        {
            continue;
        }
        if root.as_ref().is_some_and(|root| root != subject) {
            return None;
        }
        root = Some(subject.clone());
    }
    root
}

pub(crate) fn filter_leaves<'a>(
    expression: &'a Expression,
    leaves: &mut Vec<&'a Expression>,
) -> bool {
    if let Expression::And(left, right) = expression {
        filter_leaves(left, leaves) && filter_leaves(right, leaves)
    } else if matches!(
        expression,
        Expression::FunctionCall(Function::Custom(function), _) if text_function(function.as_str()).is_some()
    ) || matches!(
        expression,
        Expression::Equal(_, _)
            | Expression::Less(_, _)
            | Expression::LessOrEqual(_, _)
            | Expression::Greater(_, _)
            | Expression::GreaterOrEqual(_, _)
            | Expression::In(_, _)
    ) {
        leaves.push(expression);
        true
    } else {
        false
    }
}

pub(crate) fn comparison_parts(
    left: &Expression,
    right: &Expression,
    comparison: Comparison,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Result<Option<(Variable, Term, Comparison)>, QueryError> {
    if let Expression::Variable(variable) = left
        && let Some(value) = expression_term(right, bindings)?
    {
        return Ok(Some((variable.clone(), value, comparison)));
    }
    if let Expression::Variable(variable) = right
        && let Some(value) = expression_term(left, bindings)?
    {
        return Ok(Some((variable.clone(), value, comparison.reverse())));
    }
    Ok(None)
}

pub(crate) fn expression_literal(
    expression: &Expression,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Result<Option<String>, QueryError> {
    match expression {
        Expression::Literal(value) => Ok(Some(value.value().to_owned())),
        Expression::Variable(variable) => {
            Ok(binding_literal(variable, bindings).map(str::to_owned))
        }
        _ => Ok(None),
    }
}

pub(crate) fn expression_term(
    expression: &Expression,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Result<Option<Term>, QueryError> {
    match expression {
        Expression::NamedNode(value) => Ok(Some(value.clone().into())),
        Expression::Literal(value) => Ok(Some(value.clone().into())),
        Expression::Variable(variable) => binding_term(variable, bindings),
        _ => Ok(None),
    }
}

pub(crate) fn binding_term(
    variable: &Variable,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Result<Option<Term>, QueryError> {
    let Some((_, value)) = bindings
        .iter()
        .find(|(name, _)| name.trim_start_matches(['?', '$']) == variable.as_str())
    else {
        return Ok(None);
    };
    let value = to_ground_term(value.clone())?;
    Ok(Some(match value {
        GroundTerm::NamedNode(value) => value.into(),
        GroundTerm::Literal(value) => value.into(),
    }))
}

pub(crate) fn intersect_candidates(current: &mut Option<RoaringBitmap>, next: RoaringBitmap) {
    if let Some(current) = current {
        *current &= next;
    } else {
        *current = Some(next);
    }
}

pub(crate) fn top_k_order(
    order: &[OrderExpression],
    root: &Variable,
    mandatory: &HashMap<Variable, String>,
    optional: &HashMap<Variable, String>,
    property_index: &PropertyIndex,
) -> Option<TopKOrder> {
    let mut property = None::<(Variable, bool)>;
    let mut subject_direction = None;
    let mut other = Vec::new();
    for order in order {
        let (descending, expression) = match order {
            OrderExpression::Asc(expression) => (false, expression),
            OrderExpression::Desc(expression) => (true, expression),
        };
        if let Expression::Variable(variable) = expression {
            if variable == root {
                subject_direction = Some(descending);
            } else if property
                .replace((variable.clone(), descending))
                .is_some_and(|(previous, _)| previous != *variable)
            {
                return None;
            }
        } else {
            other.push((descending, expression));
        }
    }
    if let Some((variable, descending)) = property {
        // Optional property variables can be unbound. The query compiler emits
        // an explicit BOUND bucket to keep those rows last; without it, SPARQL
        // has direction-dependent error ordering that this fast path does not
        // try to reproduce.
        if optional.contains_key(&variable) && other.is_empty() {
            return None;
        }
        if other
            .iter()
            .any(|(descending, expression)| *descending || !is_bound_last(expression, &variable))
        {
            return None;
        }
        if subject_direction.unwrap_or(false) {
            return None;
        }
        let predicate = mandatory
            .get(&variable)
            .or_else(|| optional.get(&variable))?;
        if !property_index.orders_uniformly(predicate) {
            return None;
        }
        Some(TopKOrder::Property {
            predicate: predicate.clone(),
            descending,
        })
    } else {
        if !other.is_empty() {
            return None;
        }
        Some(TopKOrder::Subject {
            descending: subject_direction?,
        })
    }
}

pub(crate) fn is_bound_last(expression: &Expression, variable: &Variable) -> bool {
    matches!(
        expression,
        Expression::If(condition, when_bound, when_missing)
            if matches!(condition.as_ref(), Expression::Bound(bound) if bound == variable)
                && matches!(when_bound.as_ref(), Expression::Literal(value) if value.value() == "0")
                && matches!(when_missing.as_ref(), Expression::Literal(value) if value.value() == "1")
    )
}

pub(crate) fn inject_text_candidates(
    query: &mut Query,
    bindings: &BTreeMap<String, RdfTerm>,
    index: &TextIndex,
    normalized_text: &HashMap<String, String>,
) -> Result<(), QueryError> {
    let pattern = match query {
        Query::Select { pattern, .. } | Query::Ask { pattern, .. } => pattern,
        Query::Construct { .. } | Query::Describe { .. } => return Ok(()),
    };
    let core = query_core_pattern(pattern);
    let mut text_subjects = HashMap::new();
    let mut ambiguous = HashSet::new();
    collect_mandatory_text_subjects(core, &mut text_subjects, &mut ambiguous);
    let mut calls = Vec::new();
    collect_mandatory_text_calls(core, &mut calls);

    let mut by_subject = BTreeMap::<Variable, BTreeSet<String>>::new();
    for call in calls {
        let Some(subject) = text_subjects.get(&call.content) else {
            continue;
        };
        if ambiguous.contains(&call.content) {
            continue;
        }
        let Some(needle) = resolve_text_needle(&call, bindings) else {
            continue;
        };
        let Some(candidates) = index.candidates(&needle, normalized_text) else {
            continue;
        };
        if !candidates.is_empty()
            && (candidates.len() >= MAX_INJECTED_TEXT_CANDIDATES
                || candidates.len().saturating_mul(4) > index.len())
        {
            continue;
        }
        let candidates = candidates.into_iter().collect::<BTreeSet<_>>();
        by_subject
            .entry(subject.clone())
            .and_modify(|current| current.retain(|candidate| candidates.contains(candidate)))
            .or_insert(candidates);
    }
    for (subject, candidates) in by_subject {
        let rows = candidates
            .into_iter()
            .map(|candidate| Ok(vec![Some(named(&candidate)?.into())]))
            .collect::<Result<Vec<Vec<Option<GroundTerm>>>, QueryError>>()?;
        inject_values(pattern, vec![subject], rows);
    }
    Ok(())
}

pub(crate) fn query_core_pattern(mut pattern: &GraphPattern) -> &GraphPattern {
    loop {
        pattern = match pattern {
            GraphPattern::OrderBy { inner, .. }
            | GraphPattern::Project { inner, .. }
            | GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner }
            | GraphPattern::Slice { inner, .. }
            | GraphPattern::Group { inner, .. } => inner,
            _ => return pattern,
        };
    }
}

pub(crate) fn collect_mandatory_text_subjects(
    pattern: &GraphPattern,
    subjects: &mut HashMap<Variable, Variable>,
    ambiguous: &mut HashSet<Variable>,
) {
    match pattern {
        GraphPattern::Bgp { patterns } => {
            for pattern in patterns {
                let (
                    TermPattern::Variable(subject),
                    NamedNodePattern::NamedNode(predicate),
                    TermPattern::Variable(content),
                ) = (&pattern.subject, &pattern.predicate, &pattern.object)
                else {
                    continue;
                };
                if predicate.as_str() != NEO_CONTENT && predicate.as_str() != NEO_NAME {
                    continue;
                }
                if subjects
                    .insert(content.clone(), subject.clone())
                    .is_some_and(|previous| previous != *subject)
                {
                    ambiguous.insert(content.clone());
                }
            }
        }
        GraphPattern::Join { left, right } => {
            collect_mandatory_text_subjects(left, subjects, ambiguous);
            collect_mandatory_text_subjects(right, subjects, ambiguous);
        }
        GraphPattern::LeftJoin { left, .. }
        | GraphPattern::Lateral { left, .. }
        | GraphPattern::Minus { left, .. } => {
            collect_mandatory_text_subjects(left, subjects, ambiguous);
        }
        GraphPattern::Filter { inner, .. } | GraphPattern::Extend { inner, .. } => {
            collect_mandatory_text_subjects(inner, subjects, ambiguous);
        }
        GraphPattern::Path { .. }
        | GraphPattern::Union { .. }
        | GraphPattern::Graph { .. }
        | GraphPattern::Service { .. }
        | GraphPattern::Values { .. }
        | GraphPattern::OrderBy { .. }
        | GraphPattern::Project { .. }
        | GraphPattern::Distinct { .. }
        | GraphPattern::Reduced { .. }
        | GraphPattern::Slice { .. }
        | GraphPattern::Group { .. } => {}
    }
}

pub(crate) fn collect_mandatory_text_calls(pattern: &GraphPattern, calls: &mut Vec<TextCall>) {
    match pattern {
        GraphPattern::Join { left, right } => {
            collect_mandatory_text_calls(left, calls);
            collect_mandatory_text_calls(right, calls);
        }
        GraphPattern::LeftJoin { left, .. }
        | GraphPattern::Lateral { left, .. }
        | GraphPattern::Minus { left, .. } => {
            collect_mandatory_text_calls(left, calls);
        }
        GraphPattern::Filter { expr, inner } => {
            collect_conjunctive_text_calls(expr, calls);
            collect_mandatory_text_calls(inner, calls);
        }
        GraphPattern::Extend { inner, .. } => collect_mandatory_text_calls(inner, calls),
        GraphPattern::Bgp { .. }
        | GraphPattern::Path { .. }
        | GraphPattern::Union { .. }
        | GraphPattern::Graph { .. }
        | GraphPattern::Service { .. }
        | GraphPattern::Values { .. }
        | GraphPattern::OrderBy { .. }
        | GraphPattern::Project { .. }
        | GraphPattern::Distinct { .. }
        | GraphPattern::Reduced { .. }
        | GraphPattern::Slice { .. }
        | GraphPattern::Group { .. } => {}
    }
}

pub(crate) fn collect_conjunctive_text_calls(expression: &Expression, calls: &mut Vec<TextCall>) {
    match expression {
        Expression::And(left, right) => {
            collect_conjunctive_text_calls(left, calls);
            collect_conjunctive_text_calls(right, calls);
        }
        Expression::FunctionCall(Function::Custom(function), arguments)
            if text_function(function.as_str()).is_some() =>
        {
            if let [Expression::Variable(content), needle] = arguments.as_slice() {
                let needle = match needle {
                    Expression::Literal(needle) => {
                        Some(TextNeedle::Literal(needle.value().to_owned()))
                    }
                    Expression::Variable(variable) => Some(TextNeedle::Binding(variable.clone())),
                    _ => None,
                };
                if let Some(needle) = needle {
                    calls.push(TextCall {
                        content: content.clone(),
                        needle,
                    });
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn inject_query_bindings(
    query: &mut Query,
    bindings: BTreeMap<String, RdfTerm>,
) -> Result<(), QueryError> {
    if bindings.is_empty() {
        return Ok(());
    }
    let mut variables = Vec::with_capacity(bindings.len());
    let mut row = Vec::with_capacity(bindings.len());
    for (name, value) in bindings {
        variables.push(Variable::new(name.trim_start_matches(['?', '$'])).map_err(term_error)?);
        row.push(Some(to_ground_term(value)?));
    }
    let pattern = match query {
        Query::Select { pattern, .. } | Query::Ask { pattern, .. } => pattern,
        Query::Construct { .. } | Query::Describe { .. } => {
            return Err(QueryError::Disallowed(
                "only SELECT and ASK accept bindings".into(),
            ));
        }
    };
    inject_values(pattern, variables, vec![row]);
    Ok(())
}

/// Joins a VALUES table to the group pattern it constrains. Bound variables get
/// normal SPARQL join semantics without rewriting query text, and the SELECT
/// projection stays exactly as authored.
///
/// The table descends into the required side of OPTIONAL and MINUS and into
/// every UNION branch, which is equivalent for a join. It must not stop above
/// them: the optimizer reorders the operands of a join but never looks inside
/// an operand that is not itself a join, so the patterns under an OPTIONAL
/// beside a VALUES table would lose their join keys and degrade to cross
/// products.
pub(crate) fn inject_values(
    pattern: &mut GraphPattern,
    variables: Vec<Variable>,
    rows: Vec<Vec<Option<GroundTerm>>>,
) {
    match pattern {
        GraphPattern::Filter { inner, .. }
        | GraphPattern::Extend { inner, .. }
        | GraphPattern::OrderBy { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. }
        | GraphPattern::Group { inner, .. }
        | GraphPattern::LeftJoin { left: inner, .. }
        | GraphPattern::Minus { left: inner, .. } => inject_values(inner, variables, rows),
        GraphPattern::Union { left, right } => {
            inject_values(left, variables.clone(), rows.clone());
            inject_values(right, variables, rows);
        }
        _ => {
            let original = std::mem::replace(pattern, GraphPattern::Bgp { patterns: vec![] });
            *pattern = GraphPattern::Join {
                left: Box::new(GraphPattern::Values {
                    variables,
                    bindings: rows,
                }),
                right: Box::new(original),
            };
        }
    }
}

pub(crate) fn to_ground_term(term: RdfTerm) -> Result<GroundTerm, QueryError> {
    match term {
        RdfTerm::Iri { value, .. } => Ok(named(&value)?.into()),
        RdfTerm::Literal {
            value,
            datatype,
            language,
        } => {
            if let Some(language) = language {
                Literal::new_language_tagged_literal(value, language)
                    .map(Into::into)
                    .map_err(term_error)
            } else {
                Ok(Literal::new_typed_literal(value, named(&datatype)?).into())
            }
        }
    }
}
