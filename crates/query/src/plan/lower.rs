//! Direct lowering of a validated plan to logical algebra.

use super::DERIVED_SOURCE_PROVENANCE;
use super::date::resolve_relative_date;
use super::grammar::{
    BuiltQueryPlan, PlanField, PlanMatch, PlanNode, PlanOperator, PlanSubject, PlanValue,
};
use super::invalid_plan;
use super::project::property_predicate;
use super::semantics::{Equality, FieldSemantics, ListMember, field_semantics};
use crate::index::catalog::PropertyCatalog;
use crate::vocab::{ENDS_WITH_TEXT, MATCHES_TEXT, STARTS_WITH_TEXT, named};
use crate::{
    LogicalQuery, QueryError,
    logical::{GraphPattern, NamedNode, OrderExpression, TermPattern, Variable, bgp, triple},
};
use domain::{GraphId, LocalDate, PLAN_ANY_OF_MAX, QueryPlan as StoredQueryPlan};
use oxigraph::model::{Literal, vocab::rdf, vocab::xsd};
use spargebra::algebra::{Expression, Function, PropertyPathExpression};

pub(crate) const SUBJECT_VARIABLE: &str = "q_subject";

impl BuiltQueryPlan {
    pub(crate) fn compile(
        &self,
        graph_id: &GraphId,
        today: &LocalDate,
    ) -> Result<LogicalQuery, QueryError> {
        self.validate()?;
        PlanCompiler::direct(graph_id, today, self.subject).compile(self)
    }
}

/// Derives the non-authoritative SPARQL artifact stored beside a built plan.
///
/// Its operands remain parameters because relative dates are execution inputs,
/// not persisted dates. Built execution never reads this source.
pub fn derive_plan_source(plan: &StoredQueryPlan) -> Result<String, QueryError> {
    plan.validate()
        .map_err(|error| invalid_plan(error.to_string()))?;
    let typed: BuiltQueryPlan =
        serde_json::from_str(&plan.payload).map_err(|error| invalid_plan(error.to_string()))?;
    if typed.version != plan.version {
        return Err(invalid_plan("plan envelope and payload versions disagree"));
    }
    typed.validate()?;
    let logical = PlanCompiler::parameterized(typed.subject).compile(&typed)?;
    Ok(format!(
        "{}{version};fnv1a32={hash:08x}\n{}\n",
        DERIVED_SOURCE_PROVENANCE,
        logical.to_sparql(),
        version = plan.version,
        hash = fnv1a32(plan.payload.as_bytes()),
    ))
}

fn fnv1a32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}

enum OperandMode<'a> {
    Direct {
        graph_id: &'a GraphId,
        today: &'a LocalDate,
    },
    Parameterized {
        next: usize,
    },
}

struct PlanCompiler<'a> {
    operands: OperandMode<'a>,
    subject: PlanSubject,
    subject_variable: Variable,
    local_sequence: usize,
}

impl<'a> PlanCompiler<'a> {
    fn direct(graph_id: &'a GraphId, today: &'a LocalDate, subject: PlanSubject) -> Self {
        Self {
            operands: OperandMode::Direct { graph_id, today },
            subject,
            subject_variable: Variable::new_unchecked(SUBJECT_VARIABLE),
            local_sequence: 0,
        }
    }

    fn parameterized(subject: PlanSubject) -> Self {
        Self {
            operands: OperandMode::Parameterized { next: 0 },
            subject,
            subject_variable: Variable::new_unchecked(SUBJECT_VARIABLE),
            local_sequence: 0,
        }
    }

    fn compile(mut self, plan: &BuiltQueryPlan) -> Result<LogicalQuery, QueryError> {
        let subject_type = named(&format!(
            "{}{}",
            crate::NEO_NS,
            match self.subject {
                PlanSubject::Block => "Block",
                PlanSubject::Page => "Page",
                PlanSubject::Tag => "Tag",
            }
        ))?;
        let root = bgp([triple(
            self.subject_variable.clone(),
            named(rdf::TYPE.as_str())?,
            subject_type,
        )]);
        let (pattern, _) = self.apply_node(root, &plan.where_clause)?;
        // Cardinality is fixed before any display field is read. Neither a
        // repeated relation nor an absent field can change membership.
        Ok(
            LogicalQuery::select(pattern, [self.subject_variable.clone()])
                .order_by([OrderExpression::Asc(self.subject_variable.clone().into())])
                .distinct()
                .limit(plan.limit.get())
                .build(),
        )
    }

    fn apply_node(
        &mut self,
        base: GraphPattern,
        node: &PlanNode,
    ) -> Result<(GraphPattern, bool), QueryError> {
        match node {
            PlanNode::Condition {
                field,
                op,
                value,
                value2,
                ..
            } => self.apply_condition(base, field, *op, value.as_ref(), value2.as_ref()),
            PlanNode::Group { mode, children, .. } => match mode {
                PlanMatch::All => {
                    let mut pattern = base;
                    let mut changed = false;
                    for child in children {
                        let (next, child_changed) = self.apply_node(pattern, child)?;
                        pattern = next;
                        changed |= child_changed;
                    }
                    Ok((pattern, changed))
                }
                PlanMatch::Any | PlanMatch::None => {
                    let mut branches = Vec::new();
                    for child in children {
                        let (branch, changed) = self.apply_node(empty_pattern(), child)?;
                        if changed {
                            branches.push(Expression::Exists(Box::new(branch)));
                        }
                    }
                    let Some(mut expression) = branches
                        .into_iter()
                        .reduce(|left, right| Expression::Or(Box::new(left), Box::new(right)))
                    else {
                        return Ok((base, false));
                    };
                    if matches!(mode, PlanMatch::None) {
                        expression = Expression::Not(Box::new(expression));
                    }
                    Ok((filter(base, expression), true))
                }
            },
        }
    }

    fn apply_condition(
        &mut self,
        base: GraphPattern,
        field: &PlanField,
        op: PlanOperator,
        value: Option<&PlanValue>,
        value2: Option<&PlanValue>,
    ) -> Result<(GraphPattern, bool), QueryError> {
        let positive = match op {
            PlanOperator::NotContains => Some(PlanOperator::Contains),
            PlanOperator::NotEquals => Some(PlanOperator::Equals),
            PlanOperator::IsEmpty => Some(PlanOperator::IsSet),
            _ => None,
        };
        if let Some(positive) = positive {
            let (branch, changed) =
                self.apply_positive_condition(empty_pattern(), field, positive, value, value2)?;
            if !changed {
                return Ok((base, false));
            }
            let mut expression = Expression::Not(Box::new(Expression::Exists(Box::new(branch))));
            // "Is not" and "does not contain" compare a value, so a subject
            // without one is not a match; only "has no value" asks for absence.
            if positive != PlanOperator::IsSet {
                let (present, _) = self.apply_positive_condition(
                    empty_pattern(),
                    field,
                    PlanOperator::IsSet,
                    None,
                    None,
                )?;
                expression = Expression::And(
                    Box::new(Expression::Exists(Box::new(present))),
                    Box::new(expression),
                );
            }
            return Ok((filter(base, expression), true));
        }
        self.apply_positive_condition(base, field, op, value, value2)
    }

    fn apply_positive_condition(
        &mut self,
        base: GraphPattern,
        field: &PlanField,
        op: PlanOperator,
        value: Option<&PlanValue>,
        value2: Option<&PlanValue>,
    ) -> Result<(GraphPattern, bool), QueryError> {
        let predicate = field_predicate(field, self.subject)?;
        if matches!(op, PlanOperator::IsTrue | PlanOperator::IsFalse) {
            let relation = relation(
                self.subject_variable.clone(),
                predicate,
                Literal::from(matches!(op, PlanOperator::IsTrue)).into(),
            );
            return Ok((join(base, relation), true));
        }
        if matches!(op, PlanOperator::IsSet) {
            let value = self.local("v");
            let relation = relation(self.subject_variable.clone(), predicate, value.into());
            return Ok((join(base, relation), true));
        }
        let Some(value) = value else {
            return Ok((base, false));
        };
        if matches!(op, PlanOperator::AnyOf) {
            let PlanValue::List { values: members } = value else {
                return Ok((base, false));
            };
            let members = members
                .iter()
                .filter(|member| !member.is_empty())
                .take(PLAN_ANY_OF_MAX)
                .map(|member| self.list_member(field, member))
                .collect::<Result<Vec<_>, _>>()?
                .concat();
            if members.is_empty() {
                return Ok((base, false));
            }
            let bound = self.local("v");
            let relation = relation(
                self.subject_variable.clone(),
                predicate,
                bound.clone().into(),
            );
            return Ok((
                filter(
                    join(base, relation),
                    Expression::In(Box::new(bound.into()), members),
                ),
                true,
            ));
        }

        let equality = self.semantics(field)?.equality();
        if matches!(op, PlanOperator::Equals) && equality == Equality::Term {
            let object = self.scalar_term(value)?;
            let relation = relation(self.subject_variable.clone(), predicate, object);
            return Ok((join(base, relation), true));
        }

        let bound = self.local("v");
        let relation = relation(
            self.subject_variable.clone(),
            predicate,
            bound.clone().into(),
        );
        let left: Expression = bound.into();
        if matches!(op, PlanOperator::Equals) && equality == Equality::StoredType {
            let forms = self.stored_forms(value)?;
            return Ok((
                filter(join(base, relation), Expression::In(Box::new(left), forms)),
                true,
            ));
        }
        let right = self.scalar_expression(value)?;
        // The three text operators share the analyzer on every field, so case
        // and punctuation never matter on one field and count on another.
        let text = |function: &str| -> Result<Expression, QueryError> {
            Ok(Expression::FunctionCall(
                Function::Custom(named(function)?),
                vec![left.clone(), right.clone()],
            ))
        };
        let expression = match op {
            PlanOperator::Equals => Expression::Equal(Box::new(left), Box::new(right)),
            PlanOperator::Contains => text(MATCHES_TEXT)?,
            PlanOperator::StartsWith => text(STARTS_WITH_TEXT)?,
            PlanOperator::EndsWith => text(ENDS_WITH_TEXT)?,
            PlanOperator::Between => {
                let upper = self.scalar_expression(value2.unwrap_or(value))?;
                Expression::And(
                    Box::new(Expression::GreaterOrEqual(
                        Box::new(left.clone()),
                        Box::new(right),
                    )),
                    Box::new(Expression::LessOrEqual(Box::new(left), Box::new(upper))),
                )
            }
            PlanOperator::Lt => Expression::Less(Box::new(left), Box::new(right)),
            PlanOperator::Lte => Expression::LessOrEqual(Box::new(left), Box::new(right)),
            PlanOperator::Gt => Expression::Greater(Box::new(left), Box::new(right)),
            PlanOperator::Gte => Expression::GreaterOrEqual(Box::new(left), Box::new(right)),
            _ => return Ok((base, false)),
        };
        Ok((filter(join(base, relation), expression), true))
    }

    fn scalar_term(&mut self, value: &PlanValue) -> Result<TermPattern, QueryError> {
        if let OperandMode::Parameterized { next } = &mut self.operands {
            let variable = Variable::new_unchecked(format!("q_p{next}"));
            *next += 1;
            return Ok(variable.into());
        }
        let OperandMode::Direct { graph_id, today } = self.operands else {
            unreachable!("parameterized operands returned above")
        };
        match value {
            PlanValue::Text { value } => Ok(Literal::new_simple_literal(value).into()),
            PlanValue::Number { value } => Ok(Literal::new_typed_literal(
                value.to_string(),
                named(xsd::DOUBLE.as_str())?,
            )
            .into()),
            PlanValue::Date { value } => {
                Ok(Literal::new_typed_literal(value, named(xsd::DATE.as_str())?).into())
            }
            PlanValue::Relative { value } => Ok(Literal::new_typed_literal(
                resolve_relative_date(*value, today)?,
                named(xsd::DATE.as_str())?,
            )
            .into()),
            PlanValue::Page { value } => Ok(crate::entity_iri(graph_id, "page", value)?.into()),
            PlanValue::Tag { value } => Ok(crate::entity_iri(graph_id, "tag", value)?.into()),
            PlanValue::List { .. } => Err(invalid_plan("list is not a scalar")),
        }
    }

    fn scalar_expression(&mut self, value: &PlanValue) -> Result<Expression, QueryError> {
        match self.scalar_term(value)? {
            TermPattern::NamedNode(node) => Ok(node.into()),
            TermPattern::Literal(literal) => Ok(literal.into()),
            TermPattern::Variable(variable) => Ok(variable.into()),
            _ => Err(invalid_plan("plan value did not compile to a ground term")),
        }
    }

    fn list_member(
        &mut self,
        field: &PlanField,
        member: &str,
    ) -> Result<Vec<Expression>, QueryError> {
        let semantics = self.semantics(field)?;
        let value = member.to_owned();
        let value = match semantics.list_member() {
            ListMember::Text => PlanValue::Text { value },
            ListMember::Page => PlanValue::Page { value },
            ListMember::Tag => PlanValue::Tag { value },
        };
        if semantics.equality() == Equality::StoredType {
            return self.stored_forms(&value);
        }
        Ok(vec![self.scalar_expression(&value)?])
    }

    /// Every stored value an operand of "is" names on a graph-defined
    /// property. Each stored value compares as its own type: a number by value,
    /// a date as a date, text exactly as written, and a page by identity. So
    /// text that reads as a number or a date also names that number or date,
    /// and a number or date also names the text it is written as. A bare text
    /// operand may also name a page by ID, as an `any_of` member always could.
    fn stored_forms(&mut self, value: &PlanValue) -> Result<Vec<Expression>, QueryError> {
        let text = |value: &str| PlanValue::Text {
            value: value.to_owned(),
        };
        let forms = match value {
            PlanValue::Text { value } => {
                let mut forms = vec![text(value)];
                if let Some(number) = plain_number(value) {
                    forms.push(PlanValue::Number { value: number });
                }
                if LocalDate::new(value.trim()).is_ok() {
                    forms.push(PlanValue::Date {
                        value: value.trim().to_owned(),
                    });
                }
                forms.push(PlanValue::Page {
                    value: value.clone(),
                });
                forms
            }
            PlanValue::Number { value: number } => {
                vec![value.clone(), text(&number.to_string())]
            }
            PlanValue::Date { value: date } => vec![value.clone(), text(date)],
            PlanValue::Relative { value: relative } => match &self.operands {
                OperandMode::Direct { today, .. } => {
                    let date = resolve_relative_date(*relative, today)?;
                    vec![
                        PlanValue::Date {
                            value: date.clone(),
                        },
                        text(&date),
                    ]
                }
                OperandMode::Parameterized { .. } => vec![value.clone()],
            },
            PlanValue::Page { .. } => vec![value.clone()],
            PlanValue::Tag { .. } | PlanValue::List { .. } => {
                return Err(invalid_plan("operand cannot name a stored value"));
            }
        };
        forms
            .iter()
            .map(|form| self.scalar_expression(form))
            .collect()
    }

    /// Lowering reads the same semantics validation accepted, without a
    /// catalog, so the algebra never depends on what the graph stores.
    fn semantics(&self, field: &PlanField) -> Result<FieldSemantics, QueryError> {
        field_semantics(self.subject, field, PropertyCatalog::none())
            .ok_or_else(|| invalid_plan("field is not available for the plan subject"))
    }

    fn local(&mut self, prefix: &str) -> Variable {
        self.local_sequence += 1;
        Variable::new_unchecked(format!("q_{prefix}{}", self.local_sequence))
    }
}

enum FieldPredicate {
    Named(NamedNode),
    Path(PropertyPathExpression),
}

fn field_predicate(field: &PlanField, subject: PlanSubject) -> Result<FieldPredicate, QueryError> {
    let named =
        |local: &str| named(&format!("{}{local}", crate::NEO_NS)).map(FieldPredicate::Named);
    match field {
        PlanField::Content if matches!(subject, PlanSubject::Tag) => named("name"),
        PlanField::Content => named("content"),
        PlanField::Property { key } => property_predicate(key).map(FieldPredicate::Named),
        PlanField::Tag => named("tag"),
        // The page or tag that owns a block, so a tag picked here finds the
        // blocks written on it, as `ancestor` does.
        PlanField::Page => named("owner"),
        PlanField::Ancestor => Ok(FieldPredicate::Path(PropertyPathExpression::OneOrMore(
            Box::new(PropertyPathExpression::NamedNode(named_node("parent")?)),
        ))),
        PlanField::SiblingIndex => named("siblingIndex"),
    }
}

fn relation(subject: Variable, predicate: FieldPredicate, object: TermPattern) -> GraphPattern {
    match predicate {
        FieldPredicate::Named(predicate) => bgp([triple(subject, predicate, object)]),
        FieldPredicate::Path(path) => GraphPattern::Path {
            subject: subject.into(),
            path,
            object,
        },
    }
}

fn named_node(local: &str) -> Result<NamedNode, QueryError> {
    named(&format!("{}{local}", crate::NEO_NS))
}

fn empty_pattern() -> GraphPattern {
    bgp([])
}

fn is_empty(pattern: &GraphPattern) -> bool {
    matches!(pattern, GraphPattern::Bgp { patterns } if patterns.is_empty())
}

fn join(left: GraphPattern, right: GraphPattern) -> GraphPattern {
    if is_empty(&left) {
        return right;
    }
    if is_empty(&right) {
        return left;
    }
    GraphPattern::Join {
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn filter(inner: GraphPattern, expression: Expression) -> GraphPattern {
    GraphPattern::Filter {
        expr: expression,
        inner: Box::new(inner),
    }
}

/// A number as a reader writes one: digits with an optional sign and decimal
/// point, never an exponent or a word such as "inf".
fn plain_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = !(whole.is_empty() && fraction.is_empty())
        && whole.chars().all(|character| character.is_ascii_digit())
        && fraction.chars().all(|character| character.is_ascii_digit());
    plain.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{DERIVED_SOURCE_PROVENANCE, QUERY_PLAN_VERSION};
    use serde_json::json;

    #[test]
    fn core_port_json_uses_the_typescript_plan_shape() {
        let value = json!({
            "version": QUERY_PLAN_VERSION,
            "grain": "entity",
            "subject": "block",
            "where": {
                "id": "root",
                "kind": "group",
                "match": "all",
                "children": [{
                    "id": "tags",
                    "kind": "condition",
                    "field": { "kind": "tag" },
                    "op": "any_of",
                    "value": { "type": "list", "values": ["project", "later"] }
                }]
            },
            "columns": [{ "id": "text", "source": { "kind": "content" } }],
            "limit": 100
        });
        let plan: BuiltQueryPlan = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(plan.limit.get(), 100);
        assert_eq!(serde_json::to_value(plan).unwrap(), value);

        let stored = StoredQueryPlan {
            version: QUERY_PLAN_VERSION,
            payload: serde_json::to_string(&value).unwrap(),
        };
        let source = derive_plan_source(&stored).unwrap();
        let marker = format!(
            "{DERIVED_SOURCE_PROVENANCE}{QUERY_PLAN_VERSION};fnv1a32={:08x}\n",
            fnv1a32(stored.payload.as_bytes())
        );
        assert!(source.starts_with(&marker));
        assert!(source.contains("?q_p0"));
        assert!(source.contains("?q_p1"));
        LogicalQuery::from_sparql(source.strip_prefix(&marker).unwrap()).unwrap();
    }
}
