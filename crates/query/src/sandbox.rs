//! The read-only sandbox: which algebra a query may contain, and its budget.

use crate::vocab::{DEFAULT_PROPERTY_NS, NEO_CONTENT, NEO_NAME, PROPERTY_NS, text_function};
use crate::{QueryError, RdfTerm};
use oxigraph::model::Variable;
use spargebra::Query;
use spargebra::algebra::{
    AggregateExpression, Expression, Function, GraphPattern, OrderExpression,
    PropertyPathExpression,
};
use spargebra::term::{NamedNodePattern, TermPattern};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct TextCall {
    pub(crate) content: Variable,
    pub(crate) needle: TextNeedle,
}

#[derive(Clone)]
pub(crate) enum TextNeedle {
    Literal(String),
    Binding(Variable),
}

pub(crate) fn validate_query(
    query: &Query,
    max_operators: usize,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Result<Vec<TextCall>, QueryError> {
    let (dataset, pattern) = match query {
        Query::Select {
            dataset, pattern, ..
        }
        | Query::Ask {
            dataset, pattern, ..
        } => (dataset, pattern),
        Query::Construct { .. } => {
            return Err(QueryError::Disallowed("CONSTRUCT".into()));
        }
        Query::Describe { .. } => {
            return Err(QueryError::Disallowed("DESCRIBE".into()));
        }
    };
    if dataset.is_some() {
        return Err(QueryError::Disallowed("FROM/FROM NAMED".into()));
    }
    let mut calls = Vec::new();
    let mut remaining_operators = max_operators;
    validate_pattern(pattern, bindings, &mut calls, &mut remaining_operators)?;
    for call in &calls {
        if !pattern_has_text_object(pattern, &call.content) {
            return Err(QueryError::Disallowed(
                "a text function's first argument must be the object of neo:content, neo:name, \
                 or a property"
                    .into(),
            ));
        }
    }
    Ok(calls)
}

pub(crate) fn spend_operator(remaining: &mut usize) -> Result<(), QueryError> {
    let Some(next) = remaining.checked_sub(1) else {
        return Err(QueryError::AlgebraBudget);
    };
    *remaining = next;
    Ok(())
}

pub(crate) fn spend_operators(remaining: &mut usize, count: usize) -> Result<(), QueryError> {
    let Some(next) = remaining.checked_sub(count) else {
        return Err(QueryError::AlgebraBudget);
    };
    *remaining = next;
    Ok(())
}

pub(crate) fn validate_property_path(
    path: &PropertyPathExpression,
    remaining_operators: &mut usize,
) -> Result<(), QueryError> {
    match path {
        PropertyPathExpression::NamedNode(_) => Ok(()),
        PropertyPathExpression::Reverse(inner)
        | PropertyPathExpression::ZeroOrMore(inner)
        | PropertyPathExpression::OneOrMore(inner)
        | PropertyPathExpression::ZeroOrOne(inner) => {
            spend_operator(remaining_operators)?;
            validate_property_path(inner, remaining_operators)
        }
        PropertyPathExpression::Sequence(left, right)
        | PropertyPathExpression::Alternative(left, right) => {
            spend_operator(remaining_operators)?;
            validate_property_path(left, remaining_operators)?;
            validate_property_path(right, remaining_operators)
        }
        PropertyPathExpression::NegatedPropertySet(_) => spend_operator(remaining_operators),
    }
}

/// Validates the sandbox and operator budget in one traversal of the typed
/// algebra while collecting the custom text calls needed by physical planning.
pub(crate) fn validate_pattern(
    pattern: &GraphPattern,
    bindings: &BTreeMap<String, RdfTerm>,
    calls: &mut Vec<TextCall>,
    remaining_operators: &mut usize,
) -> Result<(), QueryError> {
    spend_operator(remaining_operators)?;
    match pattern {
        GraphPattern::Bgp { patterns } => {
            spend_operators(remaining_operators, patterns.len())?;
        }
        GraphPattern::Path { path, .. } => {
            validate_property_path(path, remaining_operators)?;
        }
        GraphPattern::Values { .. } => {}
        GraphPattern::Join { left, right }
        | GraphPattern::Lateral { left, right }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => {
            validate_pattern(left, bindings, calls, remaining_operators)?;
            validate_pattern(right, bindings, calls, remaining_operators)?;
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            validate_pattern(left, bindings, calls, remaining_operators)?;
            validate_pattern(right, bindings, calls, remaining_operators)?;
            if let Some(expression) = expression {
                validate_expression(expression, bindings, calls, remaining_operators)?;
            }
        }
        GraphPattern::Filter { expr, inner } => {
            validate_pattern(inner, bindings, calls, remaining_operators)?;
            validate_expression(expr, bindings, calls, remaining_operators)?;
        }
        // The sandbox is decided on the algebra, wherever the form is nested:
        // a named graph selects another dataset and SERVICE reaches the network.
        GraphPattern::Graph { .. } => return Err(QueryError::Disallowed("GRAPH".into())),
        GraphPattern::Service { .. } => return Err(QueryError::Disallowed("SERVICE".into())),
        GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => {
            validate_pattern(inner, bindings, calls, remaining_operators)?;
        }
        GraphPattern::Extend {
            inner, expression, ..
        } => {
            validate_pattern(inner, bindings, calls, remaining_operators)?;
            validate_expression(expression, bindings, calls, remaining_operators)?;
        }
        GraphPattern::OrderBy { inner, expression } => {
            validate_pattern(inner, bindings, calls, remaining_operators)?;
            for order in expression {
                spend_operator(remaining_operators)?;
                let expression = match order {
                    OrderExpression::Asc(expression) | OrderExpression::Desc(expression) => {
                        expression
                    }
                };
                validate_expression(expression, bindings, calls, remaining_operators)?;
            }
        }
        GraphPattern::Group {
            inner, aggregates, ..
        } => {
            validate_pattern(inner, bindings, calls, remaining_operators)?;
            for (_, aggregate) in aggregates {
                spend_operator(remaining_operators)?;
                if let AggregateExpression::FunctionCall { expr, .. } = aggregate {
                    validate_expression(expr, bindings, calls, remaining_operators)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_expression(
    expression: &Expression,
    bindings: &BTreeMap<String, RdfTerm>,
    calls: &mut Vec<TextCall>,
    remaining_operators: &mut usize,
) -> Result<(), QueryError> {
    if !matches!(
        expression,
        Expression::NamedNode(_) | Expression::Literal(_) | Expression::Variable(_)
    ) {
        spend_operator(remaining_operators)?;
    }
    match expression {
        Expression::FunctionCall(Function::Custom(function), arguments)
            if text_function(function.as_str()).is_some() =>
        {
            let [Expression::Variable(content), needle] = arguments.as_slice() else {
                return Err(QueryError::Disallowed(
                    "a text function requires a text variable and a literal or bound needle".into(),
                ));
            };
            let needle = match needle {
                Expression::Literal(needle) => TextNeedle::Literal(needle.value().to_owned()),
                Expression::Variable(variable) if binding_literal(variable, bindings).is_some() => {
                    TextNeedle::Binding(variable.clone())
                }
                _ => {
                    return Err(QueryError::Disallowed(
                        "a text function's needle must be a literal or bound literal parameter"
                            .into(),
                    ));
                }
            };
            calls.push(TextCall {
                content: content.clone(),
                needle,
            });
        }
        Expression::Exists(pattern) => {
            validate_pattern(pattern, bindings, calls, remaining_operators)?;
        }
        Expression::Or(left, right)
        | Expression::And(left, right)
        | Expression::Equal(left, right)
        | Expression::SameTerm(left, right)
        | Expression::Greater(left, right)
        | Expression::GreaterOrEqual(left, right)
        | Expression::Less(left, right)
        | Expression::LessOrEqual(left, right)
        | Expression::Add(left, right)
        | Expression::Subtract(left, right)
        | Expression::Multiply(left, right)
        | Expression::Divide(left, right) => {
            validate_expression(left, bindings, calls, remaining_operators)?;
            validate_expression(right, bindings, calls, remaining_operators)?;
        }
        Expression::UnaryPlus(inner) | Expression::UnaryMinus(inner) | Expression::Not(inner) => {
            validate_expression(inner, bindings, calls, remaining_operators)?
        }
        Expression::If(condition, left, right) => {
            validate_expression(condition, bindings, calls, remaining_operators)?;
            validate_expression(left, bindings, calls, remaining_operators)?;
            validate_expression(right, bindings, calls, remaining_operators)?;
        }
        Expression::In(left, right) => {
            validate_expression(left, bindings, calls, remaining_operators)?;
            for expression in right {
                validate_expression(expression, bindings, calls, remaining_operators)?;
            }
        }
        Expression::Coalesce(expressions) | Expression::FunctionCall(_, expressions) => {
            for expression in expressions {
                validate_expression(expression, bindings, calls, remaining_operators)?;
            }
        }
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => {}
    }
    Ok(())
}

pub(crate) fn binding_literal<'a>(
    variable: &Variable,
    bindings: &'a BTreeMap<String, RdfTerm>,
) -> Option<&'a str> {
    bindings.iter().find_map(|(name, term)| {
        if name.trim_start_matches(['?', '$']) != variable.as_str() {
            return None;
        }
        match term {
            RdfTerm::Literal { value, .. } => Some(value.as_str()),
            RdfTerm::Iri { .. } => None,
        }
    })
}

pub(crate) fn resolve_text_needle(
    call: &TextCall,
    bindings: &BTreeMap<String, RdfTerm>,
) -> Option<String> {
    match &call.needle {
        TextNeedle::Literal(value) => Some(value.clone()),
        TextNeedle::Binding(variable) => binding_literal(variable, bindings).map(str::to_owned),
    }
}

/// Whether `predicate` stores text a text function may read: an entity's
/// content or name, or a property value.
fn stores_text(predicate: &str) -> bool {
    predicate == NEO_CONTENT
        || predicate == NEO_NAME
        || predicate.starts_with(PROPERTY_NS)
        || predicate.starts_with(DEFAULT_PROPERTY_NS)
}

pub(crate) fn pattern_has_text_object(pattern: &GraphPattern, variable: &Variable) -> bool {
    match pattern {
        GraphPattern::Bgp { patterns } => patterns.iter().any(|pattern| {
            matches!(
                (&pattern.predicate, &pattern.object),
                (NamedNodePattern::NamedNode(predicate), TermPattern::Variable(object))
                    if stores_text(predicate.as_str()) && object == variable
            )
        }),
        GraphPattern::Path { .. } | GraphPattern::Values { .. } => false,
        GraphPattern::Join { left, right }
        | GraphPattern::Lateral { left, right }
        | GraphPattern::Union { left, right }
        | GraphPattern::Minus { left, right } => {
            pattern_has_text_object(left, variable) || pattern_has_text_object(right, variable)
        }
        GraphPattern::LeftJoin {
            left,
            right,
            expression,
        } => {
            pattern_has_text_object(left, variable)
                || pattern_has_text_object(right, variable)
                || expression
                    .as_ref()
                    .is_some_and(|expression| expression_has_text_object(expression, variable))
        }
        GraphPattern::Filter { inner, expr } => {
            pattern_has_text_object(inner, variable) || expression_has_text_object(expr, variable)
        }
        GraphPattern::Extend {
            inner, expression, ..
        } => {
            pattern_has_text_object(inner, variable)
                || expression_has_text_object(expression, variable)
        }
        GraphPattern::OrderBy { inner, expression } => {
            pattern_has_text_object(inner, variable)
                || expression.iter().any(|order| match order {
                    spargebra::algebra::OrderExpression::Asc(expression)
                    | spargebra::algebra::OrderExpression::Desc(expression) => {
                        expression_has_text_object(expression, variable)
                    }
                })
        }
        GraphPattern::Group {
            inner, aggregates, ..
        } => {
            pattern_has_text_object(inner, variable)
                || aggregates.iter().any(|(_, aggregate)| match aggregate {
                    spargebra::algebra::AggregateExpression::CountSolutions { .. } => false,
                    spargebra::algebra::AggregateExpression::FunctionCall { expr, .. } => {
                        expression_has_text_object(expr, variable)
                    }
                })
        }
        GraphPattern::Graph { inner, .. }
        | GraphPattern::Service { inner, .. }
        | GraphPattern::Project { inner, .. }
        | GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => pattern_has_text_object(inner, variable),
    }
}

pub(crate) fn expression_has_text_object(expression: &Expression, variable: &Variable) -> bool {
    match expression {
        Expression::Exists(pattern) => pattern_has_text_object(pattern, variable),
        Expression::Or(left, right)
        | Expression::And(left, right)
        | Expression::Equal(left, right)
        | Expression::SameTerm(left, right)
        | Expression::Greater(left, right)
        | Expression::GreaterOrEqual(left, right)
        | Expression::Less(left, right)
        | Expression::LessOrEqual(left, right)
        | Expression::Add(left, right)
        | Expression::Subtract(left, right)
        | Expression::Multiply(left, right)
        | Expression::Divide(left, right) => {
            expression_has_text_object(left, variable)
                || expression_has_text_object(right, variable)
        }
        Expression::UnaryPlus(inner) | Expression::UnaryMinus(inner) | Expression::Not(inner) => {
            expression_has_text_object(inner, variable)
        }
        Expression::If(condition, left, right) => {
            expression_has_text_object(condition, variable)
                || expression_has_text_object(left, variable)
                || expression_has_text_object(right, variable)
        }
        Expression::In(left, right) => {
            expression_has_text_object(left, variable)
                || right
                    .iter()
                    .any(|expression| expression_has_text_object(expression, variable))
        }
        Expression::Coalesce(expressions) | Expression::FunctionCall(_, expressions) => expressions
            .iter()
            .any(|expression| expression_has_text_object(expression, variable)),
        Expression::NamedNode(_)
        | Expression::Literal(_)
        | Expression::Variable(_)
        | Expression::Bound(_) => false,
    }
}
