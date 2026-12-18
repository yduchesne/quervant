# 02 — Distributed ingestion and mutation semantics

**Status:** approved architecture, pending D06 routed ingestion. D04 Publication Authority and D05 private writer lifecycle are delivered; see [D05 closeout](D05-CLOSEOUT.md). The [D06 decision record](D06-INGESTION-ARCHITECTURE.md) resolves the executable explicit-key scope, content-bound token, exact acknowledgments, authorization and bounds; it governs implementation on adoption.

## Path and ownership

Client → stateless Indexing Coordinator → authoritative shard writer on Search Node → shard-local `quervant-core` mutation/commit → Publication Authority → ObjectStore pointer.

The [approved D04-F core preparation contract](D04-PUBLICATION-AUTHORITY.md#core-preparation-verification-and-local-materialization-d04-f-approved) is implemented in core as a distinct externally authorized writer with an explicit committed base and at most one pending candidate. Local commit and immutable upload do not establish DURABLE; only confirmed external authority publication does. Further mutation admission is blocked while awaiting confirmation, and unresolved/rejected candidates require authoritative recovery. Readers independently refresh from authoritative committed generations. Core confirmation is a local lifecycle transition only: distributed DURABLE still requires the authority operation, and no operational distributed publication path (authority pointer, intent/history, admission or reconciliation) is implemented by D04-F.

Indexing Coordinator validates routing topology version, maps canonical stable routing key to a logical shard, groups bounded batches, applies backpressure and forwards to current writer incarnation. It never builds segments or mutates the publication pointer. Node churn must not reroute a document to a different logical shard.

## B2 — Atomic batches and query-target mutations

The explicit design extension is [08-BATCH-MUTATIONS.md](08-BATCH-MUTATIONS.md), aligned with the currently implemented [QMA-001 core mutation contracts](../decisions/QMA-001_MUTATION_ARCHITECTURE.md). Shard-local `IndexWriter::apply_batch` is ordered and atomic within one writer; a distributed request comprising multiple shard batches is **not globally atomic**. Whole-core-batch idempotency must be preserved per logical shard using stable derived shard-batch identities. The distributed request and each shard sub-batch must report truthful independent outcomes.

Query-selected delete/update/replace and restricted query-upsert cannot be executed by blindly broadcasting core query commands: they require complete global selection against pinned committed shard generations, global bounds and uniqueness, deterministic target routing, precondition validation and replay-safe selection-plan coordination. Preflight does not create a globally serializable predicate lock; concurrent mutations may change matches after selection. Global predicate serializability and cross-shard all-or-nothing operations are unsupported unless separately designed.

The B2 specification makes **explicit-key batches mandatory in v0.2** and treats global query-target actions as a conditional extension with formal safety and scope gates; do not advertise them as delivered or required without a later release-scope decision.

## Mutation identity and ordering

Each shard-local batch uses stable core-compatible whole-batch identity and canonical payload fingerprint, preserving the original command ordering and full query-selector identity where applicable. The Indexing Coordinator also verifies an overall content-bound distributed request identity (D06-ID-1); per-operation identities are not a substitute for the core batch replay protocol. Explicit-key actions include a document key and optional expected revision; D06 routes by that byte-exact DocumentKey, not a separate mutable routing key. Same ID/same canonical payload returns its original outcome; same ID/different payload is a conflict. Deduplication **precedes** expected-revision validation, so retry of an already committed conditional update does not fail due to its own revision change.

- Shard writer serializes mutation order and assigns monotonically increasing document revisions through delete/recreate; tombstones preserve revision history.
- No global mutation order or cross-shard transaction.
- Mutation effects, revisions, tombstones and dedup outcome are committed atomically in one authoritative shard generation.
- Operation IDs survive writer takeover. Dedup retention/GC policy must be explicitly designed before expiry; no silent time-based deletion.
- An ordered batch has a defined per-shard operation order; cross-shard results may be partial.

## Acknowledgment levels

| Level | Meaning | Failure behavior |
|---|---|---|
| `ACCEPTED` | Admitted to volatile writer state | May disappear after crash; retry same operation ID |
| `DURABLE` | Authoritative generation publication confirmed | Must survive recovery, including ambiguous client acknowledgment |
| `SEARCHABLE` | Eligible reader confirmed required generation | Readiness may later regress due to node failure; durability does not regress |

Return explicit per-shard statuses and retry guidance. A multi-shard request may partially succeed; no implicit all-or-nothing promise. If a publication CAS response is ambiguous, reconcile the exact publication through CURRENT or its preserved immutable generation history and bound intent, as specified by the [D04-G1/G2 protocol](D04-PUBLICATION-AUTHORITY.md#fenced-publication-durable-reconciliation-and-immutable-protection-d04-g1--d04-g2), before returning success or retrying. Historical commit confirmation is distinct from continued writer admission; D06 retains the core batch replay contract. The delivered CR-3 contract separates read-only `reconcile_publication` from new publication admission: only the original authenticated node/incarnation may confirm its own intent, while the trusted Coordinator/Authority `recover_publication` path may reconcile on behalf of recovery. A new rejection does not by itself resolve a prior uncertain submission, and neither operation re-admits the writer.

## Writer failover

A new writer receives a unique incarnation and higher fenced ownership epoch, installs ownership through Publication Authority, then recovers the latest authoritative generation before accepting writes. A stale writer cannot publish after successor installation. During loss of lease authority, fail closed for new admission and publication. A control-plane outage blocks new grants; the ObjectStore pointer is the final publication authority. Details: [FP-002](06-SAFETY-PROTOCOLS.md#fp-002--writer-publication-fencing).

## Admission and resource bounds

Bound client ingress, per-shard queues, batch sizes, outstanding publication attempts, local memory and retry fan-out. Distinguish overload, stale routing, stale owner, CAS conflict, unavailable ObjectStore and ambiguous commit. Preserve operation IDs across retries. A durable Kafka-style journal is deferred.

## Required tests

Same-ID replay; payload collision; revision-check ordering; tombstone/delete/recreate; mixed-shard partial batch; writer crash before and after CAS; ambiguous CAS; delayed stale writer; leader failover; lease partition; duplicate retries; read replica lag; bounded backpressure. Real ObjectStore and etcd failure cases must accompany deterministic fakes.
