# Core and Domain Architecture

## Scope

The Rust core is the only authority for graph behavior. It accepts intent as
commands and exposes snapshots/events suitable for presentation. It is compiled
as a native library for Tauri and as WebAssembly for browsers.

## Layers

```text
UI / platform bindings
        |
application services: GraphRuntime, JournalService, QueryService
        |
domain: entities, values, commands, invariants
        |
ports: GraphRepository, SyncTransport, Clock, EventSink
        |
Loro and platform adapters
```

The domain layer is pure Rust and does not import Loro, Tokio, Tauri,
`wasm-bindgen`, SQL, or browser types. `graph-core` translates domain commands
into Loro operations and Loro changes back into domain DTOs.

## graph-core Structure

`graph-core` separates four concerns that each read the Loro document, and
keeps every decision about stored data in one place:

- `schema` is the only code that names Loro keys or container types. It opens,
  forks and creates documents with one configuration sequence, models a page or
  tag record (its layout and its kind), classifies event paths, and holds one
  codec per stored shape: property fields, query documents and default queries.
  A codec reports how stored data departs from the contract instead of deciding
  what to do about it.
- `validate` applies the codecs strictly: any reported issue rejects the
  document. A server room runs it on what an update changed; a client runs it on
  the whole candidate document. Both run the same rules.
- `project` applies the same codecs leniently: an issue quarantines the unit it
  belongs to, and what merges of valid writes produce becomes a `GraphConflict`.
- `command` plans each command against a read-only view, lowers it by command
  family into the owned transition IR, and applies the IR on the live document.
  Planning cannot write; applying is the only place a command writes.
- `policy` answers the questions all of the above share: the canonical form of
  a name and the one name index, what counts as deleted and as a journal, and
  resource limits.
- `history` owns local undo and redo, `changes` tracks what a command or import
  changed and publishes it, and `core` orchestrates execution, import and
  export. `server_graph` is the minimal room document for synchronization.
- `runtime` owns how one open replica keeps its document, storage and
  subscribers in step: recovery, the pending write, the event ring, checkpoint
  policy, outbox frames, remote import order and Base replacement. It performs
  no I/O; see [Graph Runtime](#graph-runtime).

One admission rule decides which record a command may target. Commands about a
page require a page and commands about a tag require a tag. Outline owners,
references and kind changes address a document identity of either kind, so
offline edits keep working across a conversion.

## Domain Vocabulary

- `GraphId`, `PageId`, and `BlockId` are opaque stable IDs.
- `LocalDate` is an ISO calendar date without a timezone. The caller resolves
  “today” using the user's configured IANA timezone before invoking the journal
  command.
- `PropertyKey` has exactly two levels: `builtin.<name>` or `user.<name>`. Names
  use lowercase ASCII kebab-case and the complete key is limited to 128 bytes.
- `PropertyField` pairs a key and stable atomic or document shape with its
  values. A present atomic field may be empty; see [Property fields](properties.md).
- Atomic `PropertyValue` variants are finite number, string, page reference,
  checkbox/boolean, or local date. A document value is a schema/version-tagged
  immutable snapshot backed by finer-grained CRDT containers.
- `PageId` and `TagId` are command/projection aliases for one graph-scoped
  document identity. A page reference may target either kind; classification
  remains a separate edge stored outside property bags.
- `OutlineOwner` identifies the page or tag whose movable block tree contains a
  block. Block IDs are always interpreted together with this owner.
- `DefaultQueryId` identifies a graph-owned standing query. `QueryOwner`
  distinguishes these settings documents from page, block, and tag query
  properties without making graph settings a synthetic property owner.

Dangling page references are valid so offline merge and soft deletion do not
cause data loss. Presentation resolves them to a deleted/missing-page
placeholder.

The property registry is a separately versioned domain contract; registry v9 is
the checked-in current contract. Each built-in key maps to `shape`, optional
semantic `ordering`, and `placements`. Shape composes cardinality with an atomic value type or a
schema/version-tagged document and, for strings, any/suggested/closed choices. Placements map page, block, tag
metadata, and tag default targets directly to `user` or `core` access. Their
absence means the property is invalid there; therefore no separate valid-target,
write-policy, or defaultability fields exist.
Unknown `user.*` keys accept any supported type on pages and blocks and retain
the command-selected single or repeated cardinality. Unknown `builtin.*` keys
remain readable on every property target for forward compatibility but generic
commands cannot write them. Structural fields cannot be represented as property
keys. ID, property-key, and date deserialization passes through the same
validation as direct construction.

## Command Model

Commands describe user intent rather than storage mutations. Representative
commands are:

- ensure, rename a regular page, and soft-delete a page;
- ensure a journal page for a local date;
- insert, split, and edit a block in a page or tag outline, and indent, outdent,
  move, or delete one or more owner-local block subtrees;
- ensure, set, clear, or remove typed fields and mutate repeated members through
  the same owner-based command family;
- edit structured properties through schema-owned semantic commands, including
  query source splices and stable-ID saved-view mutations;
- create, batch-import, rename, reorder, and tombstone graph default queries;
- apply query/task convenience commands through properties and tag/page/journal
  commands through their explicit structural entities, with tag deletion
  detaching its membership from every page and block;
- undo/redo the local actor's latest command group; a journal day a view
  ensured is not an edit and never enters history.

Generic property commands can mutate only registry-declared user-writable
targets. Page kind, journal identity, lifecycle timestamps, and tombstones are
core-managed and can change only through their owning page, journal, tag, and
touch command paths. Presentation filtering is not an authority boundary.
`SetProperties` applies a bounded set of distinct single-valued property changes
to one owner as one command. It is the atomic boundary for one domain value that
projects through multiple stored facts, such as a task date and optional clock.

Each command carries a client-generated idempotency key and expected graph
handle. The runtime rejects malformed IDs, invalid values, cycles, references to
a different graph, and resource-limit violations before mutation. It does not
reject valid commands merely because the network is unavailable.

A command is one user intent and one local history item. Structural commands
accept a non-empty list of block IDs for both single-block and multi-block
actions. Before mutation, the core removes duplicates and descendants already
carried by a selected ancestor, orders the remaining roots from authoritative
outline state, and simulates the whole move, indent, or outdent plan. An outdent
first moves the root's following unselected siblings under it, after its own
children. A rejected
plan leaves no document change or undo item. The UI supplies targets and a move
destination, but never operation order or undo-group controls. The pure outline
model and these structural planners live together in `command/outline.rs`.

The runtime prepares a non-batch, non-history command once before opening its
transaction, reading the document only through a view that never creates a
container. Preparation lowers intent to an immutable `NormalizedTransition`
whose typed operations derive the semantic event, write footprint, timestamps,
history plan, and result shape. Mutation does not interpret `Command` again.
Structural planning and fragment resolution are transition inputs fixed against
the accepted document revision. A batch prepares its complete sequence on an
isolated evolving candidate and commits one outer transaction; generated CRDT
IDs never escape as portable authority.

`split_block` is the Enter gesture's atomic boundary. A leading split creates
an empty sibling before the target and leaves the target `BlockId`, content,
properties, tags, and subtree unchanged. A middle split keeps identity and
metadata on the head and creates a new block for the tail without copying source
metadata. A trailing split creates an empty block after the target or as its first
child. The Core resolves semantic placement against authoritative tree state; all
text and tree operations belong to the command's single undo item.

`merge_block_backward` is the inverse boundary gesture for adjacent siblings.
The previous sibling keeps its identity and metadata, receives the source's
canonical inline content without an inserted separator, and adopts the source's
children after its own. The source identity and metadata are deleted. Validation,
mutation, and undo cover the complete text-and-tree change atomically.

Local commands keep the names of live pages and tags unique in one graph-scoped
namespace; a journal, a page whose kind is journal, is named by its date and
takes no part. Command checks and projected conflicts read the same name index.
Comparison trims and collapses whitespace and
applies Unicode lowercasing; commands preserve the submitted display form. A
remote update is first applied to a deep document fork, but a duplicate produced
by valid concurrent commands is preserved. Snapshot projection emits a typed
conflict containing the canonical name and every stable participant ID; rename
or delete resolves it through ordinary domain semantics.

Idempotency is scoped to an open runtime: a bounded result cache prevents
duplicate submission after a bridge timeout. After restart, the client
rehydrates canonical state instead of replaying an uncertain UI request.

Changing document kind is one undoable transition on the existing entity. It
preserves containers, block IDs, properties, references, and classification
attachments. Defaults stay stored while tag behavior is disabled. Old outline
owner aliases remain valid for in-flight edits; journals cannot be converted.

## Node and Property Semantics

Page/block content and tag membership are explicit node fields. Extensible
features use well-known properties rather than new persisted fields:

- `tag_refs: Set<TagId>` provides graph-scoped tagging outside properties;
- `builtin.query: Document<neoseq.query/v2>` defines an executable query and its
  shared saved result views;
- `builtin.task-status: String` represents states such as `todo`, `doing`, and `done`;
- `builtin.task-scheduled: Date`, `builtin.task-deadline: Date`, and `builtin.task-priority: String`
  drive task views and controls;
- Node `content`, `builtin.page-kind: String`, and `builtin.journal-date: Date` define page and
  journal presentation; `content` is block Markdown for non-root nodes.
- `builtin.created-at: String` and `builtin.updated-at: String` are initialized to
  the same command timestamp for every page, block, and tag. Direct mutation
  advances `updated-at`; block mutation also touches its owning page or tag, while
  descendant changes do not touch ancestor blocks. Page and tag deletion sets
  `builtin.deleted-at` and advances `updated-at`; restore clears `deleted-at` and
  advances `updated-at`. Tag deletion also touches every block and owning page
  whose membership it removes. `created-at` is immutable.

The versioned property-definition registry is the semantic authority for value
shape and placement access. `builtin.task-status` and `builtin.task-priority` use suggested open
choices; `builtin.page-kind` uses closed choices without key-specific validation
branches. Unknown namespaced keys remain valid with any supported atomic
`PropertyValue`; their namespace determines whether generic commands may write
them. The registry does not create a second state model: task and
query services read and write registered fields. Client presentation derives its
generic and hidden cases from placements, with sparse feature and metadata
renderer overrides. New identity or relationship semantics still require an
explicit architecture decision.

Entity IDs, tag membership, Loro tree parent/order, schema version, and
tombstones are the explicit structural fields outside property bags.

### Tag Defaults

`AddTag(node, tag)` is a single transaction:

1. add `tag.id` to the node's `tag_refs` CRDT set;
2. read the tag record's default property bag;
3. copy each complete field, including an empty value list, only when that key
   is absent on the node.

Only properties with a user-accessible `tag_default` placement may enter a
default bag. Task properties declare that placement; unknown user-defined keys
receive the same fallback. All other `builtin.*` keys and structural fields do
not. Defaults use the same field shape and cardinality contract as other bags.

This is materialization, not inheritance. Removing a tag does not remove copied
properties, values already visible to the tagging command are never overwritten,
and later changes to tag defaults affect only subsequent tag operations. A
truly concurrent write to the same property follows Loro's normal per-key
conflict rule. This avoids hidden retroactive changes and makes the result
representable as ordinary CRDT operations.

`RemoveTag(node, tag)` detaches one membership. `DeleteTag(tag)` is graph-wide:
the core plans every page root and reachable block in page or tag outlines carrying the tag, then sets
the tag tombstone and removes those memberships in the command's single Loro
transaction and undo item. It also scans soft-deleted pages so restoring a page
cannot revive a deleted membership. Snapshot projection intersects stored
memberships with live tag IDs as a defensive boundary for old or concurrently
merged data; dangling tag IDs are quarantined and never reach the client or RDF
index. Restoring a tag does not restore memberships removed by its deletion.

## Graph Runtime

`GraphRuntime` is an actor with exclusive mutation access to one open Loro
document. All adapters enqueue messages to it. This avoids holding locks across
async calls and gives local commands, persistence, remote imports, and index
updates one ordered integration point.

Its lifecycle is:

1. load the latest valid Base checkpoint and verified update Tail using the
   replica ID persisted by the platform repository;
2. validate the document schema;
3. establish a fresh local undo boundary at the recovered causal frontier;
4. emit the initial view; the RDF index is built on the first query;
5. accept local commands and remote imports;
6. compact storage when the stored Tail counters cross a threshold, with a
   shallow checkpoint for local-only graphs or a retained-history snapshot for
   synced replicas, preserving the live core;
7. checkpoint on close, refusing to close while a write is pending.

A successfully planned command is applied as one Loro transaction. The runtime
groups all of its operations into one local undo item, exports one binary update,
and emits one semantic event. Undo only tracks local command groups; imported
remote changes and replayed durable Tail changes are never undone by a new local
session. Loro does not provide transactional rollback, so every user-rejectable
structural condition is checked by the read-only plan before the first CRDT
mutation.

The runtime keeps ephemeral semantic metadata beside each local Loro undo item.
An undo or redo result includes its scope, affected outline owners, and at most
one currently live page/block reveal target. This metadata is presentation-neutral:
the core never chooses a route, scrolls, or focuses UI. See
[`history-navigation.md`](history-navigation.md) for the contract and client
policy.

The runtime is a sans-IO state machine and the single owner of this policy on
every platform. An operation either finishes at once or asks its host for
storage work as an effect: read the Bases or the Tail, append an update, read
the stored counters, install a checkpoint, quarantine or repair records, read
or acknowledge the outbox, or replace the Base. The host performs the effect
and reports the outcome; when nothing more is asked, the operation's result is
ready. Recovery is a machine of its own with the same protocol, and yields the
runtime. Time is an input of each operation. The native adapter performs
effects with SQLite in one synchronous loop; the browser Worker performs them
asynchronously against IndexedDB, with a mailbox per open graph as its
serialization boundary (see [`clients.md`](clients.md)).

The rules the runtime decides once:

- A Base covers what this replica's document has applied, never the end of the
  log, which another tab or process may have advanced.
- Compaction is decided only from the stored counters of the Tail newer than
  the current Base, so rows kept for the fallback Base never trigger it and the
  Tail is never read back to decide.
- A maintenance checkpoint is validated before storage swaps to it. Its failure
  after a save leaves the save acknowledged; on close it fails the close.
- A remote update is validated, stored, then applied. A rejected or unstored
  update leaves the document unchanged and never enters the pending state.
- Several pending outbox entries travel as one merged Update frame under its
  own content identity, and that frame's acknowledgement retires all of them.
- Bootstrap replaces the Base only for a replica with no server Base and no
  unsent updates; otherwise the caller must resynchronize.

Durable runtimes add a pending-write state. A command mutates the owned CRDT, but its
semantic and `SavedLocally` events are withheld until append commits. On failure
the exact bytes and event metadata remain in memory; another mutation and clean
close are rejected until retry succeeds. After-commit retries are idempotent at
the repository checksum boundary. A duplicate or semantic no-op returns the
explicit `Unchanged` save outcome and never borrows a receipt from another
update. An applied outcome always carries the command result and authoritative
`GraphChanges`, alongside `SavedLocally` or `Unsaved`; a rejected command has no
applied result. `Unsaved` retains the actionable persistence cause. Clients must
never retry the semantic command after receiving an applied result.

`GraphChanges` installs final semantic content and derived fields or names a
refresh scope. Actual document deltas supply sequential text mappings for local
edits, batches, undo/redo, and remote imports. Positions count Unicode scalars or
one page-reference atom. A remote import maps only text its operations wrote;
Loro's replay of a concurrent local block creation resends that text whole, and
is not an edit. Structural refreshes retain known text mappings; a
history replacement establishes a new baseline. The frontend does not infer
impact from command variants or diff rendered snapshots to recover causality.
The runtime publishes the exact pending bytes immediately after authoritative
mutation, before touching the disposable query index. An index update failure
therefore invalidates only the index; it cannot erase durability responsibility
or reverse command success, and the next query rebuilds from canonical state.

Only a local command can be pending, and it carries its `{SemanticEvent,
CommandId}`; a stored remote import emits `RemoteImported` instead, so a remote
write cannot carry local semantic metadata. The serialized event spelling
remains stable, but arbitrary strings are not a core state.

The core exposes full snapshots for history-preserving interchange and shallow
GC checkpoints for coordinated retention. Platform code may install a shallow
checkpoint only when it owns the relevant history boundary: immediately for a
local-only graph, or after a remote server epoch transition. This distinction
prevents one replica from discarding operations another replica still needs.

## Read and Event Model

Callers receive immutable DTOs:

- page and tag summaries plus owner-local block trees for viewport hydration;
- block detail and typed property values;
- SPARQL `SELECT` rows or `ASK` booleans with RDF terms, typed entity references,
  and the projected Loro frontier;
- local save and recoverable error status.

Events identify semantic impact (`BlockTextChanged`, `SubtreeMoved`,
`TagDefaultsChanged`) rather than leaking raw Loro diffs. Every subscription
has a monotonic runtime cursor. If a slow consumer falls behind the bounded
event buffer, it receives `ResyncRequired` and requests a fresh snapshot.

An acknowledged local inline-content splice updates its already-hydrated owner
by structural sharing while consuming the matching local event. Structural,
remote, stale, and resync-required changes re-read the authoritative owner. Full
snapshots remain a hydration and recovery boundary, not the steady-state text
editing path.

Public core values are domain DTOs, typed errors, semantic events, and opaque
update/snapshot bytes. Raw maps, trees, text handlers, tree IDs, and other Loro
types remain private to `graph-core`.

## Failure Semantics

- Validation failure leaves the document unchanged.
- The durable runtime enters `dirty-unsaved` after an append failure, retains
  and retries the exact exported bytes, and blocks graph close until durability
  succeeds or a future explicit discard workflow is selected.
- Invalid remote bytes are quarantined and reported; the last valid local state
  remains usable.
- An unsupported schema is rejected explicitly; it is never silently downgraded.
- Panics do not cross FFI/Wasm boundaries; errors expose stable typed codes and a
  safe diagnostic fallback. The UI owns localized presentation; new errors that
  need user-visible values add structured context through the versioned contract.

## Concurrency and Performance

- One graph actor serializes writes; independent graphs run concurrently.
- Text input is coalesced into short command groups while preserving IME
  composition boundaries.
- Outline hydration is owner- or viewport-based; the complete graph is not
  copied through the JS boundary after each edit.
- Canonical recovery validates a checksummed Tail once on the normal path and
  uses record-by-record replay only to locate a corrupt suffix.
- The Web query index is disposable cold state after open and is built at the
  current canonical frontier by the first query; canonical commands do not
  require it.
- RDF index updates consume changed entity IDs/fields from Loro events, replace
  their emitted triples atomically, and use full snapshots only for rebuild.
- Expensive load, checkpoint, and query work runs away from the UI thread; the
  web runtime lives in a Web Worker.

## Test Contract

- Domain tests cover command invariants, well-known property definitions, and
  tag-default edge cases.
- Model-based tests compare command sequences against an in-memory reference
  model.
- Structural-command tests cover root normalization, all-or-nothing preflight,
  ordering, and one-step undo/redo for plural move, indent, outdent, and delete.
- CRDT convergence tests apply the same randomized operations in different
  orders across peers, including moves, deletes, and journal creation.
- Golden boundary tests ensure native and Wasm adapters serialize identical
  DTOs.
- Crash tests truncate/corrupt update tails and verify recovery from the last
  valid checkpoint.
