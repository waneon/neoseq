//! Executing logical algebra against one published index revision.

use crate::accel::{inject_query_bindings, inject_text_candidates, select_top_k_candidates};
use crate::api::{index_error, term_error};
use crate::entity_identity;
use crate::index::GraphIndex;
use crate::index::text::{TextPosition, normalize_text, text_matches};
use crate::plan::semantics::vocabulary;
use crate::sandbox::{resolve_text_needle, validate_query};
use crate::vocab::{ENDS_WITH_TEXT, ENTITY_NS, MATCHES_TEXT, QUERY_LANGUAGE, STARTS_WITH_TEXT};
use crate::{
    AuthoredQueryRequest, LogicalQuery, LogicalQueryRequest, QueryBudget, QueryError, QueryRequest,
    QueryResult, RdfTerm,
};
use oxigraph::model::{Dataset, GraphNameRef, Literal, NamedNode, Term};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub(crate) struct ResultBudget {
    values: usize,
    bytes: usize,
}

impl ResultBudget {
    pub(crate) fn new(budget: &QueryBudget) -> Self {
        Self {
            values: budget.max_values,
            bytes: budget.max_result_bytes,
        }
    }

    pub(crate) fn record(&mut self, term: &RdfTerm) -> Result<(), QueryError> {
        self.values = self.values.checked_sub(1).ok_or(QueryError::ResultBudget)?;
        let bytes = serde_json::to_vec(term)
            .map_err(|error| QueryError::Evaluation(error.to_string()))?
            .len();
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or(QueryError::ResultBudget)?;
        Ok(())
    }
}

impl GraphIndex {
    pub fn execute(&self, request: QueryRequest) -> Result<QueryResult, QueryError> {
        let budget = request.budget.bounded();
        if request.language != QUERY_LANGUAGE {
            return Err(QueryError::UnsupportedLanguage(request.language));
        }
        if request.source.len() > budget.max_source_bytes {
            return Err(QueryError::SourceBudget);
        }
        if request.bindings.len() > budget.max_bindings {
            return Err(QueryError::BindingBudget);
        }
        let query = LogicalQuery::from_sparql(&request.source)?;
        self.execute_logical(LogicalQueryRequest {
            query,
            bindings: request.bindings,
            budget,
        })
    }

    /// Lowers either authored form into the one logical execution boundary.
    ///
    /// Built plans never travel through SPARQL text. Raw SPARQL remains an
    /// explicit compatibility path and is parsed once by [`Self::execute`].
    pub fn execute_authored(
        &self,
        request: AuthoredQueryRequest,
    ) -> Result<QueryResult, QueryError> {
        match request {
            AuthoredQueryRequest::Built {
                plan,
                today,
                order_fields,
                budget,
            } => {
                let budget = budget.bounded();
                let authored_bytes = serde_json::to_vec(&plan)
                    .map_err(|error| QueryError::InvalidPlan(error.to_string()))?;
                if authored_bytes.len() > budget.max_source_bytes.min(domain::QUERY_PLAN_LIMIT) {
                    return Err(QueryError::SourceBudget);
                }
                let query = plan.compile(&self.graph_id, &today)?;
                let result = self.execute_logical(LogicalQueryRequest {
                    query,
                    bindings: BTreeMap::new(),
                    budget: budget.clone(),
                })?;
                self.project_built(&plan, &order_fields.unwrap_or_default(), result, &budget)
            }
            AuthoredQueryRequest::Catalog => {
                let catalog = &self.property_index.catalog;
                Ok(QueryResult::Catalog {
                    properties: catalog.properties(),
                    vocabulary: vocabulary(catalog),
                    revision: self.revision,
                    frontier: self.frontier.clone(),
                })
            }
            AuthoredQueryRequest::RawSparql {
                language,
                source,
                bindings,
                budget,
            } => self.execute(QueryRequest {
                language,
                source,
                bindings: bindings.unwrap_or_default(),
                budget,
            }),
        }
    }

    /// Executes typed logical algebra without serializing or parsing SPARQL.
    pub fn execute_logical(&self, request: LogicalQueryRequest) -> Result<QueryResult, QueryError> {
        let budget = request.budget.bounded();
        if request.bindings.len() > budget.max_bindings {
            return Err(QueryError::BindingBudget);
        }

        let mut query = request.query.into_algebra();
        let mut bindings = request.bindings;
        let text_calls = validate_query(&query, budget.max_algebra_operators, &bindings)?;
        entity_identity::normalize(&mut query, &mut bindings);
        let top_k_subjects = select_top_k_candidates(
            &query,
            &bindings,
            &self.text_index,
            &self.property_index,
            &self.normalized_text,
        )?;
        if top_k_subjects.is_none() {
            inject_text_candidates(
                &mut query,
                &bindings,
                &self.text_index,
                &self.normalized_text,
            )?;
        }
        let normalized_needles = text_calls
            .iter()
            .filter_map(|call| resolve_text_needle(call, &bindings))
            .map(|needle| {
                let normalized = normalize_text(&needle);
                (needle, normalized)
            })
            .collect::<HashMap<_, _>>();
        inject_query_bindings(&mut query, bindings)?;
        let candidate_dataset = top_k_subjects
            .map(|subjects| self.candidate_dataset(subjects))
            .transpose()?;

        let normalized_text = Arc::new(self.normalized_text.clone());
        let normalized_needles = Arc::new(normalized_needles);
        let mut evaluator = SparqlEvaluator::new();
        for (function, position) in [
            (MATCHES_TEXT, TextPosition::Anywhere),
            (STARTS_WITH_TEXT, TextPosition::Start),
            (ENDS_WITH_TEXT, TextPosition::End),
        ] {
            let normalized_text = Arc::clone(&normalized_text);
            let normalized_needles = Arc::clone(&normalized_needles);
            evaluator = evaluator.with_custom_function(
                NamedNode::new(function).map_err(term_error)?,
                move |arguments| {
                    let [Term::Literal(value), Term::Literal(needle)] = arguments else {
                        return None;
                    };
                    let analyzed_needle;
                    let normalized_needle = match normalized_needles.get(needle.value()) {
                        Some(normalized) => normalized.as_str(),
                        None => {
                            analyzed_needle = normalize_text(needle.value());
                            &analyzed_needle
                        }
                    };
                    let analyzed_value;
                    let normalized_value = match normalized_text.get(value.value()) {
                        Some(normalized) => normalized.as_str(),
                        None => {
                            analyzed_value = normalize_text(value.value());
                            &analyzed_value
                        }
                    };
                    Some(
                        Literal::from(text_matches(
                            value.value(),
                            normalized_value,
                            needle.value(),
                            normalized_needle,
                            position,
                        ))
                        .into(),
                    )
                },
            );
        }
        let prepared = evaluator.for_query(query);

        let evaluated = if let Some(dataset) = candidate_dataset.as_ref() {
            prepared.on_queryable_dataset(dataset).execute()
        } else {
            prepared.on_store(&self.store).execute()
        }
        .map_err(|error| QueryError::Evaluation(error.to_string()))?;

        let result = match evaluated {
            QueryResults::Boolean(value) => Ok(QueryResult::Ask {
                value,
                revision: self.revision,
                frontier: self.frontier.clone(),
            }),
            QueryResults::Solutions(mut solutions) => {
                let variables = solutions
                    .variables()
                    .iter()
                    .map(|variable| variable.as_str().to_owned())
                    .collect::<Vec<_>>();
                let mut rows = Vec::new();
                let mut remaining = ResultBudget::new(&budget);
                for solution in &mut solutions {
                    if rows.len() >= budget.max_rows {
                        return Err(QueryError::RowBudget);
                    }
                    let solution =
                        solution.map_err(|error| QueryError::Evaluation(error.to_string()))?;
                    let mut row = BTreeMap::new();
                    for variable in &variables {
                        if let Some(term) = solution.get(variable.as_str()) {
                            let value = self.map_ox_term(term)?;
                            remaining.record(&value)?;
                            row.insert(variable.clone(), value);
                        }
                    }
                    rows.push(row);
                }
                Ok(QueryResult::Select {
                    variables,
                    rows,
                    revision: self.revision,
                    frontier: self.frontier.clone(),
                })
            }
            QueryResults::Graph(_) => Err(QueryError::Disallowed(
                "CONSTRUCT and DESCRIBE are not supported".into(),
            )),
        }?;
        if serde_json::to_vec(&result)
            .map_err(|error| QueryError::Evaluation(error.to_string()))?
            .len()
            > budget.max_result_bytes
        {
            return Err(QueryError::ResultBudget);
        }
        Ok(result)
    }

    pub(crate) fn candidate_dataset(&self, subjects: Vec<String>) -> Result<Dataset, QueryError> {
        let mut dataset = Dataset::new();
        let mut pending = subjects
            .into_iter()
            .map(|subject| (subject, 0_u8))
            .collect::<VecDeque<_>>();
        let mut visited = HashSet::new();
        while let Some((subject, depth)) = pending.pop_front() {
            if !visited.insert(subject.clone()) {
                continue;
            }
            let subject = NamedNode::new(subject).map_err(term_error)?;
            for quad in self.store.quads_for_pattern(
                Some(subject.as_ref().into()),
                None,
                None,
                Some(GraphNameRef::DefaultGraph),
            ) {
                let quad = quad.map_err(index_error)?;
                if depth < 2
                    && let Term::NamedNode(object) = &quad.object
                    && object.as_str().starts_with(ENTITY_NS)
                {
                    pending.push_back((object.as_str().to_owned(), depth + 1));
                }
                dataset.insert(&quad);
            }
        }
        Ok(dataset)
    }

    pub(crate) fn map_ox_term(&self, term: &Term) -> Result<RdfTerm, QueryError> {
        match term {
            Term::NamedNode(node) => Ok(RdfTerm::Iri {
                value: node.as_str().to_owned(),
                entity: self.entity_refs.get(node.as_str()).cloned(),
            }),
            Term::Literal(literal) => Ok(RdfTerm::Literal {
                value: literal.value().to_owned(),
                datatype: literal.datatype().as_str().to_owned(),
                language: literal.language().map(str::to_owned),
            }),
            Term::BlankNode(_) => Err(QueryError::InvalidTerm(
                "blank nodes are not part of the Neoseq projection".into(),
            )),
        }
    }
}
