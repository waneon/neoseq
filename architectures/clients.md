# Client Application Architecture

## Scope

The current client is a React and TypeScript single-page application bundled by
Vite. It runs the Rust graph core as WebAssembly in a dedicated Worker, uses
IndexedDB for local persistence, and synchronizes remote graphs through a
main-thread `SyncAgent`. React owns presentation state—focus, selection, open
layers, composition buffers, and optimistic rows—while the Rust runtime owns
canonical graph state.

Future Tauri shells reuse this interaction model through the same CorePort.
[`../DESIGN.md`](../DESIGN.md) defines the repository-wide design architecture,
focused UI contracts live under [`../designs/`](../designs/), and [`i18n.md`](i18n.md)
defines presentation-only localization.

The shell owns desktop and mobile navigation over the same routes and graph
session. Mobile library and settings are temporary navigation surfaces; settings
index and section selection remain URL state. One visible-viewport observer
supplies keyboard geometry to the shell, writing accessory, search, and dialogs.
Mobile structural controls invoke the existing outline actions and preserve the
native caret rather than introducing a separate editor model.

## CorePort and Session

The frontend depends on the asynchronous CorePort v5 operations:

```text
open_graph, execute, read, read_outline, query, subscribe, close_graph
```

DTOs are generated from
[`../contracts/core-port.json`](../contracts/core-port.json). Components never
call Wasm, IndexedDB, or native APIs directly. Browser-only graph listing,
deletion, copy import/export, pending-write retry, storage capabilities, and test
fault controls are adapter operations outside the portable product contract.

`GraphSession` serializes commands, remote imports, outline reads, and query
execution. Queued graph work runs before queued queries, so a slow query delays
no edit or navigation queued after it, and a query whose caller has moved on is
dropped before it reaches the core. The core
publishes authoritative values and text mappings or an outline refresh scope,
and says whether anything outside those outlines changed. The session installs
those values with structural sharing, reads only affected hydrated owners, and
rereads the graph summary only when the core says it changed; writing an
unhydrated owner does not hydrate it. It neither classifies commands nor replays
them against a frontend graph replica.

An execute outcome distinguishes rejection from an applied but unsaved change.
Applied results retain their identity, history, and read-model publication even
when the exact update bytes must be retried. One `SyncAgent` owns remote transport
state. A published applied result resolves the command promise even when unsaved,
so structural controllers can adopt created identities and preserve subsequent
input. Callers see immutable DTOs and cannot hold a Loro container.

A failed presentation read cannot revoke a durable receipt. Before preparing
another edit or recording a query frame, the session recovers any unpublished
canonical state. Each canonical change is published once, as local or remote,
with the core's text mappings. A missed event, or an event of the other origin,
publishes the change without mappings, because a partial mapping cannot describe
the unseen changes; editors then diff instead.

A surface that must show a block before the core has created it reserves a
provisional id from the session. Any command may name that id; the session
substitutes the created id when the command reaches the core, because the
creating command is ahead of it in the same queue. A command naming a block whose
creation failed is rejected as a missing target. The created block is announced
inside the notification that first publishes it, so views move their own state
to the created id in the same render, and a view keeps the reservation as the
row's identity so its editor is never remounted.

A query answer retains the executed request, result descriptors, and canonical
revision as one frame. A later authored plan cannot reinterpret an earlier
answer's identity or editable fields.

Graph readiness means the canonical document is recovered and its summary is
validated. Storage capability discovery, remote connection, owner hydration, and
the disposable query index have independent readiness and cannot hold the shell
on its opening screen. Capability publication follows open as a separate session
update; query surfaces own the pending state of their first lazy index build.

Remote readiness additionally distinguishes provenance from mere validity. A
valid local document whose Base has not been accepted by the server opens
read-only while `SyncAgent` requests a replacement checkpoint. The Worker
atomically adopts that checkpoint and records its provenance before
`GraphSession` restores the lease's writable mode. An already accepted cached
replica remains writable when offline. `Welcome` carries small replacements
inline and directs larger replacements to an authenticated HTTP download;
`SyncAgent` verifies its checksum and uses the response's atomic epoch and
version vector before asking the Worker to adopt it. Downloaded checkpoints
must belong to the Welcome epoch and current transport. A previously based
replica merges compatible catch-up, including large snapshots, into its existing
core. An incompatible replacement pauses sync and preserves local editing.

Editing, directory export, and deletion acquire the same repository-qualified
graph lease. Editors may open read-only when another tab holds it; directory
operations wait briefly for this tab's closing session and otherwise refuse,
never running after the reader gave up. Web Locks and BroadcastChannel election implement the same
policy, and every acquired lease has a paired release.

The session composes one owner per concern: the replica lifecycle with its
lease and access inputs, the two-lane job queue, the snapshot publisher, and the
ledger of input kept across a hidden page. The lifecycle moves through explicit
phases. An opening replica either writes or follows; a follower reloads on each
save the holder announces and takes the lease over when the holder lets go; a
follower that cannot reopen its replica fails and releases the lease. Closing is
reachable from every phase: it stops the transport at once, lets queued work
finish against the open replica, and only then releases storage and the lease.
Input a previous page kept is replayed the first time the tab may write, whether
that comes from the lease, the server's Base, or a changed role.

## Browser Adapter

`core-worker.ts` implements CorePort messaging on the main thread, and
`graph-worker.ts` answers it inside the Worker. The Worker file only decodes
messages and wires in IndexedDB, the clock, and test controls; the graph runtime
itself lives in `graph-runtime/`:

- `GraphRuntime` is one open graph around the Rust runtime that `platform-web`
  exposes. Rust owns the policy: recovery, the update applied but not yet
  stored, the event ring, checkpoints and compaction, outbox frames and their
  acknowledgement, remote import order, and Base replacement. The TypeScript
  class starts each operation and shapes its result for the CorePort.
- The executor performs each storage effect Rust asks for with one
  `GraphRepository` call and reports the outcome back. `IndexedDbGraphRepository`
  implements that interface; the clock is injected the same way. Archive
  installation is a separate module over the same interface.
- A host keeps the open graphs and gives each one a mailbox. Every request for a
  graph runs in arrival order, whichever caller sent it, so a session's command
  queue and its sync agent never interleave inside the runtime.

Component tests run this same runtime over the real Wasm core and an in-memory
repository with IndexedDB's semantics. Only the Worker message boundary and
IndexedDB itself are left to the browser contract tier.

Transferable `ArrayBuffer`s carry
binary CRDT or archive data without cloning. Rust validates and decodes network
messages once; generated discriminated unions remain typed across the Worker
boundary. The Worker reads and encodes the next outbox entry and transfers its
frame directly to the socket owner. Pending counts read index metadata, and
next-entry reads use document sequence order without inspecting later payloads. Wasm initializes only when a graph
opens, so graph listing and deletion do not pay core startup cost.

The production build uses the wall clock and ordinary adapter operations. Vite
test mode adds a storage contract page, deterministic time, and explicit fault
controls. Those controls and the current CorePort corpus are test-only chunks,
not public product routes.

The graph picker presents the local repository and each connected remote account
as tabs. It exports `.neoseq` copies and imports each selected archive as a new
graph in the active repository. The main thread transfers bytes but never decodes graph state;
the Worker delegates the bounded container to Wasm, validates source and cloned
documents through the core, and atomically installs the clone before the browser
directory publishes its suggested display name. See
[`graph-archive.md`](graph-archive.md).

Repository accounts and graph display metadata live in browser directories in
localStorage. A username and password are exchanged once for an opaque server
session. The user may retain that revocable client session for 30 days in
localStorage or keep a 12-hour session in sessionStorage; its absolute server
expiry is stored with it and checked before use. The password is never retained,
and no credential enters graph data or URLs. The user never enters or manages a
transport token. Canonical note data remains in the Loro repository.
One tab holds the writable lease per repository-qualified graph and a
competing tab is read-only. Only the holder writes storage, replays kept input,
or syncs. A read-only tab reloads its replica from storage when the holder
announces a save over a BroadcastChannel, and takes the lease once the holder
releases it. The lease is a Web Lock where the browser offers
one; in an insecure context, where Web Locks, `crypto.randomUUID`,
`crypto.subtle`, and the asynchronous clipboard are all absent, tabs elect a
holder over a BroadcastChannel, identifiers and digests come from `lib/crypto`,
and programmatic copies go through the document's `copy` event. No feature
asks which context it is in. The Loro peer ID is generated once and persisted
with replica metadata; only the transport session ID is fresh for each
connection. See [`repositories.md`](repositories.md).

The headless native CorePort in `platform-native` runs the same Rust runtime
with SQLite performing its effects, so recovery, checkpoint and DTO behavior
are shared rather than equivalent. It is not yet a desktop or mobile UI.

## Editor State and Input

Canonical and interaction state have one owner each. Graph content and shared
saved views come only from the reconciled Core snapshot; browser-local durable
preferences come only from their subscribed store. React and headless UI
libraries may hold focus, open layers, drafts, optimistic overlays, and an active
pointer gesture, but must not retain a second stable copy of a durable value.

Persistent controls are controlled adapters: they render the authoritative
value plus an explicitly transient overlay, emit one semantic command at the
interaction boundary, and reconcile the overlay when that command, undo/redo,
or a remote import publishes a new authoritative value. A command rejected
before applying drops its overlay; an applied but non-durable command reconciles
to the in-memory canonical value and remains visibly unsaved. Text and
composition drafts may instead preserve or rebase newer input, but that conflict
policy must be explicit; initialization from a prop or library `initialState`
alone is not reconciliation.

The outline has two mutually exclusive interaction modes: a text caret in one
editor or structural selection of block IDs. Taking one clears the other so text
deletion and subtree deletion cannot be confused. Pure selection arithmetic
lives in `features/outline/selection.ts`; browser tests own geometry-dependent
marquee and drag behavior.

The app-wide editor keymap is a browser-local preference. Vim editing is a pure
modal interpreter over the same controlled block value and native selection; a
surface adapter translates only structural intents. Its session lives above
virtualized rows, so Normal mode and an unfinished operator survive cross-block
focus without making each textarea a second editor state owner.
The outline adapter exposes visible block text as one word-motion stream; a
cross-block operator maps the range back to per-block splices and submits them
atomically, leaving hierarchy separators outside the edit.
Visual Line reuses the outline's block-selection and tree-focus owner; only its
stable anchor/head IDs live in the surface adapter, never in the Vim grammar.

One owner-parameterized `Outliner` serves page, journal, and tag routes. Commands,
presence, hydration, query-result editing, and history identify its
`OutlineOwner` (`page` or `tag`) as a presentation alias for a stable document ID. Hydration
and content-session identity are independent of kind, so conversion cannot
discard an active draft or recreate an outline.

Transient outline layers and pointer gestures are closed state machines in
`features/outline/interaction-state.ts`. Exactly one property, tag, completion,
or block menu overlay may be open, and a pointer is exactly idle, selecting, or
dragging with an optional drop target. Reducer transitions replace independent
nullable flags so impossible combinations cannot be rendered or handed to a row.

Semantic edit buffers belong to graph-scoped content sessions, one edit target
per block. A target owns its draft and everything about how the draft reaches the
graph: what is in flight, what a rejection restores, and what a peer's change or
the block's removal does to it. A provisional block's target becomes the created
block's target when it is announced. The outline's generated-closer provenance
and pending structural operations remain surface state in
`features/outline/draft-state.ts`. The outliner reads the same latest snapshot
from async callbacks and React rendering; it has no independent force-render path.

IME composition remains local until a composition boundary. Normal typing uses
a short debounce with a bounded wait, submits block ID plus text-range intent,
then reconciles with the authoritative core event while preserving the selection.
Input typed into an open completion is held, so accepting a choice commits the
text and the choice as one edit; a menu that closes without a choice releases it
to the debounce. Leaving the route or hiding the page saves all waiting input at
once. A closing page may end the worker before that write lands, so hiding also
records every unacknowledged edit synchronously in `localStorage`: block text
with the bases it applies from, and title and query-definition commands that
state a final value. The next writable session replays the record once. Other
debounced editors (titles, query builders, Settings) keep a local draft and share
one deferred-command path with the same leave and hide behavior. Structural commands
cross CorePort immediately and may render optimistically only when the inverse
is known.

Paired delimiters are a client input transform around the textarea's native input
boundary. A pure planner handles cancelable opener, selection-wrap, closer-overtype,
and paired-backspace intents at `beforeinput`. Editor-local ephemeral markers track
only generated closers through draft edits. Non-cancelable composition input stays
native while active, then a post-input reconciliation uses those markers to remove
only an IME-inserted duplicate closer. The normalized value rejoins the ordinary
draft and debounce path as one text splice; the core, CRDT document, and Markdown
projection carry no pairing policy or pair-origin metadata.

Inactive blocks with Markdown syntax use the shared CommonMark reading projection;
activating non-interactive rendered content restores the existing source textarea.
Plain text may stay on the textarea fast path because its projection is identical.
The renderer is disposable client state: it never persists an AST or HTML, and it
does not infer properties, tags, tasks, references, or other graph semantics. Raw
HTML is not interpreted, external images never load, and links pass through the
profile's protocol allowlist. Query content cells reuse the same policy through a
compact phrasing-only projection. See
[`markdown-rendering.md`](markdown-rendering.md).

Builder-authored block query results reuse that text intent and the shared
property/tag controls through a query-level edit coordinator. The coordinator
hydrates the active result's outline owner, binds its shared graph content session
across Table/List view changes, and sends ordinary domain commands. A result that
stops matching while active stays pinned until its editor closes; query rows themselves are never
optimistically rewritten. Hand-written SPARQL, summaries, and derived relation
columns remain read-only.

The session exposes separate presentation and canonical revisions. Authoritative
outline hydration advances the former so mounted views reconcile, while only a
possible graph mutation or remote import advances the latter and invalidates
visible queries.

Enter is one atomic `split_block` command; on an empty block it is instead an
insert below, so the caret always lands on the new line. Visible rows are a pure
projection of the authoritative outline, local drafts, and ordered pending outline
operations. A pending split owns both visible effects: the source content before
the boundary and the provisional row content after it. Therefore every visible atom
belongs to exactly one row even before the command resolves. The creating command
is queued when the row appears, and every later intent on the row (text, Tab,
moves, undo, a completion choice) is an ordinary command naming its provisional
id, so the outline never replays intents itself. Publication ends the pending
operation; a rejection removes it with every row placed relative to it.

Backspace at canonical offset zero merges with the line above: the previous
sibling, or its last shown descendant when its children are expanded. Its pending
operation projects the combined target and hidden source together, moves focus to
the join, and serializes raced typing after the canonical merge. A first child
outdents instead; the first root is unchanged. Merge rejection restores both rows
and the source caret.

Bulk move, indent, outdent, and delete send one plural command for the selected
roots. The core removes duplicate descendants, derives authoritative order, and
owns the transaction and undo group. A structural copy projects one versioned
outline fragment to lossless Neoseq JSON, readable HTML, and plain Markdown.
`paste_outline` validates and applies a Neoseq fragment atomically; unambiguous
external lists use `insert_outline`, while ordinary multiline text stays in the
editor. See [outline clipboard](clipboard.md).

## Property-Driven Features

[`../contracts/property-registry.json`](../contracts/property-registry.json) is
imported directly by the client and Rust domain. Placement access determines
whether a property is hidden, read-only, or editable; semantic ordering keeps
query sort independent of localized display labels. Sparse renderer maps add
specialized controls without becoming a schema authority:

- `builtin.query` provides the query builder, read-only source inspection, and
  schema-owned saved result views. Unsupported plans retain their payload and any
  source without automatic migration or raw execution fallback. One surface serves
  its owning surfaces: embedded in the outline its views stay in a menu,
  while page and tag queries use a permanent tab strip the reader
  names, drags into order, and deletes. Result columns are dragged into order the
  same way, and a table declares no column widths until the reader sizes one.
  Slash commands and Add property create complete query documents; subsequent
  edits and removal belong to the query panel. A tag's query needs no authoring step at all; the tag
  page seeds a plan that asks what the tag is for and writes nothing until a
  reader shapes it. The same surface serves graph-owned standing journal queries.
  Their documents live in graph settings and retain a `graph_default` write owner
  in both places: `features/settings/` manages the question and its view collection,
  while the journal's presented binding may persist only the current saved view;
- `builtin.task-*` provides workflow, priority, moment, and recurrence controls. A
  moment is a `date` key plus an optional `HH:MM` companion key
  (`builtin.task-scheduled-time`, `builtin.task-deadline-time`), so the day stays a
  typed date the query index can compare while its time of day refines it. The
  companion keys are feature-only: the date editor writes them, the date chip reads
  them, and the generic property route never offers a key whose value would be
  unanchored. `builtin.task-repeat` is a client-interpreted `<count><unit>` string;
  completing a recurring task is a client behaviour composed of ordinary property
  commands, not a core verb;
- registered lifecycle and page built-ins appear as read-only page information;
- unknown `user.*` keys use the generic typed editor, while unknown
  `builtin.*` keys are rendered generically but remain read-only;
- tag membership remains structural: the block `Tags` picker and the outline's
  inline `#` menu attach existing tags (`add_tag`/`remove_tag`). A tag reference
  under a block is a link to that tag's own route, never a writing surface. The
  routed tags view is the directory — grouped rows, one graph-wide usage count
  from the derived index, drag to file and to order both tags and groups, and the
  one place a tag is created; a
  tag's own route owns its name, its `defaults`, and its query. `builtin.tag-*`
  identity keys have exactly one editor, opened from the tag's mark wherever that
  mark appears, so filing and recolouring are not separate surfaces.

The shared picker distinguishes a present empty field from an absent property.
It can ensure an empty field, clear only its values, or remove the field, and
renders empty fields as “No value” on every owner surface.

Document renderers receive immutable schema snapshots and issue semantic
commands; they never mutate JSON or Loro containers. Unknown document versions
remain visible as unsupported read-only data. Removing a specialized renderer
never hides or destroys its values.

## Commands, Navigation, and Errors

`features/commands/` owns the command registry, binding table, global keyboard
arbitration, command palette, shortcut sheet, and top-bar history controls. All routes to a
command share its localized label, binding, icon, and disabled reason. IME and
already-handled events win before global shortcuts; global shortcuts stand down
while a modal is open.
The palette uses the same modal focus stack as dialogs and menus. Cancellation
restores its invoker and caret; a selected command runs after that modal releases
focus, so the command can claim its destination.

`ui/anchored-panel` owns contextual overlay placement, collision handling,
portaling, dismissal, and focus restoration. Property, tag, completion, and
combobox surfaces provide only content and whether focus stays in the anchor or
is trapped in the panel; they do not calculate viewport coordinates themselves.
Live anchors dismiss with their element; explicitly captured anchors outlive
reconciliation. Shared overlay primitives own dismissal and focus lifecycle,
including return to a persistent menu trigger or an explicitly resolved owner.
Feature hosts do not install competing global completion-dismissal listeners.
Nested surfaces remain in their modal owner, and local draft cancellation may
reserve Escape before the surrounding dialog handles it.

Routes use stable page and tag IDs; a tag is a route (`t/:tagId`) rather than a
card in a grid, so everything the graph names has one address. Settings is a
dialog whose section is represented by a query parameter, so browser Back closes
it without losing editor context.
Journal navigation resolves the user's configured timezone to a `LocalDate` and
asks the core to ensure that deterministic journal.
The journal, relative query bindings, and task dates share one local clock,
including timezone changes and resuming a suspended tab. Today's journal follows
the new day at midnight; an explicitly selected historical date stays selected.

`features/history/` is the single client coordinator for undo/redo and for
opening anything the graph names by ID — including a tag, which has a place
rather than a line to be scrolled to. It consumes the core's semantic history effect, chooses
a regular-page or journal route, and hands block reveal to the mounted outliner;
following a query result uses the same reveal path. The outliner expands ancestors and
scrolls its virtual list; only an undo/redo invoked from an active block editor
may transfer editor focus. Graph-scoped effects leave the current route intact.
The complete policy is in [`history-navigation.md`](history-navigation.md).

`features/notify/` owns one toast queue. Rejected actions without a persistent
home report there; durability stays in the save slot, field validation stays by
the field, and query errors stay in the query block. Stable CorePort errors map
to localized messages while raw internal detail stays off screen.

## Local, Sync, and Live State

Three independent status slots prevent network state from being mistaken for
local data loss:

- saved: no persistent mark;
- saving: a delayed quiet indicator;
- unsaved: a persistent error reason and retry action;
- sync: pending, synced, paused for auth/revocation/incompatibility, or error;
- live: connecting, live, offline, or paused;
- read-only: a persistent label naming its cause — another tab's lease, viewer
  access, or a replica still awaiting its first server Base.

The session derives read-only access in one place from three inputs: this tab's
lease, the account's current role as the repository directory reports it, and
whether the replica holds a server Base. Writing storage is a separate question
that only the lease answers.

Steady saved/synced/live states remain visually quiet but available to assistive
technology. Deviations become visible. Remote editing always commits locally
first; reconnect uses version-vector catch-up and then drains the durable outbox
in order. Each outbox key is the lowercase SHA-256 of its exact update bytes, so
retry and acknowledgement reuse repository identity instead of inventing a
transport UUID. Only initial bootstrap can replace IndexedDB Base+Tail. Ordinary
catch-up imports retained history and publishes actual content mappings without
resetting undo or editor identities. Local storage compaction retains causal
history and pins outbox payloads until acknowledged.

Transport lifetime is independent of the graph command queue. Each connection
owns its inbound sequence and cancellable downloads; obsolete callbacks cannot
apply queued graph changes or complete a replacement connection's handshake.
Heartbeat and acknowledgement deadlines replace stalled sockets, even when the
browser never finishes closing them. Canonical imports remain serialized with
local commands. A based replica that requires history replacement pauses sync
with a localized recovery explanation while remaining locally editable.
Cursor and selection presence uses expiring protocol messages and is never
written to Loro or IndexedDB. A held caret is announced again well within its
expiry, which also reaches peers who joined later; leaving the writing surface
withdraws it at once. Core publications carry actual sequential text
changes in canonical atom coordinates. Active content sessions use those changes
to rebase local edits and selection; a title change only reprojects a reference.

## Frontend Boundaries

```text
app/                composition, routing, lifecycle
features/           graph, outline, query, task, settings, and navigation UI
features/commands/  registry, bindings, arbitration, palette, shortcut sheet
features/history/   semantic undo/redo routing and reveal coordination
features/markdown/  safe block and compact Markdown reading projections
features/notify/    transient failure reporting
features/sync/      remote membership UI
entities/           view models and browser-local settings
content/            graph-scoped block edit targets and the content buffer they edit
sync/               remote API, credentials, transport, presence
repositories/       browser repository directory
core-port/          session, provisional ids, command builders, DTO mapping, graph lease/directory
generated/          generated CorePort types
i18n/               typed catalogs, locale runtime, Intl formatters
lib/                framework-agnostic helpers
ui/                 design tokens, one anchored-panel placement, shared primitives
```

Features depend inward on entities, content, CorePort, sync, repositories, i18n,
lib, and UI; none of those depends on a feature. Cross-feature
actions are domain commands, app navigation, or narrow context interfaces—not a
shared mutable graph store.

`entities/settings.ts` owns the browser-local preference blob: appearance,
locale, journal timezone/date format, shortcut overrides, and the presentation
preferences that tint the outline thread and the task moment chips. A pre-v4
default-query field remains only as a one-way import bridge. Graph display names
belong to the browser graph directory, one storage key per graph so tabs never
overwrite each other's entries; graph content, settings, and metadata belong to
the core.

A colour preference stores the _name_ of a tone declared in `ui/app.css`, never a
colour. The surface carries that name as a `data-palette` attribute and CSS resolves
it, which keeps every preference inside the committed palette and its measured
contrast in both modes; no presentation preference reaches CorePort or the graph.
`features/settings/preferences.ts` is the React side of the same store, so a
preference edited in the dialog reaches the outline in the same commit.

Saved views own their query definition, column layout, and row order. A
document's default view and view ordering belong to the containing query document.
Graph default queries belong to the versioned graph settings
root. A person's last-opened view remains browser-local until a separate
user-private preference sync unit exists. Whether an answer is folded is
browser-local as well, but durable rather than session-only: it is stored per
graph, holds only the folded keys, and is bounded, so a reader who folds an
answer does not have to fold it again after a reload. Query results, selection,
scroll, loading state, and drafts are session-only, as is a sort chosen on a
graph the reader cannot write to.

The presentation layer uses Tailwind CSS v4 and React Aria primitives over the
tokens in `ui/app.css`. Theme resolution is CSS-first, with a pre-paint script
applying an explicit stored choice before React mounts. Portals share one z-index
scale, and motion follows the closed vocabulary in
[`../designs/foundations.md`](../designs/foundations.md).

Headless libraries supply models, never appearance: `@tanstack/react-virtual`
for the outline's row windowing and `@tanstack/react-table` for the result
table's ordering, sizing, and sorting models. Every element they drive is
rendered by this codebase against `ui/app.css`, so no library stylesheet is
loaded and no component arrives with its own look.

Session publications have independent render clocks. Components subscribe to
the smallest snapshot, outline, save, sync, presence, or canonical-revision
selection they consume. A re-read outline keeps every block whose value did not
change, so identity marks what an edit touched. Views that name documents (the
shell, chips, directories) compare only headers; an outline follows its own
document; a query panel follows headers and the documents its rows come from.
Each outline has one owner identity while mounted, and its rows re-render only
when their own block or position changes. Outline structure is flattened only
when its tree, collapse state, or pending structural operations change;
row-local drafts do not rebuild that projection. One contextual block menu
belongs to the outline rather than to every mounted row.

Unbounded graph collections keep complete search and command inputs but expose a
bounded initial DOM. Page and tag directories and query answers expand in fixed
windows; the command palette ranks the complete catalog before rendering a
bounded frontier. An active query row remains pinned across answer changes.

## Accessibility and Verification

- The outline exposes multi-selectable tree semantics and keyboard navigation.
- Every context-menu verb also has a keyboard or command-palette route.
- Focus and structural selection are keyed by stable IDs across virtualization
  and authoritative refreshes. A focused row is scrolled into view only when it
  is not already visible: a block whose result outgrows the viewport cannot be
  aligned without moving the page under the caret the pointer just placed.
- Property editors stay associated with their owning page or block and return
  focus after a command.
- Component tests run the production Rust/Wasm core behind a thin in-memory
  CorePort effect adapter. Only dispatch barriers, persistence faults, and
  explicit query answers are injectable; layout and browser-storage behavior
  use Playwright.
- Native and browser adapters consume the same current CorePort fixture and
  round-trip built-in, repeated, and unknown property values.

## Document Kind and Names

Page and tag routes redirect to the current kind while preserving the entity ID.
Document menus convert regular pages and tags in place. Reference completion
searches both kinds; tag completion offers an explicit conversion when the name
belongs to a regular page. New-name checks use the shared directory. Duplicate
names from older data or concurrent edits expose links for manual renaming;
content is never automatically merged or discarded.
