//! Projecting selected entities into a built result's typed value vectors.
//!
//! Every column and order field carries the semantics its values are read with,
//! decided against this index's catalog, so a client never infers a type from
//! a value's spelling.

use crate::api::{index_error, term_error};
use crate::exec::ResultBudget;
use crate::index::GraphIndex;
use crate::plan::project::column_predicate;
use crate::plan::semantics::{FieldSemantics, column_semantics, field_id, field_semantics};
use crate::plan::{
    self, BuiltQueryPlan, BuiltResultColumn, BuiltResultField, PlanColumnSource, PlanField,
    PlanSubject, invalid_plan,
};
use crate::vocab::named_ref;
use crate::{BuiltResultRow, QueryBudget, QueryEntityRef, QueryError, QueryResult, RdfTerm};
use domain::QUERY_VIEW_SORT_LIMIT;
use oxigraph::model::{GraphNameRef, NamedNode, Term};
use std::collections::{BTreeMap, HashSet};

/// How deep a parent chain may be before projection stops following it.
const MAX_ANCESTOR_DEPTH: usize = 4_096;

impl GraphIndex {
    pub(crate) fn project_built(
        &self,
        plan: &BuiltQueryPlan,
        order_fields: &[PlanField],
        result: QueryResult,
        budget: &QueryBudget,
    ) -> Result<QueryResult, QueryError> {
        let QueryResult::Select {
            rows,
            revision,
            frontier,
            ..
        } = result
        else {
            unreachable!("built plans compile to SELECT")
        };
        if order_fields.len() > QUERY_VIEW_SORT_LIMIT {
            return Err(invalid_plan("too many order fields"));
        }
        let catalog = &self.property_index.catalog;
        let mut ids = plan
            .columns
            .iter()
            .map(|column| column.id.clone())
            .collect::<HashSet<_>>();
        let columns = plan
            .columns
            .iter()
            .map(|column| {
                let semantics = column_semantics(plan.subject, &column.source, catalog)
                    .ok_or_else(|| invalid_plan("column source is not available"))?;
                let mut companion = |suffix: &str| {
                    semantics.moment.as_ref().map(|_| {
                        let mut id = format!("{}:{suffix}", column.id);
                        while !ids.insert(id.clone()) {
                            id.push(':');
                        }
                        id
                    })
                };
                let time_column = companion("time");
                let status_column = companion("status");
                Ok(BuiltResultColumn {
                    id: column.id.clone(),
                    source: column.source.clone(),
                    label: column.label.clone(),
                    semantics,
                    time_column,
                    status_column,
                })
            })
            .collect::<Result<Vec<_>, QueryError>>()?;
        // An order field the subject does not have simply stops applying.
        let mut field_ids = HashSet::new();
        let fields = order_fields
            .iter()
            .filter_map(|field| {
                let semantics = field_semantics(plan.subject, field, catalog)?;
                let id = field_id(field);
                field_ids.insert(id.clone()).then(|| BuiltResultField {
                    time_field: semantics.moment.as_ref().map(|_| format!("{id}:time")),
                    id,
                    field: field.clone(),
                    semantics,
                })
            })
            .collect::<Vec<_>>();

        let mut output = Vec::with_capacity(rows.len());
        let mut remaining = ResultBudget::new(budget);
        for row in rows {
            let Some(
                term @ RdfTerm::Iri {
                    value,
                    entity: Some(entity),
                },
            ) = row.get(plan::SUBJECT_VARIABLE)
            else {
                return Err(QueryError::InvalidTerm(
                    "entity selection lost its subject".into(),
                ));
            };
            remaining.record(term)?;
            let iri = NamedNode::new(value).map_err(term_error)?;
            let mut values = BTreeMap::new();
            for descriptor in &columns {
                let field = if matches!(descriptor.source, PlanColumnSource::Subject) {
                    remaining.record(term)?;
                    vec![term.clone()]
                } else {
                    self.project_source(&iri, &descriptor.source, plan.subject, &mut remaining)?
                };
                values.insert(descriptor.id.clone(), field);
                self.project_moment(
                    &iri,
                    &descriptor.semantics,
                    [&descriptor.time_column, &descriptor.status_column],
                    plan.subject,
                    &mut remaining,
                    &mut values,
                )?;
            }
            let mut projected_fields = BTreeMap::new();
            for descriptor in &fields {
                let terms = match &descriptor.field {
                    PlanField::Ancestor => self.project_ancestors(&iri, &mut remaining)?,
                    field => self.project_source(
                        &iri,
                        &field_source(field),
                        plan.subject,
                        &mut remaining,
                    )?,
                };
                projected_fields.insert(descriptor.id.clone(), terms);
                self.project_moment(
                    &iri,
                    &descriptor.semantics,
                    [&descriptor.time_field, &None],
                    plan.subject,
                    &mut remaining,
                    &mut projected_fields,
                )?;
            }
            output.push(BuiltResultRow {
                subject: entity.clone(),
                values,
                fields: (!fields.is_empty()).then_some(projected_fields),
            });
        }
        let result = QueryResult::Built {
            subject: plan.subject,
            columns,
            fields: (!fields.is_empty()).then_some(fields),
            rows: output,
            revision,
            frontier,
        };
        if serde_json::to_vec(&result)
            .map_err(|error| QueryError::Evaluation(error.to_string()))?
            .len()
            > budget.max_result_bytes
        {
            return Err(QueryError::ResultBudget);
        }
        Ok(result)
    }

    /// A moment's time of day and task status ride beside its date under the
    /// ids its descriptor names.
    fn project_moment(
        &self,
        subject: &NamedNode,
        semantics: &FieldSemantics,
        [time, status]: [&Option<String>; 2],
        kind: PlanSubject,
        remaining: &mut ResultBudget,
        values: &mut BTreeMap<String, Vec<RdfTerm>>,
    ) -> Result<(), QueryError> {
        let Some(moment) = &semantics.moment else {
            return Ok(());
        };
        for (id, key) in [(time, &moment.time), (status, &moment.status)] {
            if let Some(id) = id {
                let source = PlanColumnSource::Property { key: key.clone() };
                values.insert(
                    id.clone(),
                    self.project_source(subject, &source, kind, remaining)?,
                );
            }
        }
        Ok(())
    }

    fn project_source(
        &self,
        subject: &NamedNode,
        source: &PlanColumnSource,
        kind: PlanSubject,
        remaining: &mut ResultBudget,
    ) -> Result<Vec<RdfTerm>, QueryError> {
        let predicate =
            column_predicate(source, kind)?.expect("subject is carried by the selected row");
        let mut values = Vec::new();
        for quad in self.store.quads_for_pattern(
            Some(subject.as_ref().into()),
            Some(predicate.as_ref()),
            None,
            Some(GraphNameRef::DefaultGraph),
        ) {
            let value = self.map_ox_term(&quad.map_err(index_error)?.object)?;
            remaining.record(&value)?;
            values.push(value);
        }
        // RDF sets have no presentation order. A deterministic term order makes
        // one answer stable without depending on store iteration internals.
        values
            .sort_by_cached_key(|value| serde_json::to_string(value).expect("RDF terms serialize"));
        Ok(values)
    }

    /// The documents above a block: the ancestors an `ancestor` condition can
    /// name, since its operand is a page. That is the page or tag that owns it.
    fn project_ancestors(
        &self,
        subject: &NamedNode,
        remaining: &mut ResultBudget,
    ) -> Result<Vec<RdfTerm>, QueryError> {
        let parent = named_ref("parent")?;
        let mut current = subject.clone();
        let mut documents = Vec::new();
        for _ in 0..MAX_ANCESTOR_DEPTH {
            let Some(quad) = self
                .store
                .quads_for_pattern(
                    Some(current.as_ref().into()),
                    Some(parent.as_ref()),
                    None,
                    Some(GraphNameRef::DefaultGraph),
                )
                .next()
            else {
                break;
            };
            let Term::NamedNode(next) = quad.map_err(index_error)?.object else {
                break;
            };
            let term = self.map_ox_term(&Term::NamedNode(next.clone()))?;
            if matches!(
                &term,
                RdfTerm::Iri {
                    entity: Some(QueryEntityRef::Page { .. } | QueryEntityRef::Tag { .. }),
                    ..
                }
            ) {
                remaining.record(&term)?;
                documents.push(term);
            }
            current = next;
        }
        Ok(documents)
    }
}

/// The column that reads the same predicate as a condition field.
fn field_source(field: &PlanField) -> PlanColumnSource {
    match field {
        PlanField::Content => PlanColumnSource::Content,
        PlanField::Property { key } => PlanColumnSource::Property { key: key.clone() },
        PlanField::Tag => PlanColumnSource::Tags,
        PlanField::Page => PlanColumnSource::Page,
        PlanField::SiblingIndex => PlanColumnSource::SiblingIndex,
        PlanField::Ancestor => unreachable!("ancestors follow the parent chain"),
    }
}
