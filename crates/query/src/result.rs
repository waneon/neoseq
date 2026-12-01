//! Projecting selected entities into a built result's typed value vectors.

use crate::api::{index_error, term_error};
use crate::exec::ResultBudget;
use crate::index::GraphIndex;
use crate::plan::{self, BuiltQueryPlan, BuiltResultColumn, PlanColumnSource, PlanSubject};
use crate::{BuiltResultRow, QueryBudget, QueryError, QueryResult, RdfTerm};
use oxigraph::model::{GraphNameRef, NamedNode};
use std::collections::{BTreeMap, HashSet};

impl GraphIndex {
    pub(crate) fn project_built(
        &self,
        plan: &BuiltQueryPlan,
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
        let mut ids = plan
            .columns
            .iter()
            .map(|column| column.id.clone())
            .collect::<HashSet<_>>();
        let columns = plan
            .columns
            .iter()
            .map(|column| {
                let mut companion = |suffix: &str| {
                    plan::semantics::moment_time_key(column).map(|_| {
                        let mut id = format!("{}:{suffix}", column.id);
                        while !ids.insert(id.clone()) {
                            id.push(':');
                        }
                        id
                    })
                };
                let time_column = companion("time");
                let status_column = companion("status");
                BuiltResultColumn {
                    id: column.id.clone(),
                    source: column.source.clone(),
                    label: column.label.clone(),
                    time_column,
                    status_column,
                }
            })
            .collect::<Vec<_>>();
        let mut output = Vec::with_capacity(rows.len());
        let mut remaining = ResultBudget::new(budget);
        for row in rows {
            let mut values = BTreeMap::new();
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
            for (column, descriptor) in plan.columns.iter().zip(&columns) {
                let field = if matches!(column.source, PlanColumnSource::Subject) {
                    remaining.record(term)?;
                    vec![term.clone()]
                } else {
                    self.project_field(&iri, &column.source, plan.subject, &mut remaining)?
                };
                values.insert(column.id.clone(), field);
                if let (Some(key), Some(id)) = (
                    plan::semantics::moment_time_key(column),
                    &descriptor.time_column,
                ) {
                    values.insert(
                        id.clone(),
                        self.project_field(
                            &iri,
                            &PlanColumnSource::Property { key: key.into() },
                            plan.subject,
                            &mut remaining,
                        )?,
                    );
                }
                if let Some(id) = &descriptor.status_column {
                    values.insert(
                        id.clone(),
                        self.project_field(
                            &iri,
                            &PlanColumnSource::Property {
                                key: "builtin.task-status".into(),
                            },
                            plan.subject,
                            &mut remaining,
                        )?,
                    );
                }
            }
            output.push(BuiltResultRow {
                subject: entity.clone(),
                values,
            });
        }
        let result = QueryResult::Built {
            subject: plan.subject,
            columns,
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

    pub(crate) fn project_field(
        &self,
        subject: &NamedNode,
        source: &PlanColumnSource,
        kind: PlanSubject,
        remaining: &mut ResultBudget,
    ) -> Result<Vec<RdfTerm>, QueryError> {
        let predicate = plan::project::column_predicate(source, kind)?
            .expect("subject is carried by the selected row");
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
}
