# Remote Synchronization Server Architecture

## Status and Responsibilities

The `sync-protocol` and `neoseq-server` crates provide the durable synchronization
service. The Web client consumes its account login, graph-management HTTP API,
and WebSocket protocol; the separate Admin Web app consumes its account
administration API. Identity is the PostgreSQL-backed account and opaque-session
authority behind the required `IdentityService` boundary.

The server makes a remote graph available to authorized replicas. It owns:

- authentication integration and graph membership authorization;
- durable receipt and retrieval of Loro updates;
- initial differential synchronization and live fan-out;
- checkpoint pointers, quotas, and operational audit metadata;
- ephemeral presence relay.

It does not own editor commands, well-known/default property semantics, task or
query execution, or a second canonical relational representation of pages and
blocks.

## Service Shape

The Rust service uses an async HTTP/WebSocket stack. Processes are stateless
except for disposable in-memory graph rooms. PostgreSQL is the durable system of
record, storing memberships, graph metadata, binary update
chunks, checkpoints, and acknowledgement/audit data.

Production ingress serves the static Neoseq dashboard on a private TLS origin
and routes that origin's `/v1` path to this service. The graph API also permits
cross-origin browser requests so a client may connect this server as a remote
repository. Authority is always an explicit bearer or WebSocket subprotocol
credential; the service does not use ambient cookies. No browser has a direct
path to the database.

```text
Neoseq dashboard -- authenticated HTTP -----> account/session authority
                                                     |
Neoseq client -- login / WSS --> sync session --> PostgreSQL
                                          |
                                      +--> other authorized sessions
```

A graph room holds a minimal `ServerGraph`—a graph identity and rehydrated Loro
document—plus bounded connected sessions. It has no editor commands, local
undo, command-result cache, projection, or derived query execution state. It is
created single-flight on demand from the current checkpoint plus its update
tail and can be discarded at any time. V1 is a single-process, single-region
service; horizontal fan-out has no broker yet.

Room admission validates only the causal storage contract: graph/schema
identity, entity containers and lifecycle, outline and inline-reference shape,
graph settings, and query storage envelopes. It never builds a graph
projection or invokes query compilation. A built query's atomic storage
register has its own exact envelope version; the enclosed domain `QueryPlan`
must be a bounded JSON object with a positive version, but a syntactically valid
future plan version remains opaque data that the server accepts and relays.

The server reads document schemas v7 through v9 and admits only schema v9 writers.
Legacy page and tag containers remain in their original storage homes so upgrades
preserve CRDT identities and offline history. New documents use a shared entity
root with a page/tag kind register.

People submit a username and password only to the login endpoint. A successful
login returns a bounded opaque session credential whose digest, purpose, expiry,
and revocation state are durable. Client sessions authorize graph HTTP and WSS;
an ordinary client session expires after 12 hours and an explicitly persistent
client session after 30 days. Both are fixed lifetimes rather than sliding
sessions. Shorter one-hour Admin sessions ignore persistence requests and
authorize only the account-management surface. The
authenticated graph HTTP surface creates and lists graphs, lets an owner delete
a graph, and lets an owner list, grant, or revoke memberships by username while membership rows retain the
account's immutable ID. Browser WebSockets carry the session credential in
a dedicated base64url subprotocol entry because the browser API cannot set an
`Authorization` header; the server selects only the stable `neoseq.v7`
application subprotocol. Credentials are never accepted in a URL.

Graph creation has two forms. Ordinary creation commits a server-generated
empty checkpoint. Seeded creation accepts a bounded multipart checkpoint and its
SHA-256 digest, validates it through `ServerGraph` under the requested target ID,
then creates graph metadata, owner membership, checkpoint, and audit event in
one database transaction. An exact retry returns the existing graph; differing
input for an occupied ID is a conflict. The default durable and reconstructed
graph limit is 1 GiB; the migration raises graphs still using the former
64 MiB default without changing explicitly customized quotas.

Graph deletion verifies current owner authority in the same locked transaction
that removes graph metadata, memberships, checkpoints, updates, and receipts.
The audit event remains without a graph-content reference. After commit the
service invalidates the live room and revokes connected sessions; missing graphs
and unauthorized deletion have the same private error response. Offline replicas
on other devices remain local data and can no longer synchronize.

## Code Organization

Each concern has one owner, and no rule is decided in two places.

- `access` is the graph authorization policy: which membership role on a
  graph in which status may read, write, or administer it, and which
  membership changes are allowed. The owner membership is fixed at creation.
- `identity` owns session policy (which purposes an account may hold and how
  long each lasts, who may administer accounts) behind two traits: session
  issuance and verification, and the account directory.
- `store` is split by aggregate behind narrow traits: the graph catalog,
  memberships, and the update log. Rooms see only memberships and the update
  log. Each mutation enforces the `access` policy inside the transaction that
  acts on it.
- `room` separates room lifecycle (single-flight reconstruction, restoration,
  eviction, revocation) from the operations a session performs through its
  room. A room checks the same policy before touching live state, so a write
  the log would refuse never reaches the shared document.
- `api` has one route module per resource: session, accounts, graphs,
  memberships, checkpoints, live sync, and health. Handlers declare who may
  call them with an extractor (any session, a client session, an
  administrator's admin session, or graph access for a named action), so
  authentication precedes reading the request body. One module maps domain
  errors to HTTP responses, and the sync module maps room failures to
  protocol errors.
- `sync-protocol` decides per-message envelope limits once; the WebSocket
  decoder and the room both apply them.

## Wire Protocol

The binary protocol is versioned independently from the CRDT schema.
`contracts/sync-protocol.json` declares that version and derives the
`neoseq.v7` subprotocol name from it, generated for the server and the browser
client alike, so a bump cannot leave one side advertising the other's version.
Messages are length-delimited envelopes:

- `Hello`: exact protocol/schema versions, graph ID, session ID, history epoch,
  Loro version vector, and whether the local Base has server provenance;
- `Welcome`: history epoch, server version vector, and exactly one payload: a
  missing-update delta, a mergeable bulk-checkpoint download, or an initial
  replacement checkpoint delivered inline or by download;
- `Update`: history epoch, content ID, base version vector, and Loro bytes;
- `Ack`: history epoch, content ID, and durable server receipt cursor;
- `Presence`: ephemeral cursor/selection state with expiry;
- `Heartbeat`: transport-only echo, independent of graph durability;
- `Error`/`ResyncRequired`: stable code and recoverability metadata.

The server sequence/cursor proves durable receipt and supports resumable
transport; it never defines CRDT conflict order. Updates are duplicate-safe. A
client keeps an outbox item until its content ID is acknowledged. A content ID
is exactly the lowercase 64-hex SHA-256 of the update bytes. Protocol decoding,
the room, and durable storage each reject a different spelling or byte digest.
The Rust wire model represents this string as a validated `ContentId`; the
JSON/postcard field name remains `message_id` for the cross-language contract.

## Session Flow

1. Authenticate the connection and authorize current graph membership.
2. Require the current protocol and document-schema versions exactly.
3. If the replica lacks a server-approved Base, send a replacement checkpoint.
   Otherwise compare history epochs and Loro version vectors. Compatible replicas
   receive missing operations, or download and merge retained history when the
   delta exceeds the live frame budget. A replacement request for a previously
   based replica pauses client synchronization while preserving its local work.
   Only an unbased replica installs an initial checkpoint.
4. For every client update, enforce limits, then import it into the room
   document and validate it there. Validation covers only the entities,
   headers, and outline nodes the import changed; a change it cannot attribute
   falls back to the whole document. The quota is checked against an estimate:
   the last checkpoint's exact size plus twice the encoded Tail.
5. Persist the exact validated bytes transactionally.
6. Acknowledge only after commit, then broadcast to other sessions.
7. On reconnect, repeat version-vector reconciliation; no correctness depends on
   having observed all broadcasts.

Loro cannot retract imported operations, so a rejected update leaves the room
document dirty. The room, still locked, reloads its durable state and keeps its
sessions; the sender is disconnected, since each rejection costs that reload. If
database commit fails, the room is discarded and its sessions resynchronize. A
duplicate receipt is already durable, so the room keeps it.

The service periodically re-checks authorization for long-lived connections and
closes revoked sessions.

## Persistence Model

The logical PostgreSQL records are:

- account: immutable ID, unique username, Argon2id verifier, active state, and
  server-wide user/admin role;
- account session: credential digest, client/admin purpose, expiry, and
  revocation state;
- graph metadata: ID, display name, status, schema version, byte quota, history
  epoch, timestamps, and checkpoint pointer;
- membership: graph ID, account ID, role, revocation/version metadata; the
  owner membership is the canonical ownership record;
- update: graph ID, server cursor, content ID, account ID, bytes, size, received
  time;
- checkpoint: graph ID, history epoch, included cursor, retained-history Loro
  snapshot/version vector, checksum, and size;
- compact receipt: graph/content ID and original cursor for idempotent retries
  after covered update rows are reclaimed;
- audit event: account, graph, security/administrative action, timestamp.

Server administration and graph ownership are independent authorities. A
server administrator may create, disable, reset, or change the global role of
an account but does not thereby become a graph owner. Disabling an account,
changing its password or role, or explicitly revoking its sessions invalidates
all existing credentials; periodic WebSocket verification closes live sessions.

Each physical Tail and receipt table is unique on `(graph_id, message_id)`, and
one duplicate lookup spans both. A same-cursor Tail/receipt overlap retained for
fallback reconstruction is therefore two placements of one identity, not two
identities. `message_id` is the content ID rather than a second client-chosen
identity. Payload-bearing rows verify their bytes directly against it; receipts
need no second digest column. The v6 migration folds exact pre-v6 duplicates,
resolves cross-table cursor disagreement to the earliest placement, rewrites
arbitrary IDs to the digest, then removes the legacy checksum columns before
adding format constraints.
Database row sequence is transport metadata only.
Graph content is not decomposed into SQL page/block tables, avoiding a competing
source of truth.

## Checkpoints and Retention

Graph creation stores an initial verified checkpoint and rooms load that Base
before its durable Tail. A room compacts after 256 accepted Tail updates or 1
MiB (`NEOSEQ_CHECKPOINT_TAIL_UPDATES` overrides the count, which lets browser
verification reach compaction quickly). Storage compaction installs a snapshot containing all
retained causal history, copies covered content identities to compact receipts,
advances the checkpoint pointer, and recomputes used bytes in one transaction.
It retains the current Base, its immediate predecessor, and the Tail needed for
fallback. Later compaction reclaims obsolete rows. Neither the live document nor
its sessions are replaced, and the history epoch stays unchanged.

The server does not automatically truncate CRDT history. Snapshot and storage
quotas account for retained history; compaction bounds Tail replay and row count,
not total lifetime history. Future history reclamation requires an explicit
offline-retention and recovery policy. Previously truncated history cannot be
restored by exporting a full snapshot of its surviving suffix.

Compatible catch-up normally uses a version-vector delta. Large catch-up uses an
authorized, non-cacheable HTTP checkpoint whose checksum, history epoch, and
version vector describe one room snapshot atomically. The client merges these
bytes into its existing core, including changes authored while downloading.
Queued live updates remain safe because operation import is idempotent.
Initial replicas use the same endpoint for bootstrap. A changed epoch during
download invalidates the transfer rather than mixing synchronization generations.
Compact receipts are capped at the most recent
4,096 content receipts per graph; older retries may obtain a new transport cursor, but
Loro operation identity keeps their content import idempotent.

## Security and Abuse Controls

- TLS terminates at the deployment ingress whenever the service is reachable
  beyond a private network (the service itself binds plain HTTP behind that
  boundary); bearer/session credentials are never accepted in URL query strings
  or stored in graph updates.
- Authorization is checked outside the CRDT for every graph operation. A
  missing graph, a malformed graph ID, and a refused membership share one
  private response. A valid session of the wrong purpose is refused with the
  same status on HTTP and on the WebSocket upgrade.
- Usernames are normalized, bounded identifiers but never relational identity;
  graph membership and audit records use the immutable account ID.
- Password verification runs on the blocking pool with Argon2id, login failures
  are throttled, and errors do not reveal whether an account exists.
- The first active administrator is an explicit one-time bootstrap operation.
  The service accepts a username and at least one password source through bootstrap
  configuration; a mounted secret file takes precedence over a direct environment
  value when both are set. Configuration is required before an empty identity
  store can listen, creates only when no active administrator exists, and never
  changes an existing account. Routine account management occurs only through
  the Admin Web app.
- Connection, session, frame, message, update-rate, graph-byte, presence, and
  reconstructed-document limits are enforced at their owning boundaries. The
  1 MiB WebSocket frame limit is independent of the 1 GiB graph limit.
- CRDT import is treated as untrusted parsing: malformed updates fail
  atomically, are counted in aggregate operational metrics, and are never broadcast.
- Presence is rate-limited, size-limited, non-durable, and visible only to
  current graph members.
- PostgreSQL backups and storage encryption protect data at rest. V1 is
  explicitly not end-to-end encrypted.

## Availability and Backpressure

If PostgreSQL is unavailable, the service does not acknowledge writes. Clients
continue editing locally and retry later. Each session has a bounded outbound
queue; WebSocket frame/update limits bound inbound work. A slow consumer is
disconnected instead of growing memory without bound. Room reconstruction is
single-flight per graph to avoid load amplification.

Health endpoints distinguish process liveness from database readiness. Graceful
shutdown stops accepting connections, drains in-flight database commits, then
closes sessions; clients reconcile on reconnect regardless.

## Observability

Structured logs carry request/session IDs, opaque graph/account IDs, cursor,
sizes, and result codes, but never note text, property values, tokens, message
IDs, or raw update bytes. Metrics cover active sessions/rooms, accepted updates,
rejected frames, slow consumers, and room reconstruction count. Checkpoint logs
include retained snapshot size, epoch, and covered cursor.

## Verification

- Protocol conformance tests run against the shared `sync-protocol` crate.
- Multi-peer tests reorder, duplicate, drop, and reconnect update streams and
  assert convergence.
- Authorization tests cover revocation during live sessions and graph isolation.
- HTTP and browser tests provision ordinary accounts through the same bootstrap,
  administration, login, and opaque-session path used by the product.
- Fault tests inject failure before and after database commit, then verify that
  prepared candidates are adopted only for newly inserted durable updates and
  that acknowledgement semantics remain unchanged.
- Envelope tests cover malformed/version/size failures, and Loro import tests
  cover malformed and reconstructed-size limits.
- Reconstruction tests build rooms from durable checkpoints and update tails.
- Seeded-creation tests verify exact retry/conflict behavior and connect a fresh
  second client over WebSocket to the imported server Base, including the bulk
  checkpoint path above the inline frame budget.
- Compaction tests cross multiple checkpoints on one live session, merge offline
  changes after room eviction, and verify fallback retention and duplicate receipts.
- Transport tests verify heartbeat echoes; client tests cover stalled connections,
  acknowledgements, obsolete responses, and non-destructive history recovery.

The differential exchange follows Loro's documented
[version-vector synchronization model](https://www.loro.dev/docs/tutorial/sync).
