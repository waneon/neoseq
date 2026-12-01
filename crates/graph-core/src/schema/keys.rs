//! Every Loro key the canonical document uses, grouped by the container that
//! holds it. Code outside `schema` names a stored key only through these.

/// Root containers.
pub(crate) mod root {
    pub(crate) const META: &str = "meta";
    pub(crate) const GRAPH_SETTINGS: &str = "graph_settings";
    /// The home of every document written since schema 9.
    pub(crate) const ENTITIES: &str = "entities";
    /// Schema-8 page home, read in place.
    pub(crate) const LEGACY_PAGES: &str = "pages";
    /// Schema-7 tag home, read in place. Its records keep the legacy tag layout.
    pub(crate) const LEGACY_TAGS: &str = "tags";
    /// Every document home, in lookup order.
    pub(crate) const HOMES: [&str; 3] = [ENTITIES, LEGACY_PAGES, LEGACY_TAGS];
}

/// The `meta` map.
pub(crate) mod meta {
    pub(crate) const GRAPH_ID: &str = "graph_id";
    pub(crate) const SCHEMA_VERSION: &str = "schema_version";
    /// Schema-6 bookkeeping the archive migration removes.
    pub(crate) const LEGACY_MINIMUM_WRITER_SCHEMA: &str = "minimum_writer_schema";
    pub(crate) const LEGACY_APPLIED_MIGRATIONS: &str = "applied_migrations";
}

/// One document record in a home map.
pub(crate) mod record {
    /// Kind register: [`KIND_PAGE`] or [`KIND_TAG`].
    pub(crate) const KIND: &str = "kind";
    pub(crate) const KIND_PAGE: &str = "page";
    pub(crate) const KIND_TAG: &str = "tag";
    /// Name register (schema 9; schema-7 tags already stored theirs so).
    pub(crate) const NAME: &str = "name";
    /// The page node of a page-layout record. A legacy tag has none: its node
    /// fields live on the record itself.
    pub(crate) const ROOT: &str = "root";
    pub(crate) const OUTLINE: &str = "outline";
    pub(crate) const DEFAULTS: &str = "defaults";
}

/// A node: a page root or an outline block's metadata.
pub(crate) mod node {
    pub(crate) const CONTENT: &str = "content";
    pub(crate) const PROPERTIES: &str = "properties";
    pub(crate) const TAG_REFS: &str = "tag_refs";
}

/// Inline page references inside node content text.
pub(crate) mod inline {
    /// Text mark whose value is the referenced page ID.
    pub(crate) const PAGE_REFERENCE_MARK: &str = "neoseq.page-reference";
    /// The one character a page reference mark covers.
    pub(crate) const PAGE_REFERENCE_ATOM: char = '\u{fffc}';
}

/// One property field: a regular child-container generation selected by the
/// containing bag's LWW register.
pub(crate) mod field {
    pub(crate) const SHAPE: &str = "shape";
    pub(crate) const SINGLE: &str = "single";
    pub(crate) const SET: &str = "set";
    pub(crate) const DOCUMENT: &str = "document";
}

/// A stored query document and its views.
pub(crate) mod query_doc {
    pub(crate) const SCHEMA: &str = "schema";
    pub(crate) const VERSION: &str = "version";
    pub(crate) const DEFAULT_VIEW_ID: &str = "default_view_id";
    pub(crate) const VIEWS: &str = "views";

    pub(crate) const VIEW_DELETED: &str = "deleted";
    pub(crate) const VIEW_NAME: &str = "name";
    pub(crate) const VIEW_KIND: &str = "kind";
    pub(crate) const VIEW_KIND_TABLE: &str = "table";
    pub(crate) const VIEW_KIND_LIST: &str = "list";
    pub(crate) const VIEW_POSITION: &str = "position";
    pub(crate) const VIEW_COLUMNS: &str = "columns";
    pub(crate) const VIEW_OPTIONS: &str = "options";
    pub(crate) const VIEW_DEFINITION: &str = "definition";

    pub(crate) const LANGUAGE: &str = "language";
    pub(crate) const SOURCE: &str = "source";
    /// Atomic authority register for one query definition.
    pub(crate) const PLAN_STATE: &str = "plan_state";
    /// Legacy plan pair, read only when [`PLAN_STATE`] is absent.
    pub(crate) const LEGACY_PLAN_VERSION: &str = "plan_version";
    pub(crate) const LEGACY_PLAN: &str = "plan";
}

/// The `graph_settings` map and its default-query entries.
pub(crate) mod settings {
    pub(crate) const SCHEMA_VERSION: &str = "schema_version";
    pub(crate) const DEFAULT_QUERIES: &str = "default_queries";
    pub(crate) const ENTRY_TITLE: &str = "title";
    pub(crate) const ENTRY_POSITION: &str = "position";
    pub(crate) const ENTRY_DELETED: &str = "deleted";
    pub(crate) const ENTRY_DOCUMENT: &str = "document";
}

/// Core-managed property keys.
pub(crate) mod builtin {
    pub(crate) const PAGE_KIND: &str = "builtin.page-kind";
    pub(crate) const PAGE_KIND_REGULAR: &str = "regular";
    pub(crate) const PAGE_KIND_JOURNAL: &str = "journal";
    pub(crate) const JOURNAL_DATE: &str = "builtin.journal-date";
    pub(crate) const CREATED_AT: &str = "builtin.created-at";
    pub(crate) const UPDATED_AT: &str = "builtin.updated-at";
    pub(crate) const DELETED_AT: &str = "builtin.deleted-at";
}
