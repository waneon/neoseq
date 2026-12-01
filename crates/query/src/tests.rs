//! Index, sandbox, accelerator, and built-result behaviour over small graphs.

use crate::accel::{inject_values, select_top_k_candidates, simple_core, top_k_parts};
use crate::index::store::snapshot_fingerprint;
use crate::index::text::TextIndex;
use crate::plan::{PlanOperator, SubjectVocabulary};
use crate::vocab::named;
use crate::*;
use domain::{
    BlockId, BlockSnapshot, Cardinality, GraphId, GraphSettings, GraphSnapshot, LocalDate,
    OutlineOwner, PageId, PageReferenceSpan, PageSnapshot, PropertyBag, PropertyField, PropertyKey,
    PropertyType, PropertyValue, TagId, TagSnapshot,
};
use oxigraph::model::{Literal, Term, Variable, vocab::rdf, vocab::xsd};
use spargebra::algebra::{Expression, GraphPattern, OrderExpression};
use spargebra::{Query, SparqlParser};
use std::collections::{BTreeMap, HashMap};

fn single(key: &str, value: PropertyValue) -> PropertyField {
    PropertyField {
        key: PropertyKey::new(key).unwrap(),
        value_type: value.property_type(),
        cardinality: Cardinality::Single,
        values: vec![value],
    }
}

fn bag(fields: impl IntoIterator<Item = PropertyField>) -> PropertyBag {
    PropertyBag::try_from_fields(fields).unwrap()
}

fn snapshot() -> GraphSnapshot {
    GraphSnapshot {
        schema_version: domain::SCHEMA_VERSION,
        graph_id: GraphId::new("query graph").unwrap(),
        page_directory: vec![],
        pages: vec![PageSnapshot {
            id: PageId::new("today").unwrap(),
            title: "Today".into(),
            properties: bag([
                single("user.count", PropertyValue::Number(3.5)),
                single("user.flag", PropertyValue::Checkbox(true)),
                single(
                    "user.link",
                    PropertyValue::Page(PageId::new("missing-page").unwrap()),
                ),
                PropertyField {
                    key: PropertyKey::new("user.alias").unwrap(),
                    value_type: PropertyType::String,
                    cardinality: Cardinality::Set,
                    values: vec![
                        PropertyValue::String("one".into()),
                        PropertyValue::String("two".into()),
                    ],
                },
                PropertyField {
                    key: PropertyKey::new("user.empty").unwrap(),
                    value_type: PropertyType::String,
                    cardinality: Cardinality::Single,
                    values: vec![],
                },
            ]),
            tags: vec![TagId::new("project").unwrap()],
            blocks: vec![BlockSnapshot {
                id: BlockId::new("todo-1").unwrap(),
                markdown: "Ship the Query Engine".into(),
                content: vec![domain::InlineContent::Markdown {
                    value: "Ship the Query Engine".into(),
                }],
                page_references: vec![],
                properties: bag([
                    single("builtin.task-status", PropertyValue::String("todo".into())),
                    single(
                        "builtin.task-deadline",
                        PropertyValue::Date(LocalDate::new("2026-08-05").unwrap()),
                    ),
                ]),
                tags: vec![TagId::new("project").unwrap()],
                children: vec![],
            }],
        }],
        tags: vec![TagSnapshot {
            id: TagId::new("project").unwrap(),
            name: "Project".into(),
            properties: PropertyBag::new(),
            defaults: bag([single(
                "builtin.task-priority",
                PropertyValue::String("high".into()),
            )]),
            blocks: vec![],
        }],
        settings: GraphSettings::default(),
        conflicts: vec![],
        quarantined: vec![],
    }
}

fn ordered_snapshot(block_count: usize) -> GraphSnapshot {
    GraphSnapshot {
        schema_version: domain::SCHEMA_VERSION,
        graph_id: GraphId::new("ordered-query").unwrap(),
        page_directory: vec![],
        pages: vec![PageSnapshot {
            id: PageId::new("ordered-page").unwrap(),
            title: "Ordered".into(),
            properties: PropertyBag::new(),
            tags: vec![],
            blocks: (0..block_count)
                .map(|index| BlockSnapshot {
                    id: BlockId::new(format!("block-{index:05}")).unwrap(),
                    markdown: format!("Block {index}"),
                    content: vec![domain::InlineContent::Markdown {
                        value: format!("Block {index}"),
                    }],
                    page_references: vec![],
                    properties: bag([
                        single("builtin.task-status", PropertyValue::String("todo".into())),
                        single(
                            "builtin.task-deadline",
                            PropertyValue::Date(
                                LocalDate::new(format!("2026-08-{:02}", index % 15 + 1)).unwrap(),
                            ),
                        ),
                    ]),
                    tags: vec![],
                    children: vec![],
                })
                .collect(),
        }],
        tags: vec![],
        settings: GraphSettings::default(),
        conflicts: vec![],
        quarantined: vec![],
    }
}

fn request(source: &str) -> QueryRequest {
    QueryRequest {
        language: QUERY_LANGUAGE.into(),
        source: source.into(),
        bindings: BTreeMap::new(),
        budget: QueryBudget::default(),
    }
}

#[test]
fn legacy_tag_iris_resolve_without_rewriting_literal_text() {
    let snapshot = snapshot();
    let index = GraphIndex::new(&snapshot).unwrap();
    let source = r#"PREFIX neo: <urn:neoseq:vocab:v1:>
      SELECT ?name ?literal WHERE {
        <urn:neoseq:entity:query%20graph:tag:project> neo:name ?name .
        BIND("urn:neoseq:entity:query%20graph:tag:project" AS ?literal)
      }"#;
    let QueryResult::Select { rows, .. } = index.execute(request(source)).unwrap() else {
        panic!("expected SELECT");
    };
    assert_eq!(rows.len(), 1);
    assert!(matches!(&rows[0]["name"], RdfTerm::Literal { value, .. } if value == "Project"));
    assert!(
        matches!(&rows[0]["literal"], RdfTerm::Literal { value, .. } if value == "urn:neoseq:entity:query%20graph:tag:project")
    );
}

#[test]
fn trigram_postings_return_exact_candidates_and_track_replacements() {
    let mut index = TextIndex::default();
    let mut normalized = HashMap::new();
    index
        .insert(
            "urn:first".into(),
            "Alpha, Query Engine".into(),
            &mut normalized,
        )
        .unwrap();
    index
        .insert(
            "urn:second".into(),
            "Alpha elsewhere".into(),
            &mut normalized,
        )
        .unwrap();

    assert_eq!(
        index.candidates("query engine", &normalized).unwrap(),
        ["urn:first"]
    );
    assert!(
        index
            .candidates("missing trigram", &normalized)
            .unwrap()
            .is_empty()
    );
    assert!(index.candidates("qu", &normalized).is_none());

    index
        .insert("urn:first".into(), "Replaced text".into(), &mut normalized)
        .unwrap();
    assert!(
        index
            .candidates("query engine", &normalized)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        index.candidates("replaced", &normalized).unwrap(),
        ["urn:first"]
    );
    index.remove("urn:first", &mut normalized);
    assert!(
        index
            .candidates("replaced", &normalized)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejects_dataset_and_federation_forms_wherever_they_nest() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    for source in [
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { GRAPH <urn:other> { ?item neo:content ?content } }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { SERVICE <https://example.test/sparql> { ?item neo:content ?content } }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { ?item neo:content ?content . FILTER EXISTS { SERVICE SILENT <https://example.test/sparql> { ?item neo:content ?other } } }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> SELECT ?item WHERE { { ?item neo:content ?content } UNION { GRAPH ?g { ?item neo:content ?content } } }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> SELECT ?item FROM <urn:other> WHERE { ?item neo:content ?content }",
    ] {
        assert!(
            matches!(
                index.execute(request(source)),
                Err(QueryError::Disallowed(_))
            ),
            "{source}"
        );
    }
}

#[test]
fn matches_text_keeps_symbol_only_needles_literal() {
    let mut graph = snapshot();
    let block = &mut graph.pages[0].blocks[0];
    block.markdown = "Ship / docs # 🎉".into();
    block.content = vec![domain::InlineContent::Markdown {
        value: block.markdown.clone(),
    }];
    let index = GraphIndex::new(&graph).unwrap();
    for (needle, expected) in [
        ("/", 1),
        (" # ", 1),
        ("🎉", 1),
        ("!!!", 0),
        ("", 0),
        ("   ", 0),
        ("SHIP docs", 1),
    ] {
        let mut query = request(
            "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
             SELECT ?entity WHERE {\n\
               ?entity neo:content ?content .\n\
               FILTER(neo:matchesText(?content, ?needle))\n\
             } ORDER BY ?entity LIMIT 20",
        );
        query.bindings.insert(
            "needle".into(),
            RdfTerm::Literal {
                value: needle.into(),
                datatype: xsd::STRING.as_str().into(),
                language: None,
            },
        );
        let QueryResult::Select { rows, .. } = index.execute(query).unwrap() else {
            panic!("expected SELECT result");
        };
        assert_eq!(rows.len(), expected, "needle: {needle:?}");
    }
}

#[test]
fn matches_text_keeps_symbols_attached_to_a_word() {
    let mut graph = snapshot();
    let block = &mut graph.pages[0].blocks[0];
    block.markdown = "C# notes on foo bar".into();
    block.content = vec![domain::InlineContent::Markdown {
        value: block.markdown.clone(),
    }];
    let index = GraphIndex::new(&graph).unwrap();
    for (needle, expected) in [
        ("C++", 0),
        ("c#", 1),
        ("C", 1),
        ("foo-bar", 1),
        ("notes.", 0),
    ] {
        let mut query = request(
            "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
             SELECT ?entity WHERE {\n\
               ?entity neo:content ?content .\n\
               FILTER(neo:matchesText(?content, ?needle))\n\
             } ORDER BY ?entity LIMIT 20",
        );
        query.bindings.insert(
            "needle".into(),
            RdfTerm::Literal {
                value: needle.into(),
                datatype: xsd::STRING.as_str().into(),
                language: None,
            },
        );
        let QueryResult::Select { rows, .. } = index.execute(query).unwrap() else {
            panic!("expected SELECT result");
        };
        assert_eq!(rows.len(), expected, "needle: {needle:?}");
    }
}

#[test]
fn bound_values_join_the_patterns_they_constrain() {
    // The optimizer never reorders inside a join operand that is not a join,
    // so a VALUES table beside an OPTIONAL or UNION would leave the patterns
    // under it without join keys.
    let Query::Select { mut pattern, .. } = SparqlParser::new()
        .parse_query(
            "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
             SELECT ?entity ?owner WHERE {\n\
               { ?entity neo:content ?content } UNION { ?entity neo:name ?content }\n\
               OPTIONAL { ?entity neo:owner ?owner }\n\
               MINUS { ?entity neo:tag ?tag }\n\
               FILTER(neo:matchesText(?content, ?needle))\n\
             } ORDER BY ?content",
        )
        .unwrap()
    else {
        panic!("expected SELECT");
    };
    inject_values(
        &mut pattern,
        vec![Variable::new("needle").unwrap()],
        vec![vec![Some(Literal::from("x").into())]],
    );

    fn tables(pattern: &GraphPattern) -> usize {
        match pattern {
            GraphPattern::Join { left, right } => {
                if let GraphPattern::Values { .. } = left.as_ref() {
                    assert!(
                        matches!(
                            right.as_ref(),
                            GraphPattern::Bgp { .. } | GraphPattern::Join { .. }
                        ),
                        "VALUES joined above {right:?}"
                    );
                    return 1 + tables(right);
                }
                tables(left) + tables(right)
            }
            GraphPattern::Values { .. } => panic!("VALUES outside a join"),
            GraphPattern::Filter { inner, .. }
            | GraphPattern::Extend { inner, .. }
            | GraphPattern::OrderBy { inner, .. }
            | GraphPattern::Project { inner, .. }
            | GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner }
            | GraphPattern::Slice { inner, .. }
            | GraphPattern::Group { inner, .. } => tables(inner),
            GraphPattern::LeftJoin { left, right, .. }
            | GraphPattern::Minus { left, right }
            | GraphPattern::Union { left, right } => tables(left) + tables(right),
            _ => 0,
        }
    }
    assert_eq!(tables(&pattern), 2, "one table per UNION branch");
}

#[test]
fn matches_text_enforces_its_plannable_shape() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    for source in [
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { FILTER(neo:matchesText(\"content\", \"needle\")) }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { ?item neo:content ?content . FILTER(neo:matchesText(?content, ?needle)) }",
        "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { ?item neo:page ?content . FILTER(neo:matchesText(?content, \"needle\")) }",
    ] {
        assert!(matches!(
            index.execute(request(source)),
            Err(QueryError::Disallowed(_))
        ));
    }

    assert!(matches!(
        index
            .execute(request(
                "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { ?tag neo:name ?name . FILTER(neo:matchesText(?name, \"project\")) }",
            ))
            .unwrap(),
        QueryResult::Ask { value: true, .. }
    ));
}

#[test]
fn top_k_preselection_skips_small_property_candidate_sets() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    let mut request = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?block ?deadline WHERE {\n\
           ?block a neo:Block ;\n\
                  prop:builtin.task-status ?status ;\n\
                  prop:builtin.task-deadline ?deadline .\n\
           FILTER (?deadline <= ?today)\n\
         } ORDER BY ?deadline ?block LIMIT 100",
    );
    request.bindings.insert(
        "status".into(),
        RdfTerm::Literal {
            value: "todo".into(),
            datatype: xsd::STRING.as_str().into(),
            language: None,
        },
    );
    request.bindings.insert(
        "today".into(),
        RdfTerm::Literal {
            value: "2026-08-15".into(),
            datatype: xsd::DATE.as_str().into(),
            language: None,
        },
    );
    let query = SparqlParser::new().parse_query(&request.source).unwrap();
    assert!(
        select_top_k_candidates(
            &query,
            &request.bindings,
            &index.text_index,
            &index.property_index,
            &index.normalized_text,
        )
        .unwrap()
        .is_none(),
        "{}",
        query.to_sse()
    );
    assert!(!query.to_sse().contains("(table (vars ?block)"));
}

#[test]
fn top_k_shape_rejects_inline_values_and_optional_filters() {
    for source in [
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         SELECT ?block WHERE {\n\
           ?block a neo:Block .\n\
           VALUES ?block { <urn:neoseq:entity:query%20graph:block:todo-1> }\n\
         } ORDER BY ?block LIMIT 10",
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?block ?deadline WHERE {\n\
           ?block a neo:Block .\n\
           OPTIONAL { ?block prop:builtin.task-deadline ?deadline .\n\
                      FILTER(?deadline < \"2026-08-15\"^^<http://www.w3.org/2001/XMLSchema#date>) }\n\
         } ORDER BY ASC(IF(BOUND(?deadline), 0, 1)) ?deadline ?block LIMIT 10",
    ] {
        let query = SparqlParser::new().parse_query(source).unwrap();
        let Query::Select { pattern, .. } = &query else {
            panic!("expected SELECT")
        };
        let (core, _, _) = top_k_parts(pattern).unwrap();
        assert!(simple_core(core).is_none(), "{}", query.to_sse());
    }
}

#[test]
fn ordered_property_top_k_matches_the_full_sparql_fallback() {
    let index = GraphIndex::new(&ordered_snapshot(12_001)).unwrap();
    let source = "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
                  PREFIX prop: <urn:neoseq:property:>\n\
                  SELECT ?block ?deadline WHERE {\n\
                    ?block a neo:Block ;\n\
                           prop:builtin.task-status ?status ;\n\
                           prop:builtin.task-deadline ?deadline .\n\
                    FILTER (?deadline <= ?today)\n\
                  } ORDER BY ?deadline ?block LIMIT 100";
    let mut accelerated = request(source);
    accelerated.bindings.insert(
        "status".into(),
        RdfTerm::Literal {
            value: "todo".into(),
            datatype: xsd::STRING.as_str().into(),
            language: None,
        },
    );
    accelerated.bindings.insert(
        "today".into(),
        RdfTerm::Literal {
            value: "2026-08-15".into(),
            datatype: xsd::DATE.as_str().into(),
            language: None,
        },
    );
    let parsed = SparqlParser::new().parse_query(source).unwrap();
    assert_eq!(
        select_top_k_candidates(
            &parsed,
            &accelerated.bindings,
            &index.text_index,
            &index.property_index,
            &index.normalized_text,
        )
        .unwrap()
        .unwrap()
        .len(),
        100
    );

    let mut fallback = accelerated.clone();
    fallback.source = fallback
        .source
        .replace("} ORDER BY", "  FILTER(STRLEN(\"x\") = 1)\n} ORDER BY");
    let QueryResult::Select {
        rows: accelerated, ..
    } = index.execute(accelerated).unwrap()
    else {
        panic!("expected SELECT")
    };
    let QueryResult::Select { rows: fallback, .. } = index.execute(fallback).unwrap() else {
        panic!("expected SELECT")
    };
    assert_eq!(accelerated, fallback);
}

/// Property values are stored as `xsd:double`, while a hand-written bound
/// such as `5` is an `xsd:integer`. SPARQL compares the two by value, so the
/// accelerator's candidate set must too: otherwise every stored number sorts
/// below every integer bound, `< 5` admits every subject, and a descending
/// top-k keeps only rows the final filter then discards.
#[test]
fn numeric_top_k_compares_integer_bounds_and_stored_doubles_by_value() {
    let mut snapshot = ordered_snapshot(12_001);
    for (index, block) in snapshot.pages[0].blocks.iter_mut().enumerate() {
        block.properties = bag([single(
            "user.estimate",
            PropertyValue::Number((index % 10) as f64),
        )]);
    }
    let index = GraphIndex::new(&snapshot).unwrap();
    for (filter, order, expected) in [
        ("?estimate < 5", "DESC(?estimate) ?block", "4"),
        ("?estimate <= 4", "DESC(?estimate) ?block", "4"),
        ("?estimate = 4", "?estimate ?block", "4"),
        ("?estimate >= 9", "?estimate ?block", "9"),
    ] {
        let source = format!(
            "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
             PREFIX prop: <urn:neoseq:property:>\n\
             SELECT ?block ?estimate WHERE {{\n\
               ?block a neo:Block ; prop:user.estimate ?estimate .\n\
               FILTER ({filter})\n\
             }} ORDER BY {order} LIMIT 100"
        );
        let QueryResult::Select { rows, .. } = index.execute(request(&source)).unwrap() else {
            panic!("expected SELECT")
        };
        // An unplannable filter beside it keeps the same question off the
        // accelerator, so Oxigraph alone answers it.
        let unaccelerated = source.replace("} ORDER BY", "  FILTER(STRLEN(\"x\") = 1)\n} ORDER BY");
        let QueryResult::Select {
            rows: expected_rows,
            ..
        } = index.execute(request(&unaccelerated)).unwrap()
        else {
            panic!("expected SELECT")
        };
        assert_eq!(rows.len(), 100, "{filter} ORDER BY {order}");
        assert!(rows == expected_rows, "{filter} ORDER BY {order}");
        assert!(
            rows.iter().all(|row| matches!(
                &row["estimate"],
                RdfTerm::Literal { value, .. } if value.parse::<f64>().unwrap()
                    == expected.parse::<f64>().unwrap()
            )),
            "{filter} ORDER BY {order}"
        );
    }
}

#[test]
fn projects_entities_properties_tags_and_hierarchy() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    assert_eq!(index.triple_count(), 28);
    let triples = index.semantic_triples().join("\n");
    assert!(triples.contains("urn:neoseq:property:builtin.task-status"));
    assert!(triples.contains("urn:neoseq:default-property:builtin.task-priority"));
    assert!(triples.contains("missing-page"));
    assert!(triples.contains(xsd::BOOLEAN.as_str()));
    assert!(triples.contains(xsd::DOUBLE.as_str()));
    assert!(triples.contains("urn:neoseq:vocab:v1:parent"));
    assert!(triples.contains("query%20graph"));
    assert!(triples.contains("<urn:neoseq:property-key:user.empty>"));
    assert!(!triples.contains("<urn:neoseq:property:user.empty>"));
}

#[test]
fn projects_semantic_page_reference_edges() {
    let mut source = snapshot();
    source.pages[0].blocks[0].page_references = vec![PageReferenceSpan {
        start: 0,
        end: 9,
        index: 0,
        page_id: PageId::new("today").unwrap(),
    }];
    let triples = GraphIndex::new(&source)
        .unwrap()
        .semantic_triples()
        .join("\n");
    assert!(triples.contains("urn:neoseq:vocab:v1:references"));
    assert!(triples.contains("urn:neoseq:entity:query%20graph:page:today"));
}

#[test]
fn projects_tag_owned_blocks_with_their_outline_owner() {
    let mut source = snapshot();
    source.tags[0].blocks.push(BlockSnapshot {
        id: BlockId::new("tag-note").unwrap(),
        markdown: "Notes about this tag".into(),
        content: vec![domain::InlineContent::Markdown {
            value: "Notes about this tag".into(),
        }],
        page_references: vec![],
        properties: PropertyBag::new(),
        tags: vec![],
        children: vec![],
    });
    let tag_iri = entity_iri(&source.graph_id, "tag", "project").unwrap();
    let index = GraphIndex::new(&source).unwrap();
    let query = request(&format!(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         SELECT ?block WHERE {{ ?block a neo:Block; neo:owner <{}> }}",
        tag_iri.as_str(),
    ));
    let QueryResult::Select { rows, .. } = index.execute(query).unwrap() else {
        panic!("expected SELECT")
    };
    assert!(matches!(
        rows.as_slice(),
        [row] if matches!(
            row.get("block"),
            Some(RdfTerm::Iri {
                entity: Some(QueryEntityRef::Block {
                    owner: OutlineOwner::Tag { id },
                    id: block,
                }),
                ..
            }) if id.as_str() == "project" && block == "tag-note"
        )
    ));
}

#[test]
fn sparql_executes_select_with_typed_binding_and_entity_metadata() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    let mut query = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?block ?deadline WHERE {\n\
           ?block a neo:Block; prop:builtin.task-status \"todo\";\n\
             prop:builtin.task-deadline ?deadline; neo:content ?content.\n\
           FILTER(?deadline <= ?today && neo:matchesText(?content, ?needle))\n\
         } ORDER BY ?block",
    );
    query.bindings.insert(
        "today".into(),
        RdfTerm::Literal {
            value: "2026-08-06".into(),
            datatype: xsd::DATE.as_str().into(),
            language: None,
        },
    );
    query.bindings.insert(
        "needle".into(),
        RdfTerm::Literal {
            value: "query engine".into(),
            datatype: xsd::STRING.as_str().into(),
            language: None,
        },
    );
    let QueryResult::Select { rows, .. } = index.execute(query).unwrap() else {
        panic!("expected SELECT")
    };
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0].get("block"),
        Some(RdfTerm::Iri {
            entity: Some(QueryEntityRef::Block { id, .. }),
            ..
        }) if id == "todo-1"
    ));
}

#[test]
fn typed_logical_query_matches_raw_sparql_without_a_text_round_trip() {
    use crate::logical::{bgp, triple};

    let index = GraphIndex::new(&snapshot()).unwrap();
    let block = Variable::new("block").unwrap();
    let deadline = Variable::new("deadline").unwrap();
    let status = Variable::new("status").unwrap();
    let today = Variable::new("today").unwrap();
    let core = bgp([
        triple(
            block.clone(),
            named(rdf::TYPE.as_str()).unwrap(),
            named(&format!("{NEO_NS}Block")).unwrap(),
        ),
        triple(
            block.clone(),
            named(&format!("{PROPERTY_NS}builtin.task-status")).unwrap(),
            status.clone(),
        ),
        triple(
            block.clone(),
            named(&format!("{PROPERTY_NS}builtin.task-deadline")).unwrap(),
            deadline.clone(),
        ),
    ]);
    let logical = LogicalQuery::select(
        GraphPattern::Filter {
            expr: Expression::LessOrEqual(
                Box::new(deadline.clone().into()),
                Box::new(today.clone().into()),
            ),
            inner: Box::new(core),
        },
        [block.clone(), deadline.clone()],
    )
    .order_by([
        OrderExpression::Asc(deadline.into()),
        OrderExpression::Asc(block.into()),
    ])
    .limit(100)
    .build();

    let bindings = BTreeMap::from([
        (
            "status".into(),
            RdfTerm::Literal {
                value: "todo".into(),
                datatype: xsd::STRING.as_str().into(),
                language: None,
            },
        ),
        (
            "today".into(),
            RdfTerm::Literal {
                value: "2026-08-15".into(),
                datatype: xsd::DATE.as_str().into(),
                language: None,
            },
        ),
    ]);
    let logical_result = index
        .execute_logical(LogicalQueryRequest {
            query: logical,
            bindings: bindings.clone(),
            budget: QueryBudget::default(),
        })
        .unwrap();

    let mut raw = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?block ?deadline WHERE {\n\
           ?block a neo:Block ;\n\
                  prop:builtin.task-status ?status ;\n\
                  prop:builtin.task-deadline ?deadline .\n\
           FILTER (?deadline <= ?today)\n\
         } ORDER BY ?deadline ?block LIMIT 100",
    );
    raw.bindings = bindings;
    assert_eq!(logical_result, index.execute(raw).unwrap());
}

fn built_plan(columns: serde_json::Value) -> BuiltQueryPlan {
    serde_json::from_value(serde_json::json!({
        "version": domain::QUERY_PLAN_VERSION,
        "grain": "entity",
        "subject": "block",
        "where": { "id": "root", "kind": "group", "match": "all", "children": [] },
        "columns": columns,
        "limit": 100
    }))
    .unwrap()
}

fn built_request(plan: BuiltQueryPlan) -> AuthoredQueryRequest {
    AuthoredQueryRequest::Built {
        plan,
        today: LocalDate::new("2026-08-18").unwrap(),
        order_fields: None,
        budget: QueryBudget::default(),
    }
}

#[test]
fn built_predicates_keep_the_raw_query_semantics() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    let mut plan = built_plan(serde_json::json!([{"id": "text", "source": {"kind": "content"}}]));
    plan.where_clause = serde_json::from_value(serde_json::json!({
        "id": "root", "kind": "group", "match": "all", "children": [
            {"id": "status", "kind": "condition", "field": {"kind": "property", "key": "builtin.task-status"}, "op": "equals", "value": {"type": "text", "value": "todo"}},
            {"id": "either", "kind": "group", "match": "any", "children": [
                {"id": "tag", "kind": "condition", "field": {"kind": "tag"}, "op": "equals", "value": {"type": "tag", "value": "missing"}},
                {"id": "date", "kind": "condition", "field": {"kind": "property", "key": "builtin.task-deadline"}, "op": "lte", "value": {"type": "relative", "value": {"unit": "day", "offset": 0}}}
            ]},
            {"id": "exclude", "kind": "group", "match": "none", "children": [
                {"id": "done", "kind": "condition", "field": {"kind": "property", "key": "user.done"}, "op": "is_set"}
            ]}
        ]
    })).unwrap();
    let QueryResult::Built { rows: entities, .. } =
        index.execute_authored(built_request(plan)).unwrap()
    else {
        panic!("expected built result")
    };
    let missing = entity_iri(&index.graph_id, "tag", "missing")
        .unwrap()
        .as_str()
        .to_owned();
    let QueryResult::Select { rows: raw, .. } = index.execute(request(&format!(
        "PREFIX neo: <{NEO_NS}> PREFIX prop: <{PROPERTY_NS}> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> \
         SELECT ?text WHERE {{ \
         ?block a neo:Block; prop:builtin.task-status \"todo\"; neo:content ?text. \
         FILTER(EXISTS {{?block neo:tag <{missing}>}} || EXISTS {{?block prop:builtin.task-deadline ?date. FILTER(?date <= \"2026-08-18\"^^xsd:date)}}) \
         FILTER NOT EXISTS {{?block prop:user.done ?done}} }}"
    ))).unwrap() else { panic!("expected SELECT") };
    assert_eq!(entities.len(), 1);
    assert_eq!(raw.len(), 1);
    assert_eq!(entities[0].values["text"], vec![raw[0]["text"].clone()]);
}

/// The page fixture with a second page that has none of its properties.
fn sparse_snapshot() -> GraphSnapshot {
    let mut snapshot = snapshot();
    let mut bare = snapshot.pages[0].clone();
    bare.id = PageId::new("bare").unwrap();
    bare.properties = PropertyBag::new();
    bare.tags.clear();
    bare.blocks.clear();
    snapshot.pages.push(bare);
    snapshot
}

fn page_plan(columns: serde_json::Value, conditions: serde_json::Value) -> BuiltQueryPlan {
    let mut plan = built_plan(columns);
    plan.subject = PlanSubject::Page;
    plan.where_clause = serde_json::from_value(serde_json::json!({
        "id": "root", "kind": "group", "match": "all", "children": conditions
    }))
    .unwrap();
    plan
}

#[test]
fn graph_defined_properties_compare_as_the_type_their_values_carry() {
    let index = GraphIndex::new(&sparse_snapshot()).unwrap();
    let subject = serde_json::json!([{"id": "subject", "source": {"kind": "subject"}}]);
    for condition in [
        serde_json::json!({"field": {"kind": "property", "key": "user.count"}, "op": "equals", "value": {"type": "number", "value": 3.5}}),
        serde_json::json!({"field": {"kind": "property", "key": "user.count"}, "op": "between", "value": {"type": "number", "value": 3}, "value2": {"type": "number", "value": 4}}),
        serde_json::json!({"field": {"kind": "property", "key": "user.flag"}, "op": "is_true"}),
        serde_json::json!({"field": {"kind": "property", "key": "user.link"}, "op": "equals", "value": {"type": "page", "value": "missing-page"}}),
        serde_json::json!({"field": {"kind": "property", "key": "user.link"}, "op": "any_of", "value": {"type": "list", "values": ["missing-page"]}}),
        serde_json::json!({"field": {"kind": "property", "key": "user.alias"}, "op": "any_of", "value": {"type": "list", "values": ["two"]}}),
    ] {
        let mut condition = condition;
        condition["id"] = "c".into();
        condition["kind"] = "condition".into();
        let plan = page_plan(subject.clone(), serde_json::json!([condition.clone()]));
        let QueryResult::Built { rows, .. } = index.execute_authored(built_request(plan)).unwrap()
        else {
            panic!("expected built result")
        };
        assert!(
            matches!(&rows[..], [row] if matches!(&row.subject, QueryEntityRef::Page { id } if id == "today")),
            "{condition}"
        );
    }
    let contains_number = page_plan(
        subject,
        serde_json::json!([{"id": "c", "kind": "condition", "field": {"kind": "property", "key": "user.count"}, "op": "contains", "value": {"type": "number", "value": 3}}]),
    );
    assert!(
        index
            .execute_authored(built_request(contains_number))
            .is_err()
    );

    // "Is not" compares a value; the bare page has none to compare.
    let not_equals = page_plan(
        serde_json::json!([{"id": "subject", "source": {"kind": "subject"}}]),
        serde_json::json!([{"id": "c", "kind": "condition", "field": {"kind": "property", "key": "user.count"}, "op": "not_equals", "value": {"type": "number", "value": 1}}]),
    );
    let QueryResult::Built { rows, .. } =
        index.execute_authored(built_request(not_equals)).unwrap()
    else {
        panic!("expected built result")
    };
    assert!(
        matches!(&rows[..], [row] if matches!(&row.subject, QueryEntityRef::Page { id } if id == "today"))
    );
}

#[test]
fn entity_membership_is_independent_of_fields_and_repeated_values() {
    let mut snapshot = snapshot();
    let mut second = snapshot.pages[0].blocks[0].clone();
    second.id = BlockId::new("todo-2").unwrap();
    second.tags.clear();
    snapshot.pages[0].blocks.push(second);
    let index = GraphIndex::new(&snapshot).unwrap();
    let text = serde_json::json!({"id": "text", "source": {"kind": "content"}});
    let QueryResult::Built { rows: plain, .. } = index
        .execute_authored(built_request(built_plan(serde_json::json!([text]))))
        .unwrap()
    else {
        panic!("expected built result")
    };
    let QueryResult::Built { rows, columns, .. } = index
        .execute_authored(built_request(built_plan(serde_json::json!([
            text,
            {"id": "tags", "source": {"kind": "tags"}},
            {"id": "missing", "source": {"kind": "property", "key": "user.missing"}}
        ]))))
        .unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        plain.iter().map(|row| &row.subject).collect::<Vec<_>>(),
        rows.iter().map(|row| &row.subject).collect::<Vec<_>>()
    );
    assert_eq!(rows[0].values["text"], rows[1].values["text"]);
    assert!(
        matches!(&rows[0].values["tags"][0], RdfTerm::Iri { entity: Some(QueryEntityRef::Tag { id }), .. } if id == "project")
    );
    assert!(rows[1].values["tags"].is_empty());
    assert!(rows.iter().all(|row| row.values["missing"].is_empty()));
    assert_eq!(columns[1].id, "tags");
    assert_eq!(columns[1].source, PlanColumnSource::Tags);
}

#[test]
fn entity_limit_selects_subjects_before_projecting_repeated_fields() {
    let mut snapshot = snapshot();
    let mut second = snapshot.pages[0].blocks[0].clone();
    second.id = BlockId::new("todo-2").unwrap();
    snapshot.pages[0].blocks.push(second);
    snapshot.pages[0].blocks[0]
        .tags
        .push(TagId::new("later").unwrap());
    let mut tag = snapshot.tags[0].clone();
    tag.id = TagId::new("later").unwrap();
    tag.name = "Later".into();
    snapshot.tags.push(tag);
    let index = GraphIndex::new(&snapshot).unwrap();
    let mut plan = built_plan(serde_json::json!([{ "id": "tags", "source": {"kind": "tags"} }]));
    plan.limit = PlanLimit::new(1).unwrap();
    let QueryResult::Built { rows, .. } = index.execute_authored(built_request(plan)).unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].values["tags"].len(), 2);
}

#[test]
fn typed_vectors_preserve_empty_strings_separators_and_reference_identity() {
    let mut snapshot = snapshot();
    snapshot.pages[0].blocks[0].properties = bag([
        PropertyField {
            key: PropertyKey::new("user.alias").unwrap(),
            value_type: PropertyType::String,
            cardinality: Cardinality::Set,
            values: vec![
                PropertyValue::String("".into()),
                PropertyValue::String("one\u{1f}two".into()),
            ],
        },
        single("user.number", PropertyValue::Number(3.5)),
        single(
            "user.reference",
            PropertyValue::Page(PageId::new("today").unwrap()),
        ),
    ]);
    let index = GraphIndex::new(&snapshot).unwrap();
    let QueryResult::Built { rows, .. } = index
        .execute_authored(built_request(built_plan(serde_json::json!([
            {"id": "aliases", "source": {"kind": "property", "key": "user.alias"}},
            {"id": "number", "source": {"kind": "property", "key": "user.number"}},
            {"id": "reference", "source": {"kind": "property", "key": "user.reference"}}
        ]))))
        .unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(rows[0].values["aliases"].len(), 2);
    assert!(
        rows[0].values["aliases"]
            .iter()
            .any(|term| matches!(term, RdfTerm::Literal {value, ..} if value.is_empty()))
    );
    assert!(
        rows[0].values["aliases"]
            .iter()
            .any(|term| matches!(term, RdfTerm::Literal {value, ..} if value == "one\u{1f}two"))
    );
    assert!(
        matches!(&rows[0].values["number"][0], RdfTerm::Literal {datatype, ..} if datatype == xsd::DOUBLE.as_str())
    );
    assert!(
        matches!(&rows[0].values["reference"][0], RdfTerm::Iri {entity: Some(QueryEntityRef::Page {id}), ..} if id == "today")
    );
}

#[test]
fn result_descriptor_carries_column_identity_and_moment_companion() {
    let mut snapshot = snapshot();
    let block = &mut snapshot.pages[0].blocks[0];
    block.properties = bag([
        single(
            "builtin.task-deadline",
            PropertyValue::Date(LocalDate::new("2026-08-05").unwrap()),
        ),
        single(
            "builtin.task-deadline-time",
            PropertyValue::String("09:30".into()),
        ),
        single("builtin.task-status", PropertyValue::String("done".into())),
    ]);
    let index = GraphIndex::new(&snapshot).unwrap();
    let QueryResult::Built { rows, columns, .. } = index
        .execute_authored(built_request(built_plan(serde_json::json!([
            {"id": "마감 🗓", "source": {"kind": "property", "key": "builtin.task-deadline"}},
            {"id": "마감 🗓:time", "source": {"kind": "content"}}
        ]))))
        .unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(columns[0].id, "마감 🗓");
    let time_column = columns[0].time_column.as_ref().unwrap();
    assert_ne!(time_column, &columns[1].id);
    assert!(
        matches!(&rows[0].values[time_column][0], RdfTerm::Literal {value, ..} if value == "09:30")
    );
    // A moment carries its task's status, so a settled one reads as settled
    // whether or not the view shows a status column.
    let status_column = columns[0].status_column.as_ref().unwrap();
    assert_ne!(status_column, time_column);
    assert!(
        matches!(&rows[0].values[status_column][0], RdfTerm::Literal {value, ..} if value == "done")
    );
}

#[test]
fn repeated_entity_fields_do_not_multiply_the_row_or_value_budget() {
    let mut snapshot = snapshot();
    snapshot.pages[0].blocks[0].properties =
        bag(["user.left", "user.right"].map(|key| PropertyField {
            key: PropertyKey::new(key).unwrap(),
            value_type: PropertyType::String,
            cardinality: Cardinality::Set,
            values: (0..100)
                .map(|index| PropertyValue::String(index.to_string()))
                .collect(),
        }));
    let index = GraphIndex::new(&snapshot).unwrap();
    let mut request = built_request(built_plan(serde_json::json!([
        {"id": "left", "source": {"kind": "property", "key": "user.left"}},
        {"id": "right", "source": {"kind": "property", "key": "user.right"}}
    ])));
    let AuthoredQueryRequest::Built { budget, .. } = &mut request else {
        unreachable!()
    };
    budget.max_rows = 1;
    budget.max_values = 201; // One subject and 100 independently projected values per field.
    let QueryResult::Built { rows, .. } = index.execute_authored(request).unwrap() else {
        panic!("expected built result")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].values["left"].len(), 100);
    assert_eq!(rows[0].values["right"].len(), 100);
}

#[test]
fn built_result_projection_is_bounded_by_values_and_bytes() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    for budget in [
        QueryBudget {
            max_values: 1,
            ..QueryBudget::default()
        },
        QueryBudget {
            max_result_bytes: 64,
            ..QueryBudget::default()
        },
    ] {
        let mut request = built_request(built_plan(
            serde_json::json!([{ "id": "text", "source": {"kind": "content"} }]),
        ));
        let AuthoredQueryRequest::Built { budget: target, .. } = &mut request else {
            unreachable!()
        };
        *target = budget;
        assert!(matches!(
            index.execute_authored(request),
            Err(QueryError::ResultBudget)
        ));
    }
}

/// Legacy generated SPARQL remains part of this profile's compatibility
/// contract: a bound parameter standing in for a constant
/// object, negation as `NOT EXISTS`, alternatives as a disjunction of
/// `EXISTS`, optional columns, `GROUP_CONCAT` over a repeated relation, and
/// the subject as the one order a `LIMIT` cuts against. A change here breaks
/// every built query.
///
/// Alternatives are `EXISTS`, deliberately, and this test is where that is
/// nailed down: a `UNION` branch is evaluated before it joins, so a bound
/// parameter inside one is unbound and its whole branch silently answers
/// nothing. `EXISTS` is evaluated against the solution in hand, so both the
/// subject and every parameter reach it.
#[test]
fn sparql_accepts_the_shapes_the_query_builder_compiles() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    let mut query = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?item ?c0 (GROUP_CONCAT(DISTINCT ?c1; SEPARATOR=\"\\u001F\") AS ?c1_list)\n\
                (COUNT(DISTINCT ?c1) AS ?c2) WHERE {\n\
           ?item a neo:Block .\n\
           ?item prop:builtin.task-status ?p0 .\n\
           FILTER(\n\
             EXISTS { ?item neo:tag ?p1 }\n\
             || EXISTS { ?item prop:builtin.task-deadline ?v0 . FILTER(?v0 <= ?p2) }\n\
           )\n\
           FILTER NOT EXISTS { ?item prop:user.done ?v1 }\n\
           OPTIONAL { ?item neo:content ?c0 }\n\
           OPTIONAL { ?item neo:tag ?t0 . ?t0 neo:name ?c1 }\n\
         }\n\
         GROUP BY ?item ?c0\n\
         ORDER BY ?item\n\
         LIMIT 50",
    );
    query.bindings.insert(
        "p0".into(),
        RdfTerm::Literal {
            value: "todo".into(),
            datatype: xsd::STRING.as_str().into(),
            language: None,
        },
    );
    query.bindings.insert(
        "p1".into(),
        RdfTerm::Iri {
            value: entity_iri(&GraphId::new("query graph").unwrap(), "tag", "project")
                .unwrap()
                .as_str()
                .to_owned(),
            entity: None,
        },
    );
    query.bindings.insert(
        "p2".into(),
        RdfTerm::Literal {
            value: "2026-12-31".into(),
            datatype: xsd::DATE.as_str().into(),
            language: None,
        },
    );
    let QueryResult::Select {
        variables, rows, ..
    } = index.execute(query).unwrap()
    else {
        panic!("expected SELECT")
    };
    assert_eq!(variables, ["item", "c0", "c1_list", "c2"]);
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0].get("c0"),
        Some(RdfTerm::Literal { value, .. }) if value == "Ship the Query Engine"
    ));
    assert!(matches!(
        rows[0].get("c1_list"),
        Some(RdfTerm::Literal { value, .. }) if value == "Project"
    ));

    // The separator a list column joins on has to survive the parser and
    // reach the cell intact, because the renderer splits on it.
    let joined = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         PREFIX prop: <urn:neoseq:property:>\n\
         SELECT ?item (GROUP_CONCAT(DISTINCT ?c0; SEPARATOR=\"\\u001F\") AS ?c0_list) WHERE {\n\
           ?item a neo:Page .\n\
           OPTIONAL { ?item prop:user.alias ?c0 }\n\
         } GROUP BY ?item",
    );
    let QueryResult::Select { rows, .. } = index.execute(joined).unwrap() else {
        panic!("expected SELECT")
    };
    let Some(RdfTerm::Literal { value, .. }) = rows[0].get("c0_list") else {
        panic!("expected a joined literal")
    };
    assert_eq!(value.split('\u{1f}').count(), 2);

    // The reason alternatives are not `UNION`: the same question asked that
    // way answers nothing, because `?p0` never reaches the branch.
    let mut unioned = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         SELECT ?item WHERE {\n\
           ?item a neo:Block .\n\
           { ?item a neo:Block . ?item neo:content ?v0 .\n\
             FILTER(neo:matchesText(?v0, ?p0)) }\n\
         }",
    );
    let mut existing = request(
        "PREFIX neo: <urn:neoseq:vocab:v1:>\n\
         SELECT ?item WHERE {\n\
           ?item a neo:Block .\n\
           FILTER(EXISTS { ?item neo:content ?v0 . FILTER(neo:matchesText(?v0, ?p0)) })\n\
         }",
    );
    let needle = RdfTerm::Literal {
        value: "query".into(),
        datatype: xsd::STRING.as_str().into(),
        language: None,
    };
    unioned.bindings.insert("p0".into(), needle.clone());
    existing.bindings.insert("p0".into(), needle);
    let QueryResult::Select { rows: none, .. } = index.execute(unioned).unwrap() else {
        panic!("expected SELECT")
    };
    let QueryResult::Select { rows: found, .. } = index.execute(existing).unwrap() else {
        panic!("expected SELECT")
    };
    assert!(none.is_empty());
    assert_eq!(found.len(), 1);
}

#[test]
fn sparql_rejects_non_local_or_graph_producing_forms() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    for source in [
        "CONSTRUCT WHERE { ?s ?p ?o }",
        "SELECT * FROM <urn:other> WHERE { ?s ?p ?o }",
        "SELECT * WHERE { SERVICE <https://example.com> { ?s ?p ?o } }",
        "SELECT * WHERE { GRAPH ?g { ?s ?p ?o } }",
    ] {
        assert!(matches!(
            index.execute(request(source)),
            Err(QueryError::Disallowed(_))
        ));
    }
}

#[test]
fn rebuild_matches_incremental_refresh() {
    let mut source = snapshot();
    let mut incremental = GraphIndex::new(&source).unwrap();
    source.pages[0].blocks[0].markdown = "Done".into();
    assert!(incremental.refresh(&source).unwrap());
    let rebuilt = GraphIndex::new(&source).unwrap();
    assert_eq!(incremental.semantic_triples(), rebuilt.semantic_triples());
    assert_eq!(incremental.frontier(), rebuilt.frontier());
}

#[test]
fn differential_incremental_and_rebuilt_results_match() {
    let mut source = snapshot();
    let mut incremental = GraphIndex::new(&source).unwrap();
    source.pages[0].blocks[0]
        .properties
        .insert(single(
            "builtin.task-status",
            PropertyValue::String("done".into()),
        ))
        .unwrap();
    incremental.refresh(&source).unwrap();
    let rebuilt = GraphIndex::new(&source).unwrap();
    let query = request(
        "PREFIX prop: <urn:neoseq:property:> SELECT ?task ?status WHERE { ?task prop:builtin.task-status ?status } ORDER BY ?task",
    );
    let QueryResult::Select {
        variables: incremental_variables,
        rows: incremental_rows,
        frontier: incremental_frontier,
        ..
    } = incremental.execute(query.clone()).unwrap()
    else {
        panic!("expected SELECT")
    };
    let QueryResult::Select {
        variables: rebuilt_variables,
        rows: rebuilt_rows,
        frontier: rebuilt_frontier,
        ..
    } = rebuilt.execute(query).unwrap()
    else {
        panic!("expected SELECT")
    };
    assert_eq!(incremental_variables, rebuilt_variables);
    assert_eq!(incremental_rows, rebuilt_rows);
    assert_eq!(incremental_frontier, rebuilt_frontier);
}

#[test]
fn page_and_tag_delta_matches_rebuild_and_retracts_removed_entities() {
    let mut source = snapshot();
    let mut incremental = GraphIndex::new(&source).unwrap();
    source.pages[0].blocks[0].markdown = "Delta text".into();
    source.tags[0].name = "Renamed".into();
    let frontier = snapshot_fingerprint(&source).unwrap();
    assert!(
        incremental
            .apply_delta(IndexDelta::new(
                frontier,
                [
                    IndexChange::Upsert(IndexUnit::Page(source.pages[0].clone())),
                    IndexChange::Upsert(IndexUnit::Tag(source.tags[0].clone())),
                ],
            ))
            .unwrap()
    );
    let rebuilt = GraphIndex::new(&source).unwrap();
    assert_eq!(incremental.semantic_triples(), rebuilt.semantic_triples());
    assert_eq!(incremental.frontier(), rebuilt.frontier());
    assert!(matches!(
        incremental
            .execute(request(
                "PREFIX neo: <urn:neoseq:vocab:v1:> ASK { ?item neo:content ?content . FILTER(neo:matchesText(?content, \"delta text\")) }",
            ))
            .unwrap(),
        QueryResult::Ask { value: true, .. }
    ));

    let page_id = source.pages.remove(0).id;
    let tag_id = source.tags.remove(0).id;
    let frontier = snapshot_fingerprint(&source).unwrap();
    incremental
        .apply_delta(IndexDelta::new(
            frontier,
            [
                IndexChange::Remove(IndexUnitId::Page(page_id)),
                IndexChange::Remove(IndexUnitId::Tag(tag_id)),
            ],
        ))
        .unwrap();
    let rebuilt = GraphIndex::new(&source).unwrap();
    assert_eq!(incremental.semantic_triples(), rebuilt.semantic_triples());
    assert_eq!(incremental.frontier(), rebuilt.frontier());
    assert_eq!(incremental.triple_count(), 0);
}

#[test]
fn index_delta_has_one_canonical_change_per_publication_unit() {
    let source = snapshot();
    let page = source.pages[0].clone();
    let page_id = page.id.clone();
    let delta = IndexDelta::new(
        "frontier",
        [
            IndexChange::Upsert(IndexUnit::Page(page)),
            IndexChange::Remove(IndexUnitId::Page(page_id.clone())),
        ],
    );

    assert_eq!(delta.changes().count(), 1);
    assert!(matches!(
        delta.changes().next(),
        Some(IndexChange::Remove(IndexUnitId::Page(id))) if id == &page_id
    ));
}

#[test]
fn property_postings_track_page_replacements() {
    let mut source = snapshot();
    let mut index = GraphIndex::new(&source).unwrap();
    let block = entity_iri(&source.graph_id, "block", "todo-1")
        .unwrap()
        .as_str()
        .to_owned();
    let predicate = format!("{PROPERTY_NS}builtin.task-status");
    let todo: Term = Literal::new_simple_literal("todo").into();
    let done: Term = Literal::new_simple_literal("done").into();
    let id = index.text_index.id(&block).unwrap();
    assert!(index.property_index.exact(&predicate, &todo).contains(id));
    assert!(!index.property_index.exact(&predicate, &done).contains(id));

    source.pages[0].blocks[0]
        .properties
        .insert(single(
            "builtin.task-status",
            PropertyValue::String("done".into()),
        ))
        .unwrap();
    index
        .apply_delta(IndexDelta::new(
            snapshot_fingerprint(&source).unwrap(),
            [IndexChange::Upsert(IndexUnit::Page(
                source.pages[0].clone(),
            ))],
        ))
        .unwrap();

    let id = index.text_index.id(&block).unwrap();
    assert!(!index.property_index.exact(&predicate, &todo).contains(id));
    assert!(index.property_index.exact(&predicate, &done).contains(id));
}

#[test]
fn budget_limits_fail_before_returning_partial_rows() {
    let index = GraphIndex::new(&snapshot()).unwrap();

    let mut source = request("ASK {}");
    source.budget.max_source_bytes = 1;
    assert!(matches!(
        index.execute(source),
        Err(QueryError::SourceBudget)
    ));

    let mut raised_source = request(&" ".repeat(QueryBudget::default().max_source_bytes + 1));
    raised_source.budget.max_source_bytes = usize::MAX;
    assert!(matches!(
        index.execute(raised_source),
        Err(QueryError::SourceBudget)
    ));

    let mut bindings = request("ASK {}");
    bindings.budget.max_bindings = 0;
    bindings.bindings.insert(
        "value".into(),
        RdfTerm::Literal {
            value: "x".into(),
            datatype: xsd::STRING.as_str().into(),
            language: None,
        },
    );
    assert!(matches!(
        index.execute(bindings),
        Err(QueryError::BindingBudget)
    ));

    let mut algebra = request("ASK { ?s ?p ?o }");
    algebra.budget.max_algebra_operators = 0;
    assert!(matches!(
        index.execute(algebra),
        Err(QueryError::AlgebraBudget)
    ));

    let logical = LogicalQuery::ask(crate::logical::bgp([crate::logical::triple(
        Variable::new("s").unwrap(),
        Variable::new("p").unwrap(),
        Variable::new("o").unwrap(),
    )]));
    let mut logical = LogicalQueryRequest::new(logical);
    logical.budget.max_algebra_operators = 1;
    assert!(matches!(
        index.execute_logical(logical),
        Err(QueryError::AlgebraBudget)
    ));

    let mut rows = request("SELECT ?s ?p ?o WHERE { ?s ?p ?o }");
    rows.budget.max_rows = 1;
    assert!(matches!(index.execute(rows), Err(QueryError::RowBudget)));
}

fn catalog(index: &GraphIndex) -> (Vec<CatalogProperty>, Vec<SubjectVocabulary>) {
    let QueryResult::Catalog {
        properties,
        vocabulary,
        ..
    } = index
        .execute_authored(AuthoredQueryRequest::Catalog)
        .unwrap()
    else {
        panic!("expected a catalog")
    };
    (properties, vocabulary)
}

fn stored(properties: &[CatalogProperty], key: &str) -> Vec<(StoredType, usize)> {
    properties
        .iter()
        .find(|property| property.key == key)
        .map(|property| {
            property
                .types
                .iter()
                .map(|count| (count.value_type, count.count))
                .collect()
        })
        .unwrap_or_default()
}

/// The catalog describes every stored key, typed by its values, and follows
/// incremental deltas the way the postings it lives beside do.
#[test]
fn catalog_lists_every_stored_key_with_its_types_and_follows_deltas() {
    let mut source = snapshot();
    let mut index = GraphIndex::new(&source).unwrap();
    let (properties, vocabulary) = catalog(&index);
    assert_eq!(stored(&properties, "user.count"), [(StoredType::Number, 1)]);
    assert_eq!(stored(&properties, "user.alias"), [(StoredType::String, 2)]);
    assert_eq!(stored(&properties, "user.link"), [(StoredType::Page, 1)]);
    // A present, empty field is a key without a type.
    assert!(
        properties
            .iter()
            .any(|property| property.key == "user.empty")
    );
    assert!(stored(&properties, "user.empty").is_empty());
    // A tag default is not a value any entity has, so no condition reads it.
    assert!(
        !properties
            .iter()
            .any(|property| property.key == "builtin.task-priority")
    );

    let block = vocabulary
        .iter()
        .find(|subject| subject.subject == PlanSubject::Block)
        .unwrap();
    let count = block
        .fields
        .iter()
        .find(|field| {
            field.field
                == PlanField::Property {
                    key: "user.count".into(),
                }
        })
        .unwrap();
    assert_eq!(count.semantics.value, plan::ValueKind::Number);
    assert_eq!(count.semantics.typing, plan::FieldTyping::Stored);
    assert!(count.semantics.operators.contains(&PlanOperator::Lt));
    assert!(!count.semantics.operators.contains(&PlanOperator::Contains));
    // Every registry scalar is offered even before the graph stores one.
    assert!(block.fields.iter().any(|field| field.field
        == PlanField::Property {
            key: "builtin.task-repeat".into()
        }));
    assert!(!block.fields.iter().any(|field| field.field
        == PlanField::Property {
            key: "builtin.query".into()
        }));

    // Mixed types resolve to the type most values carry, not the first seen.
    for (index, value) in ["a", "b"].into_iter().enumerate() {
        let mut extra = source.pages[0].blocks[0].clone();
        extra.id = BlockId::new(format!("extra-{index}")).unwrap();
        extra.properties = bag([single("user.count", PropertyValue::String(value.into()))]);
        source.pages[0].blocks.push(extra);
    }
    index
        .apply_delta(IndexDelta::new(
            snapshot_fingerprint(&source).unwrap(),
            [IndexChange::Upsert(IndexUnit::Page(
                source.pages[0].clone(),
            ))],
        ))
        .unwrap();
    let (properties, vocabulary) = catalog(&index);
    assert_eq!(
        stored(&properties, "user.count"),
        [(StoredType::String, 2), (StoredType::Number, 1)]
    );
    let count = vocabulary[0]
        .fields
        .iter()
        .find(|field| {
            field.field
                == PlanField::Property {
                    key: "user.count".into(),
                }
        })
        .unwrap();
    assert_eq!(count.semantics.value, plan::ValueKind::Text);

    let page_id = source.pages.remove(0).id;
    index
        .apply_delta(IndexDelta::new(
            snapshot_fingerprint(&source).unwrap(),
            [IndexChange::Remove(IndexUnitId::Page(page_id))],
        ))
        .unwrap();
    let (properties, _) = catalog(&index);
    assert!(stored(&properties, "user.count").is_empty());
    assert!(
        !properties
            .iter()
            .any(|property| property.key == "user.empty")
    );
}

/// A built column says how its values are typed and ordered, decided by the
/// same semantics the builder offers, so a client never infers a type.
#[test]
fn built_columns_carry_the_semantics_of_their_source() {
    let index = GraphIndex::new(&snapshot()).unwrap();
    let mut plan = built_plan(serde_json::json!([
        {"id": "text", "source": {"kind": "content"}},
        {"id": "deadline", "source": {"kind": "property", "key": "builtin.task-deadline"}}
    ]));
    plan.subject = PlanSubject::Block;
    let QueryResult::Built { columns, .. } = index.execute_authored(built_request(plan)).unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(columns[0].semantics.order.kind, plan::OrderKind::Text);
    assert_eq!(
        columns[0].semantics.editable,
        Some(plan::EditTarget::Content)
    );
    assert_eq!(columns[1].semantics.order.kind, plan::OrderKind::Date);
    assert!(columns[1].time_column.is_some());

    let page = page_plan(
        serde_json::json!([{"id": "count", "source": {"kind": "property", "key": "user.count"}}]),
        serde_json::json!([]),
    );
    let QueryResult::Built { columns, .. } = index.execute_authored(built_request(page)).unwrap()
    else {
        panic!("expected built result")
    };
    assert_eq!(columns[0].semantics.order.kind, plan::OrderKind::Number);
    // Only a block's own fields are result cells a reader edits.
    assert_eq!(columns[0].semantics.editable, None);
}

/// A list orders by any condition field, read from the same index revision as
/// the rows. `ancestor` is the page or tag above the block, as a condition on
/// it compares, and content is the projected text rather than raw Markdown.
#[test]
fn order_fields_project_condition_fields_beside_the_columns() {
    let mut source = snapshot();
    let mut child = source.pages[0].blocks[0].clone();
    child.id = BlockId::new("child").unwrap();
    child.properties = bag([
        single(
            "builtin.task-deadline",
            PropertyValue::Date(LocalDate::new("2026-08-07").unwrap()),
        ),
        single(
            "builtin.task-deadline-time",
            PropertyValue::String("08:00".into()),
        ),
    ]);
    source.pages[0].blocks[0].children.push(child);
    let mut tagged = child_of_tag();
    tagged.id = BlockId::new("tag-note").unwrap();
    source.tags[0].blocks.push(tagged);
    let index = GraphIndex::new(&source).unwrap();

    let mut request = built_request(built_plan(
        serde_json::json!([{"id": "text", "source": {"kind": "content"}}]),
    ));
    let AuthoredQueryRequest::Built { order_fields, .. } = &mut request else {
        unreachable!()
    };
    *order_fields = Some(vec![
        PlanField::Ancestor,
        PlanField::Property {
            key: "builtin.task-deadline".into(),
        },
        PlanField::Content,
    ]);
    let QueryResult::Built { fields, rows, .. } = index.execute_authored(request).unwrap() else {
        panic!("expected built result")
    };
    let fields = fields.unwrap();
    assert_eq!(
        fields
            .iter()
            .map(|field| field.id.as_str())
            .collect::<Vec<_>>(),
        ["ancestor", "property:builtin.task-deadline", "content"]
    );
    let deadline = &fields[1];
    assert_eq!(deadline.semantics.order.kind, plan::OrderKind::Date);
    let time_field = deadline.time_field.as_deref().unwrap();

    let row = |id: &str| {
        rows.iter()
            .find(|row| matches!(&row.subject, QueryEntityRef::Block { id: block, .. } if block == id))
            .unwrap()
            .fields
            .as_ref()
            .unwrap()
    };
    let document = |terms: &[RdfTerm]| match terms {
        [
            RdfTerm::Iri {
                entity: Some(entity),
                ..
            },
        ] => entity.clone(),
        other => panic!("expected one document, got {other:?}"),
    };
    assert_eq!(
        document(&row("child")["ancestor"]),
        QueryEntityRef::Page { id: "today".into() }
    );
    assert_eq!(
        document(&row("tag-note")["ancestor"]),
        QueryEntityRef::Tag {
            id: "project".into()
        }
    );
    assert!(
        matches!(&row("child")[time_field][..], [RdfTerm::Literal { value, .. }] if value == "08:00")
    );
    assert!(
        matches!(&row("todo-1")["content"][..], [RdfTerm::Literal { value, .. }] if value == "Ship the Query Engine")
    );
}

fn child_of_tag() -> BlockSnapshot {
    BlockSnapshot {
        id: BlockId::new("tag-note").unwrap(),
        markdown: "Notes about this tag".into(),
        content: vec![domain::InlineContent::Markdown {
            value: "Notes about this tag".into(),
        }],
        page_references: vec![],
        properties: PropertyBag::new(),
        tags: vec![],
        children: vec![],
    }
}

/// The IDs of the subjects one condition selects, in subject order.
fn selected(index: &GraphIndex, subject: PlanSubject, condition: serde_json::Value) -> Vec<String> {
    let mut condition = condition;
    condition["id"] = "c".into();
    condition["kind"] = "condition".into();
    let mut plan =
        built_plan(serde_json::json!([{"id": "subject", "source": {"kind": "subject"}}]));
    plan.subject = subject;
    plan.where_clause = serde_json::from_value(serde_json::json!({
        "id": "root", "kind": "group", "match": "all", "children": [condition]
    }))
    .unwrap();
    let QueryResult::Built { rows, .. } = index.execute_authored(built_request(plan)).unwrap()
    else {
        panic!("expected built result")
    };
    rows.into_iter()
        .map(|row| match row.subject {
            QueryEntityRef::Page { id } | QueryEntityRef::Tag { id } => id,
            QueryEntityRef::Block { id, .. } => id,
        })
        .collect()
}

/// "Contains", "starts with", and "ends with" analyze a property's text the
/// way they analyze a block's own text: case and punctuation between words
/// never decide a match on one field and not on another.
#[test]
fn text_operators_analyze_properties_and_content_alike() {
    let text = "Draft: (Ship) the C# engine.";
    let mut graph = snapshot();
    let block = &mut graph.pages[0].blocks[0];
    block.markdown = text.into();
    block.content = vec![domain::InlineContent::Markdown { value: text.into() }];
    block.properties = bag([single("user.note", PropertyValue::String(text.into()))]);
    let index = GraphIndex::new(&graph).unwrap();
    for (op, needle, matches) in [
        ("contains", "SHIP the", true),
        ("contains", "draft ship", true),
        ("contains", "c#", true),
        ("contains", "C++", false),
        ("contains", "(", true),
        ("contains", "!", false),
        ("starts_with", "draft ship", true),
        ("starts_with", "DRAFT:", true),
        ("starts_with", "ship", false),
        ("ends_with", "Engine", true),
        ("ends_with", "c# engine", true),
        ("ends_with", ".", true),
        ("ends_with", "draft", false),
    ] {
        let expected: &[&str] = if matches { &["todo-1"] } else { &[] };
        for field in [
            serde_json::json!({"kind": "content"}),
            serde_json::json!({"kind": "property", "key": "user.note"}),
        ] {
            assert_eq!(
                selected(
                    &index,
                    PlanSubject::Block,
                    serde_json::json!({"field": field, "op": op, "value": {"type": "text", "value": needle}}),
                ),
                expected,
                "{op} {needle:?} on {field}"
            );
        }
    }
}

/// Raw SPARQL reaches the same analyzer through the versioned text functions,
/// on any stored text but nothing else.
#[test]
fn text_functions_accept_property_values_but_not_other_objects() {
    let mut graph = snapshot();
    graph.pages[0].blocks[0].properties = bag([single(
        "user.note",
        PropertyValue::String("Ship, today!".into()),
    )]);
    let index = GraphIndex::new(&graph).unwrap();
    for (function, needle, expected) in [
        ("matchesText", "SHIP today", true),
        ("startsWithText", "ship", true),
        ("endsWithText", "today", true),
        ("endsWithText", "ship", false),
    ] {
        let QueryResult::Ask { value, .. } = index
            .execute(request(&format!(
                "PREFIX neo: <{NEO_NS}> PREFIX prop: <{PROPERTY_NS}> \
                 ASK {{ ?block prop:user.note ?note . FILTER(neo:{function}(?note, \"{needle}\")) }}"
            )))
            .unwrap()
        else {
            panic!("expected ASK")
        };
        assert_eq!(value, expected, "{function} {needle:?}");
    }
    assert!(matches!(
        index.execute(request(&format!(
            "PREFIX neo: <{NEO_NS}> ASK {{ ?block neo:owner ?owner . FILTER(neo:startsWithText(?owner, \"x\")) }}"
        ))),
        Err(QueryError::Disallowed(_))
    ));
}

/// A key only a tag default stores is a value no entity has, so the builder
/// offers it for no subject until an entity stores it.
#[test]
fn catalog_offers_no_key_that_only_a_tag_default_stores() {
    let mut source = snapshot();
    source.tags[0].defaults = bag([single("user.genre", PropertyValue::String("essay".into()))]);
    let offered = |index: &GraphIndex| {
        let (properties, vocabulary) = catalog(index);
        let field = PlanField::Property {
            key: "user.genre".into(),
        };
        (
            properties
                .iter()
                .any(|property| property.key == "user.genre"),
            vocabulary
                .iter()
                .filter(|subject| subject.fields.iter().any(|item| item.field == field))
                .map(|subject| subject.subject)
                .collect::<Vec<_>>(),
        )
    };
    let mut index = GraphIndex::new(&source).unwrap();
    assert_eq!(offered(&index), (false, vec![]));
    assert!(
        selected(
            &index,
            PlanSubject::Block,
            serde_json::json!({"field": {"kind": "property", "key": "user.genre"}, "op": "is_set"}),
        )
        .is_empty()
    );

    source.pages[0].blocks[0].properties =
        bag([single("user.genre", PropertyValue::String("essay".into()))]);
    index
        .apply_delta(IndexDelta::new(
            snapshot_fingerprint(&source).unwrap(),
            [IndexChange::Upsert(IndexUnit::Page(
                source.pages[0].clone(),
            ))],
        ))
        .unwrap();
    assert_eq!(
        offered(&index),
        (
            true,
            vec![PlanSubject::Block, PlanSubject::Page, PlanSubject::Tag]
        )
    );
}

/// The page field names the page or tag that owns a block, the same document
/// `ancestor` reaches last, so a tag picked there finds the blocks on it.
#[test]
fn page_field_names_the_page_or_tag_that_owns_a_block() {
    let mut source = snapshot();
    source.tags[0].blocks.push(child_of_tag());
    let index = GraphIndex::new(&source).unwrap();
    let page = |op: &str, value: Option<&str>| {
        let mut condition = serde_json::json!({"field": {"kind": "page"}, "op": op});
        if let Some(value) = value {
            condition["value"] = serde_json::json!({"type": "page", "value": value});
        }
        selected(&index, PlanSubject::Block, condition)
    };
    assert_eq!(page("equals", Some("project")), ["tag-note"]);
    assert_eq!(page("equals", Some("today")), ["todo-1"]);
    assert_eq!(page("not_equals", Some("today")), ["tag-note"]);
    assert!(page("is_empty", None).is_empty());
    assert_eq!(
        selected(
            &index,
            PlanSubject::Block,
            serde_json::json!({"field": {"kind": "ancestor"}, "op": "equals", "value": {"type": "page", "value": "project"}}),
        ),
        ["tag-note"]
    );

    let plan = built_plan(serde_json::json!([{"id": "page", "source": {"kind": "page"}}]));
    let QueryResult::Built { rows, .. } = index.execute_authored(built_request(plan)).unwrap()
    else {
        panic!("expected built result")
    };
    let owner = rows
        .iter()
        .find(|row| matches!(&row.subject, QueryEntityRef::Block { id, .. } if id == "tag-note"))
        .unwrap();
    assert!(matches!(
        &owner.values["page"][..],
        [RdfTerm::Iri { entity: Some(QueryEntityRef::Tag { id }), .. }] if id == "project"
    ));
}

/// "Is" on a graph-defined property compares each stored value as the type it
/// is stored with, so the condition matches the same entities whether its
/// operand was typed as a number, a date, or text. Text compares exactly, as
/// it does on a registry text property.
#[test]
fn graph_property_equality_ignores_the_type_the_operand_was_typed_as() {
    let mut source = snapshot();
    let template = source.pages[0].clone();
    let page = |id: &str, value: PropertyValue| {
        let mut page = template.clone();
        page.id = PageId::new(id).unwrap();
        page.tags.clear();
        page.blocks.clear();
        page.properties = bag([single("user.size", value)]);
        page
    };
    source.pages.extend([
        page("number", PropertyValue::Number(3.0)),
        page("text", PropertyValue::String("3".into())),
        page("other", PropertyValue::String("4".into())),
        page("word", PropertyValue::String("Large".into())),
        page(
            "date",
            PropertyValue::Date(LocalDate::new("2026-08-18").unwrap()),
        ),
        page("date-text", PropertyValue::String("2026-08-18".into())),
    ]);
    let index = GraphIndex::new(&source).unwrap();
    let size = |op: &str, value: serde_json::Value| {
        selected(
            &index,
            PlanSubject::Page,
            serde_json::json!({"field": {"kind": "property", "key": "user.size"}, "op": op, "value": value}),
        )
    };
    let three = ["number", "text"];
    assert_eq!(
        size("equals", serde_json::json!({"type": "number", "value": 3})),
        three
    );
    assert_eq!(
        size("equals", serde_json::json!({"type": "text", "value": "3"})),
        three
    );
    assert_eq!(
        size(
            "equals",
            serde_json::json!({"type": "text", "value": "3.0"})
        ),
        ["number"]
    );
    assert_eq!(
        size(
            "any_of",
            serde_json::json!({"type": "list", "values": ["3"]})
        ),
        three
    );
    assert_eq!(
        size(
            "not_equals",
            serde_json::json!({"type": "number", "value": 3})
        ),
        ["date", "date-text", "other", "word"]
    );
    let day = ["date", "date-text"];
    assert_eq!(
        size(
            "equals",
            serde_json::json!({"type": "date", "value": "2026-08-18"})
        ),
        day
    );
    assert_eq!(
        size(
            "equals",
            serde_json::json!({"type": "text", "value": "2026-08-18"})
        ),
        day
    );
    assert_eq!(
        size(
            "equals",
            serde_json::json!({"type": "relative", "value": {"unit": "day", "offset": 0}})
        ),
        day
    );
    // Text is equal only as written, on a graph property as on a registry one.
    assert_eq!(
        size(
            "equals",
            serde_json::json!({"type": "text", "value": "Large"})
        ),
        ["word"]
    );
    assert!(
        size(
            "equals",
            serde_json::json!({"type": "text", "value": "large"})
        )
        .is_empty()
    );
    assert!(
        selected(
            &index,
            PlanSubject::Block,
            serde_json::json!({"field": {"kind": "property", "key": "builtin.task-status"}, "op": "equals", "value": {"type": "text", "value": "TODO"}}),
        )
        .is_empty()
    );
}
