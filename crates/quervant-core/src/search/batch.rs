//! Ordered serial batch execution over one resolved snapshot (PR 14).
//!
//! The envelope is validated first and rejects the whole batch on violation.
//! After acceptance, exactly one [`PerQueryOutcome`] is produced per input query
//! in positional order; a per-slot failure never erases or reorders siblings.
//! Execution is deliberately serial against one resolved snapshot until serial
//! semantics are proven.
//!
//! A single [`BatchLedger`] is shared across every slot and is never reset, so
//! cumulative response and aggregate budgets bound the whole batch.

use crate::analysis::{AnalyzerRegistry, Cancellation};
use crate::contract::batch::{
    BatchQueryRequest, BatchQueryResponse, PerQueryOutcome, QueryRequest, SearchHit, SearchResponse,
};
use crate::contract::budget::{BudgetKind, BudgetPolicy};
use crate::contract::capability::CapabilitySet;
use crate::contract::error::{CancelReason, InvalidBatchReason, InvalidQueryReason, QueryError};
use crate::contract::result::PitId;
use crate::contract::schema::Schema;
use crate::contract::value::Timestamp;
use crate::index::{PitHandle, ReaderSnapshot};

use super::batch_cursor::{cursor_logical_bytes, to_public, to_unified};
use super::batch_meter::{BatchExecutionMeter, BatchMeterError};
use super::error::{SearchError, SearchResult};
use super::projection::projected_field_bytes;
use super::{ProjectedHit, SearchLimits, TopKDuplicateConfig, UnifiedRequest, UnifiedSearcher};
use crate::contract::aggregation::{
    AggregationGroupValue, AggregationMetricValue, AggregationResult,
    NumericAggregate as ContractNumericAggregate,
};

/// Execute an accepted batch serially against one snapshot.
///
/// The envelope (including the authoritative [`BudgetPolicy`]) is validated
/// first and rejects the whole batch on violation. Each accepted slot is then
/// validated against `supported` capabilities before execution; a per-slot
/// failure yields one typed [`PerQueryOutcome::Failure`] and never erases a
/// sibling. Execution is deliberately serial against one resolved snapshot.
#[allow(clippy::too_many_arguments)]
pub fn execute_batch(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    limits: SearchLimits,
    batch: &BatchQueryRequest,
    policy: &BudgetPolicy,
    supported: &CapabilitySet,
    cancel: &dyn Cancellation,
) -> SearchResult<BatchQueryResponse> {
    // A naked snapshot cannot authenticate a PIT id or resume a complete
    // continuation. Reject every PIT/cursor-bearing request before any slot is
    // validated or executed, and before creating the cumulative meter.
    if batch.shared_pit.is_some()
        || batch
            .queries
            .iter()
            .any(|query| query.pit.is_some() || query.cursor.is_some())
    {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::PinnedContextRequired).into());
    }
    execute_batch_inner(
        snapshot,
        schema,
        registry,
        limits,
        batch,
        policy,
        supported,
        cancel,
        None,
        TopKDuplicateConfig::default(),
    )
}

/// Execute an accepted batch against an explicitly pinned snapshot.
///
/// The supplied [`PitHandle`] is the only snapshot authority: the request's
/// shared PIT must equal the handle id, and the snapshot is obtained from the
/// handle itself. Public continuations are process-local, expire at the supplied
/// deadline, and are validated against the issuing snapshot/query/sort.
#[allow(clippy::too_many_arguments)]
pub fn execute_batch_pinned(
    pit: &PitHandle,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    limits: SearchLimits,
    batch: &BatchQueryRequest,
    policy: &BudgetPolicy,
    supported: &CapabilitySet,
    cancel: &dyn Cancellation,
    now: Timestamp,
    cursor_deadline: Timestamp,
) -> SearchResult<BatchQueryResponse> {
    if cursor_deadline <= now {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::InvalidCursorDeadline).into());
    }
    if batch.shared_pit.as_ref() != Some(pit.id()) {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::ConflictingPit).into());
    }
    for query in &batch.queries {
        if query.pit.as_ref().is_some_and(|own| own != pit.id()) {
            return Err(QueryError::InvalidBatch(InvalidBatchReason::ConflictingPit).into());
        }
    }
    let context = PinnedBatchContext {
        pit_id: pit.id(),
        now,
        deadline: cursor_deadline,
    };
    execute_batch_inner(
        pit.snapshot().as_ref(),
        schema,
        registry,
        limits,
        batch,
        policy,
        supported,
        cancel,
        Some(context),
        TopKDuplicateConfig::default(),
    )
}

struct PinnedBatchContext<'a> {
    pit_id: &'a PitId,
    now: Timestamp,
    deadline: Timestamp,
}

#[allow(clippy::too_many_arguments)]
pub fn execute_batch_with_topk_duplicate_config(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    limits: SearchLimits,
    batch: &BatchQueryRequest,
    policy: &BudgetPolicy,
    supported: &CapabilitySet,
    cancel: &dyn Cancellation,
    duplicate_config: TopKDuplicateConfig,
) -> SearchResult<BatchQueryResponse> {
    if batch.shared_pit.is_some()
        || batch
            .queries
            .iter()
            .any(|query| query.pit.is_some() || query.cursor.is_some())
    {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::PinnedContextRequired).into());
    }
    execute_batch_inner(
        snapshot,
        schema,
        registry,
        limits,
        batch,
        policy,
        supported,
        cancel,
        None,
        duplicate_config,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_batch_pinned_with_topk_duplicate_config(
    pit: &PitHandle,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    limits: SearchLimits,
    batch: &BatchQueryRequest,
    policy: &BudgetPolicy,
    supported: &CapabilitySet,
    cancel: &dyn Cancellation,
    now: Timestamp,
    cursor_deadline: Timestamp,
    duplicate_config: TopKDuplicateConfig,
) -> SearchResult<BatchQueryResponse> {
    if cursor_deadline <= now {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::InvalidCursorDeadline).into());
    }
    if batch.shared_pit.as_ref() != Some(pit.id()) {
        return Err(QueryError::InvalidBatch(InvalidBatchReason::ConflictingPit).into());
    }
    for query in &batch.queries {
        if query.pit.as_ref().is_some_and(|own| own != pit.id()) {
            return Err(QueryError::InvalidBatch(InvalidBatchReason::ConflictingPit).into());
        }
    }
    let context = PinnedBatchContext {
        pit_id: pit.id(),
        now,
        deadline: cursor_deadline,
    };
    execute_batch_inner(
        pit.snapshot().as_ref(),
        schema,
        registry,
        limits,
        batch,
        policy,
        supported,
        cancel,
        Some(context),
        duplicate_config,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_batch_inner(
    snapshot: &ReaderSnapshot,
    schema: &Schema,
    registry: &AnalyzerRegistry,
    limits: SearchLimits,
    batch: &BatchQueryRequest,
    policy: &BudgetPolicy,
    supported: &CapabilitySet,
    cancel: &dyn Cancellation,
    context: Option<PinnedBatchContext<'_>>,
    duplicate_config: TopKDuplicateConfig,
) -> SearchResult<BatchQueryResponse> {
    batch.validate_envelope_with_policy(policy)?;
    // Resolve authoritative ceilings from policy for every batch-metric kind.
    // An absent policy ceiling is a typed error, never "unlimited".
    let work_limit = policy.effective(
        BudgetKind::BatchAggregate,
        batch.budget.limits.get(BudgetKind::BatchAggregate),
    )?;
    let memory_limit = policy.effective(
        BudgetKind::BatchMemoryBytes,
        batch.budget.limits.get(BudgetKind::BatchMemoryBytes),
    )?;
    let response_limit = policy.effective(
        BudgetKind::BatchResponseBytes,
        batch.budget.limits.get(BudgetKind::BatchResponseBytes),
    )?;
    let mut meter = BatchExecutionMeter::new(work_limit, memory_limit, response_limit);
    let searcher = UnifiedSearcher::new(snapshot, schema, registry, limits)
        .with_topk_duplicate_config(duplicate_config);
    let mut outcomes = Vec::with_capacity(batch.queries.len());
    for query in &batch.queries {
        if cancel.is_cancelled() {
            outcomes.push(PerQueryOutcome::Failure(QueryError::Cancelled {
                reason: CancelReason::ClientCancellation,
            }));
            continue;
        }
        let validation = match context.as_ref() {
            Some(context) => query.validate_pinned(schema, supported, context.pit_id),
            None => query.validate(schema, supported),
        };
        if let Err(error) = validation {
            outcomes.push(PerQueryOutcome::Failure(error));
            continue;
        }
        match execute_slot(&searcher, query, cancel, &mut meter, context.as_ref()) {
            Ok((response, retained)) => {
                let cursor_bytes = match response.next_cursor.as_ref() {
                    Some(cursor) => match cursor_logical_bytes(cursor) {
                        Some(bytes) => bytes,
                        None => {
                            let _ = meter.memory.release_memory(retained);
                            outcomes.push(PerQueryOutcome::Failure(QueryError::BudgetExceeded {
                                kind: BudgetKind::BatchMemoryBytes,
                            }));
                            continue;
                        }
                    },
                    None => 0,
                };
                let bytes = match response_bytes(&response) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        let _ = meter.memory.release_memory(retained);
                        outcomes.push(PerQueryOutcome::Failure(to_query_error(
                            error.to_search_error(),
                        )));
                        continue;
                    }
                };
                // The slot already retained the projected response bytes in the
                // shared memory meter via `finish_success`; cursor payload memory
                // is retained alongside it and charged exactly once here.
                if let Err(error) = meter.memory.commit_reserve(cursor_bytes) {
                    let _ = meter.memory.release_memory(retained);
                    outcomes.push(PerQueryOutcome::Failure(QueryError::BudgetExceeded {
                        kind: error.kind,
                    }));
                    continue;
                }
                // Charge the cumulative response budget once, after the actual
                // public response size (including any cursor) is known.
                if let Err(error) = meter.response.charge_response(bytes) {
                    let _ = meter.memory.release_memory(cursor_bytes);
                    let _ = meter.memory.release_memory(retained);
                    outcomes.push(PerQueryOutcome::Failure(QueryError::BudgetExceeded {
                        kind: error.kind,
                    }));
                    continue;
                }
                outcomes.push(PerQueryOutcome::Success(response));
            }
            Err(error) => outcomes.push(PerQueryOutcome::Failure(to_query_error(error))),
        }
    }
    BatchQueryResponse::from_outcomes_for(batch, outcomes).map_err(SearchError::from)
}

/// Deterministic logical size of an aggregation payload. Returns `None` on
/// checked-arithmetic overflow; callers map that to their typed budget error.
pub(crate) fn aggregation_result_bytes(result: &AggregationResult) -> Option<u64> {
    let mut bytes: u64 = 32;
    for group in &result.groups {
        let mut group_bytes = 16u64.checked_add(group.key.len() as u64)?;
        group_bytes = group_bytes.checked_add(8)?;
        for component in &group.components {
            let component_bytes = match component {
                AggregationGroupValue::Missing(_) | AggregationGroupValue::Null(_) => 16,
                AggregationGroupValue::Value(value) => {
                    16u64.checked_add(value.approx_size() as u64)?
                }
            };
            group_bytes = group_bytes.checked_add(component_bytes)?;
        }
        group_bytes = group_bytes.checked_add(8)?;
        for metric in &group.metrics {
            let metric_bytes = match metric {
                AggregationMetricValue::Count(_) | AggregationMetricValue::ExactDistinct(_) => 16,
                AggregationMetricValue::Sum(value) => match value {
                    ContractNumericAggregate::Signed(_)
                    | ContractNumericAggregate::Unsigned(_)
                    | ContractNumericAggregate::Float(_) => 32,
                },
                AggregationMetricValue::Min(value) | AggregationMetricValue::Max(value) => 16u64
                    .checked_add(value.as_ref().map_or(0, |value| value.approx_size() as u64))?,
                AggregationMetricValue::Avg(_) => 16,
            };
            group_bytes = group_bytes.checked_add(metric_bytes)?;
        }
        group_bytes = group_bytes.checked_add(8)?;
        if let Some(frequencies) = &group.frequencies {
            for entry in frequencies {
                group_bytes = group_bytes
                    .checked_add(16)?
                    .checked_add(entry.value.approx_size() as u64)?;
            }
        }
        bytes = bytes.checked_add(group_bytes)?;
    }
    Some(bytes)
}

/// Deterministic logical size of one successful slot response.
///
/// Fixed per-slot/per-hit overhead, key bytes, score presence, the full
/// five-state projected field payload and any public continuation payload.
fn response_bytes(response: &SearchResponse) -> Result<u64, BatchMeterError> {
    let response_overflow = || BatchMeterError {
        kind: BudgetKind::BatchResponseBytes,
        limit: 0,
        requested: u64::MAX,
    };
    let mut bytes: u64 = 32;
    for hit in &response.hits {
        let mut hit_bytes = 24u64
            .checked_add(hit.key.as_str().len() as u64)
            .and_then(|value| value.checked_add(8))
            .ok_or_else(response_overflow)?;
        for (name, values) in &hit.fields {
            hit_bytes = hit_bytes
                .checked_add(projected_field_bytes(name, values))
                .ok_or_else(response_overflow)?;
        }
        bytes = bytes.checked_add(hit_bytes).ok_or_else(response_overflow)?;
    }
    if let Some(aggregation) = &response.aggregation {
        bytes = bytes
            .checked_add(aggregation_result_bytes(aggregation).ok_or_else(response_overflow)?)
            .ok_or_else(response_overflow)?;
    }
    if let Some(cursor) = &response.next_cursor {
        bytes = bytes
            .checked_add(cursor_logical_bytes(cursor).ok_or_else(response_overflow)?)
            .ok_or_else(response_overflow)?;
    }
    Ok(bytes)
}

fn execute_slot(
    searcher: &UnifiedSearcher<'_>,
    query: &QueryRequest,
    cancel: &dyn Cancellation,
    meter: &mut BatchExecutionMeter,
    context: Option<&PinnedBatchContext<'_>>,
) -> SearchResult<(SearchResponse, u64)> {
    let mut after = None;
    let mut expiry = None;
    if let Some(context) = context {
        expiry = Some(context.deadline);
        if let Some(cursor) = &query.cursor {
            cursor.validate(context.pit_id, &query.sort, context.now)?;
            // A renewed page deadline may never extend the incoming cursor.
            let previous = cursor.expires_at();
            if previous < context.deadline {
                expiry = Some(previous);
            }
            after = Some(to_unified(cursor)?);
        }
    }
    let request = UnifiedRequest {
        query: query.query.clone(),
        sort: query.sort.clone(),
        top_k: query.top_k,
        projection: query.projection.clone(),
        after,
        demand: query.demand,
    };
    let (response, retained) = searcher.search_with_batch_aggregation_retained(
        &request,
        query.aggregation.as_ref(),
        &query.budgets,
        cancel,
        meter,
    )?;
    let next_cursor = match (context, response.next_cursor.as_ref(), expiry) {
        (Some(context), Some(internal), Some(expiry)) => {
            match to_public(internal, context.pit_id, &query.sort, expiry) {
                Ok(cursor) => Some(cursor),
                Err(error) => {
                    let _ = meter.memory.release_memory(retained);
                    return Err(error);
                }
            }
        }
        _ => None,
    };
    Ok((
        SearchResponse {
            hits: response.hits.iter().map(project_hit).collect(),
            total_hits: response.total_hits,
            next_cursor,
            aggregation: response.aggregation,
        },
        retained,
    ))
}

/// Map an internal search failure onto the contract per-slot error, preserving
/// an already-typed contract error and wrapping execution failures.
fn to_query_error(error: SearchError) -> QueryError {
    match error {
        SearchError::Query(query) => query,
        SearchError::Cancelled => QueryError::Cancelled {
            reason: CancelReason::ClientCancellation,
        },
        SearchError::ResourceLimit { .. } => QueryError::ExecutionFailure {
            reason: "query_resource_limit",
        },
        SearchError::UnsupportedOperator { operator } => {
            QueryError::InvalidQuery(InvalidQueryReason::UnsupportedOperator {
                field: String::new(),
                operator,
            })
        }
        SearchError::Analysis(_) => QueryError::ExecutionFailure {
            reason: "analysis_failure",
        },
        SearchError::Segment(_) => QueryError::ExecutionFailure {
            reason: "segment_read_failure",
        },
        SearchError::Index(_) => QueryError::ExecutionFailure {
            reason: "index_read_failure",
        },
        SearchError::CorruptIndex { .. } => QueryError::ExecutionFailure {
            reason: "corrupt_index",
        },
        SearchError::InvalidScore { .. } => QueryError::ExecutionFailure {
            reason: "invalid_score",
        },
    }
}

/// Preserve an internal five-state projection exactly in the contract hit.
fn project_hit(hit: &ProjectedHit) -> SearchHit {
    SearchHit {
        key: hit.key.clone(),
        score: hit.score.map(|score| score as f32),
        fields: hit.fields.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::aggregation::{Aggregate, Aggregation};
    use crate::contract::batch::BatchBudget;
    use crate::contract::budget::Budgets;
    use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
    use crate::contract::query::Query;
    use crate::contract::result::{
        Cursor, MissingValuePosition, Projection, QueryDemand, Sort, SortDirection, SortField, TopK,
    };
    use crate::contract::schema::{FieldDefinition, FieldOptions};
    use crate::contract::value::FieldType;
    use crate::contract::value::FieldValue;
    use crate::index::{Index, IndexLimits};
    use crate::storage::{Directory, MemoryDirectory};
    use std::sync::Arc;

    #[test]
    fn project_hit_preserves_all_five_states() {
        let hit = ProjectedHit {
            key: DocumentKey::new("k").unwrap(),
            score: None,
            fields: vec![
                ("a".into(), FieldValues::Absent),
                ("b".into(), FieldValues::ExplicitNull),
                ("c".into(), FieldValues::Empty),
                ("d".into(), FieldValues::Single(FieldValue::I64(1))),
                (
                    "e".into(),
                    FieldValues::Multi(vec![FieldValue::I64(1), FieldValue::I64(2)]),
                ),
            ],
        };
        let projected = project_hit(&hit);
        assert_eq!(projected.fields, hit.fields);
        assert_eq!(projected.fields.len(), 5);
    }

    #[test]
    fn error_mapping_preserves_contract_errors() {
        let typed =
            QueryError::InvalidQuery(InvalidQueryReason::UnknownField { field: "x".into() });
        assert_eq!(to_query_error(SearchError::Query(typed.clone())), typed);
        assert!(matches!(
            to_query_error(SearchError::Cancelled),
            QueryError::Cancelled {
                reason: CancelReason::ClientCancellation
            }
        ));
        assert!(matches!(
            to_query_error(SearchError::ResourceLimit {
                limit: 1,
                requested: 2
            }),
            QueryError::ExecutionFailure {
                reason: "query_resource_limit"
            }
        ));
        assert!(matches!(
            to_query_error(SearchError::CorruptIndex { detail: "x".into() }),
            QueryError::ExecutionFailure {
                reason: "corrupt_index"
            }
        ));
    }

    #[test]
    fn response_bytes_are_cumulative_and_checked() {
        let mut meter = BatchExecutionMeter::new(100, 1_000, 100);
        let hit = crate::contract::batch::SearchHit {
            key: DocumentKey::new("a").unwrap(),
            score: None,
            fields: Vec::new(),
        };
        let response = SearchResponse {
            hits: vec![hit],
            total_hits: 1,
            next_cursor: None,
            aggregation: None,
        };
        let bytes = response_bytes(&response).unwrap();
        assert!(meter.response.charge_response(bytes).is_ok());
        // The cumulative meter is not reset: a second slot exceeds 100.
        assert!(meter.response.charge_response(bytes).is_err());
    }

    fn perf07d_batch_schema() -> Schema {
        Schema::new(
            vec![
                FieldDefinition::new(
                    "body",
                    FieldType::Text,
                    Cardinality::Single,
                    FieldOptions::indexed_stored(),
                )
                .with_analyzer("standard_folded"),
                FieldDefinition::new(
                    "doc_id",
                    FieldType::Keyword,
                    Cardinality::Single,
                    FieldOptions::new(false, true, true),
                )
                .with_normalizer("keyword"),
                FieldDefinition::new(
                    "n",
                    FieldType::I64,
                    Cardinality::Single,
                    FieldOptions::new(false, true, true),
                ),
            ],
            None,
        )
        .expect("schema")
    }

    fn perf07d_batch_document(index: usize) -> Document {
        let key = format!("doc{index:06}");
        let mut document = Document::new(DocumentKey::new(key.clone()).expect("key"));
        document
            .insert(
                "body",
                FieldValues::Single(FieldValue::Text(if index.is_multiple_of(2) {
                    "alpha beta".to_owned()
                } else {
                    "gamma delta".to_owned()
                })),
            )
            .expect("body");
        document
            .insert("doc_id", FieldValues::Single(FieldValue::Keyword(key)))
            .expect("doc_id");
        document
            .insert("n", FieldValues::Single(FieldValue::I64(index as i64)))
            .expect("n");
        document
    }

    fn perf07d_batch_fixture() -> (Arc<dyn Directory>, Schema, AnalyzerRegistry, Index) {
        let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
        let schema = perf07d_batch_schema();
        let registry = AnalyzerRegistry::builtin();
        let limits = IndexLimits::new()
            .with_max_pending_docs(100_000)
            .with_max_pending_bytes(64 * 1024 * 1024);
        {
            let index = Index::create_with_limits(
                Arc::clone(&directory),
                schema.clone(),
                registry.clone(),
                limits,
            )
            .expect("create");
            for (start, end) in [(0usize, 10usize), (10, 20)] {
                let mut writer = index.writer().expect("writer");
                for position in start..end {
                    writer
                        .insert(perf07d_batch_document(position))
                        .expect("insert");
                }
                writer.commit().expect("commit");
            }
        }
        let index = Index::open_existing(Arc::clone(&directory), schema.clone(), registry.clone())
            .expect("reopen");
        (directory, schema, registry, index)
    }

    fn perf07d_batch_sort() -> Sort {
        let mut field = SortField::new("doc_id", SortDirection::Asc);
        field.missing = MissingValuePosition::Last;
        Sort::new(vec![field])
    }

    fn perf07d_batch_projection() -> Projection {
        Projection::Fields(vec!["doc_id".to_owned(), "body".to_owned(), "n".to_owned()])
    }

    fn perf07d_batch_term() -> Query {
        Query::Term {
            field: "body".to_owned(),
            value: FieldValue::Text("alpha".to_owned()),
        }
    }

    fn perf07d_batch_requests() -> Vec<QueryRequest> {
        let mut legacy = QueryRequest::new(perf07d_batch_term());
        legacy.sort = perf07d_batch_sort();
        legacy.top_k = TopK::new(3).expect("top-k");
        legacy.projection = perf07d_batch_projection();
        let mut no_scores = legacy.clone();
        no_scores.demand = QueryDemand::NoScores;
        let mut count = QueryRequest::count_only(perf07d_batch_term());
        count.aggregation = Some(Aggregation {
            aggregates: vec![Aggregate::count()],
            ..Aggregation::default()
        });
        let mut invalid = QueryRequest::new(perf07d_batch_term());
        invalid.demand = QueryDemand::NoScores;
        vec![
            legacy,
            no_scores,
            count,
            invalid,
            QueryRequest::count_only(Query::MatchAll),
        ]
    }

    fn perf07d_batch_limits(response_limit: u64) -> Budgets {
        Budgets::new()
            .with(BudgetKind::QueriesPerBatch, 64)
            .expect("queries")
            .with(BudgetKind::BatchAggregate, 1u64 << 32)
            .expect("aggregate")
            .with(BudgetKind::BatchMemoryBytes, 1u64 << 30)
            .expect("memory")
            .with(BudgetKind::BatchResponseBytes, response_limit)
            .expect("response")
    }

    fn perf07d_batch_policy(response_limit: u64) -> BudgetPolicy {
        let limits = perf07d_batch_limits(response_limit);
        BudgetPolicy::new(limits, Budgets::new(), Budgets::new(), Budgets::new())
    }

    fn perf07d_batch_request(
        requests: Vec<QueryRequest>,
        response_limit: u64,
    ) -> BatchQueryRequest {
        BatchQueryRequest::new(
            requests,
            None,
            BatchBudget::new(64).with_limits(perf07d_batch_limits(response_limit)),
        )
    }

    fn perf07d_batch_run(
        index: &Index,
        requests: Vec<QueryRequest>,
        response_limit: u64,
    ) -> BatchQueryResponse {
        let schema = perf07d_batch_schema();
        let registry = AnalyzerRegistry::builtin();
        let snapshot = index.snapshot();
        execute_batch(
            &snapshot,
            &schema,
            &registry,
            SearchLimits::default(),
            &perf07d_batch_request(requests, response_limit),
            &perf07d_batch_policy(response_limit),
            &CapabilitySet::new(),
            &crate::analysis::NeverCancel,
        )
        .expect("batch")
    }

    fn perf07d_batch_verify(response: &BatchQueryResponse, response_limit: u64, r: u64) {
        assert!(response.slot(5).is_none(), "exactly five slots");
        // Independent f64 scalar oracle, rounded only at the public f32 boundary.
        let live_docs = 20u64;
        let document_frequency = 10u64;
        let tf = 1u64;
        let document_length = 2u64;
        let avg_length = 2.0_f64;
        let n = live_docs as f64;
        let df = document_frequency as f64;
        let frequency = tf as f64;
        let length = document_length as f64;
        let scalar = (1.0_f64 + (n - df + 0.5) / (df + 0.5)).ln() * (frequency * (1.2 + 1.0))
            / (frequency + 1.2 * (1.0 - 0.75 + 0.75 * length / avg_length));
        assert_eq!((scalar as f32).to_bits(), 0x3f31_7218);
        match response.slot(0).expect("slot 0") {
            PerQueryOutcome::Success(hit) => {
                assert_eq!(hit.total_hits, 10);
                assert_eq!(
                    hit.hits
                        .iter()
                        .map(|hit| hit.key.as_str())
                        .collect::<Vec<_>>(),
                    vec!["doc000000", "doc000002", "doc000004"]
                );
                for (rank, expected) in ["doc000000", "doc000002", "doc000004"].iter().enumerate() {
                    let item = &hit.hits[rank];
                    assert_eq!(item.key.as_str(), *expected);
                    assert_eq!(
                        item.fields,
                        vec![
                            (
                                "doc_id".to_owned(),
                                FieldValues::Single(FieldValue::Keyword((*expected).to_owned()))
                            ),
                            (
                                "body".to_owned(),
                                FieldValues::Single(FieldValue::Text("alpha beta".to_owned()))
                            ),
                            (
                                "n".to_owned(),
                                FieldValues::Single(FieldValue::I64([0i64, 2, 4][rank]))
                            ),
                        ]
                    );
                    assert_eq!(
                        item.score.expect("legacy score").to_bits(),
                        0x3f31_7218,
                        "legacy public f32 score"
                    );
                }
                assert!(hit.next_cursor.is_none());
                assert!(hit.aggregation.is_none());
            }
            other => panic!("slot 0: {other:?}"),
        }
        match response.slot(1).expect("slot 1") {
            PerQueryOutcome::Success(hit) => {
                assert_eq!(hit.total_hits, 10);
                assert_eq!(
                    hit.hits
                        .iter()
                        .map(|hit| hit.key.as_str())
                        .collect::<Vec<_>>(),
                    vec!["doc000000", "doc000002", "doc000004"]
                );
                for (rank, expected) in ["doc000000", "doc000002", "doc000004"].iter().enumerate() {
                    let item = &hit.hits[rank];
                    assert_eq!(item.key.as_str(), *expected);
                    assert_eq!(
                        item.fields,
                        vec![
                            (
                                "doc_id".to_owned(),
                                FieldValues::Single(FieldValue::Keyword((*expected).to_owned()))
                            ),
                            (
                                "body".to_owned(),
                                FieldValues::Single(FieldValue::Text("alpha beta".to_owned()))
                            ),
                            (
                                "n".to_owned(),
                                FieldValues::Single(FieldValue::I64([0i64, 2, 4][rank]))
                            ),
                        ]
                    );
                    assert_eq!(item.score, None, "no-score slot1 rank {rank}");
                }
                assert!(hit.next_cursor.is_none());
                assert!(hit.aggregation.is_none());
            }
            other => panic!("slot 1: {other:?}"),
        }
        match response.slot(2).expect("slot 2") {
            PerQueryOutcome::Success(hit) => {
                assert_eq!(hit.total_hits, 10);
                assert!(hit.hits.is_empty());
                assert!(hit.next_cursor.is_none());
                let aggregation = hit.aggregation.as_ref().expect("count aggregation");
                assert_eq!(aggregation.groups.len(), 1);
                assert_eq!(aggregation.groups[0].key, vec![0]);
                assert!(aggregation.groups[0].components.is_empty());
                assert!(aggregation.groups[0].frequencies.is_none());
                assert_eq!(
                    aggregation.groups[0].metrics,
                    vec![crate::contract::aggregation::AggregationMetricValue::Count(
                        10
                    )]
                );
            }
            other => panic!("slot 2: {other:?}"),
        }
        match response.slot(3).expect("slot 3") {
            PerQueryOutcome::Failure(QueryError::InvalidQuery(
                InvalidQueryReason::InvalidDemandCombination { reason },
            )) => {
                assert_eq!(
                    *reason,
                    "no-scores requires an explicit sort for positive lexical queries"
                );
            }
            other => panic!("slot 3: {other:?}"),
        }
        if response_limit == r - 1 {
            assert!(matches!(
                response.slot(4),
                Some(PerQueryOutcome::Failure(QueryError::BudgetExceeded {
                    kind: BudgetKind::BatchResponseBytes
                }))
            ));
        } else {
            match response.slot(4).expect("slot 4") {
                PerQueryOutcome::Success(hit) => {
                    assert_eq!(hit.total_hits, 20);
                    assert!(hit.hits.is_empty());
                    assert!(hit.next_cursor.is_none());
                    assert!(hit.aggregation.is_none());
                }
                other => panic!("slot 4: {other:?}"),
            }
        }
    }

    #[test]
    fn perf07d_b01_mixed_demands_and_slot_memory() {
        let (_directory, _schema, _registry, index) = perf07d_batch_fixture();
        let f = std::mem::size_of::<FieldValues>() as u64;
        let r = 1747 + 18 * f;
        let high = 1_000_000_000u64;
        let per_hit = 255 + 3 * f;
        let per_scored_slot = 797 + 9 * f;
        assert_eq!(per_scored_slot, 3 * per_hit + 32);
        assert_eq!(r, 2 * per_scored_slot + 121 + 32);
        eprintln!(
            "PERF07D B01 F={f} per_hit={per_hit} slot_bytes={per_scored_slot} count_aggregate_bytes=121 R={r}"
        );
        let control = perf07d_batch_run(&index, perf07d_batch_requests(), high);
        perf07d_batch_verify(&control, high, r);
        let exact = perf07d_batch_run(&index, perf07d_batch_requests(), r);
        perf07d_batch_verify(&exact, r, r);
        let below = perf07d_batch_run(&index, perf07d_batch_requests(), r - 1);
        perf07d_batch_verify(&below, r - 1, r);
        let recovered = perf07d_batch_run(&index, perf07d_batch_requests(), high);
        perf07d_batch_verify(&recovered, high, r);
        eprintln!(
            "PERF07D B01 public_batches=4 slots_per_batch=5 response_limits=[high,{r},{},high] expected_slot4=[ok,ok,budget,ok]",
            r - 1
        );

        let schema = perf07d_batch_schema();
        let registry = AnalyzerRegistry::builtin();
        let snapshot = index.snapshot();
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let requests = [
            {
                let mut request = QueryRequest::new(perf07d_batch_term());
                request.sort = perf07d_batch_sort();
                request.top_k = TopK::new(3).expect("top-k");
                request.projection = perf07d_batch_projection();
                request.demand = QueryDemand::NoScores;
                request
            },
            {
                let mut request = QueryRequest::count_only(perf07d_batch_term());
                request.aggregation = Some(Aggregation {
                    aggregates: vec![Aggregate::count()],
                    ..Aggregation::default()
                });
                request
            },
        ];
        for (label, request, expected_retained) in [
            ("no-scores", &requests[0], per_scored_slot),
            ("count-with-aggregate", &requests[1], 121u64),
        ] {
            let mut meter = BatchExecutionMeter::new(high, high, high);
            let before = meter.memory.current();
            assert_eq!(before, 0, "{label}: initial memory");
            crate::search::score::perf07d_observation::reset();
            crate::search::score::idf_observation::reset();
            crate::search::score::c3_score_observation::reset();
            let (response, retained) = execute_slot(
                &searcher,
                request,
                &crate::analysis::NeverCancel,
                &mut meter,
                None,
            )
            .expect("private successful slot");
            assert_eq!(
                retained, expected_retained,
                "{label}: independent byte oracle"
            );
            assert_eq!(meter.memory.current() - before, expected_retained);
            assert_eq!(response_bytes(&response).expect("size"), expected_retained);
            assert_eq!(
                crate::search::score::perf07d_observation::score_activity(),
                (0, 0, 0, 0, 0, 0, 0),
                "{label}: no-score work"
            );
            assert_eq!(response.total_hits, 10);
            match label {
                "no-scores" => {
                    assert_eq!(
                        response
                            .hits
                            .iter()
                            .map(|hit| hit.key.as_str())
                            .collect::<Vec<_>>(),
                        vec!["doc000000", "doc000002", "doc000004"]
                    );
                    for (rank, hit) in response.hits.iter().enumerate() {
                        let key = ["doc000000", "doc000002", "doc000004"][rank];
                        assert_eq!(
                            hit.fields,
                            vec![
                                (
                                    "doc_id".to_owned(),
                                    FieldValues::Single(FieldValue::Keyword(key.to_owned()))
                                ),
                                (
                                    "body".to_owned(),
                                    FieldValues::Single(FieldValue::Text("alpha beta".to_owned()))
                                ),
                                (
                                    "n".to_owned(),
                                    FieldValues::Single(FieldValue::I64([0i64, 2, 4][rank]))
                                ),
                            ]
                        );
                        assert_eq!(hit.score, None);
                    }
                    assert!(response.next_cursor.is_none());
                    assert!(response.aggregation.is_none());
                }
                "count-with-aggregate" => {
                    assert!(response.hits.is_empty());
                    assert!(response.next_cursor.is_none());
                    let aggregation = response.aggregation.as_ref().expect("private aggregation");
                    assert_eq!(aggregation.groups.len(), 1);
                    assert_eq!(aggregation.groups[0].key, vec![0]);
                    assert!(aggregation.groups[0].components.is_empty());
                    assert_eq!(
                        aggregation.groups[0].metrics,
                        vec![crate::contract::aggregation::AggregationMetricValue::Count(
                            10
                        )]
                    );
                    assert!(aggregation.groups[0].frequencies.is_none());
                }
                _ => unreachable!(),
            }
            eprintln!("PERF07D B01 private={label} retained={retained}");
            meter.memory.release_memory(retained).expect("release");
            assert_eq!(meter.memory.current(), 0, "{label}: no retained bytes");
        }

        // Invalid positive lexical NoScores request: rejection retains nothing.
        let mut invalid = QueryRequest::new(perf07d_batch_term());
        invalid.demand = QueryDemand::NoScores;
        let mut meter = BatchExecutionMeter::new(high, high, high);
        let before = meter.memory.current();
        assert_eq!(before, 0);
        match execute_slot(
            &searcher,
            &invalid,
            &crate::analysis::NeverCancel,
            &mut meter,
            None,
        ) {
            Err(SearchError::Query(QueryError::InvalidQuery(
                InvalidQueryReason::InvalidDemandCombination { reason },
            ))) => {
                assert_eq!(
                    reason,
                    "no-scores requires an explicit sort for positive lexical queries"
                );
            }
            other => panic!("private invalid-demand error: {other:?}"),
        }
        assert_eq!(meter.memory.current(), before);
        eprintln!("PERF07D B01 private=invalid-demand retained=0");
    }

    fn perf07d_pinned(
        pit: &PitHandle,
        schema: &Schema,
        registry: &AnalyzerRegistry,
        policy: &BudgetPolicy,
        request: QueryRequest,
        cursor: Option<Cursor>,
    ) -> BatchQueryResponse {
        let mut slot = request;
        slot.cursor = cursor;
        let batch = BatchQueryRequest::new(
            vec![slot],
            Some(pit.id().clone()),
            BatchBudget::new(16).with_limits(policy.server().clone()),
        );
        execute_batch_pinned(
            pit,
            schema,
            registry,
            SearchLimits::default(),
            &batch,
            policy,
            &CapabilitySet::new(),
            &crate::analysis::NeverCancel,
            Timestamp::from_micros(1000),
            Timestamp::from_micros(10000),
        )
        .expect("pinned batch")
    }

    #[test]
    fn perf07d_b02_pinned_cursor_demand_and_budget() {
        let (directory, _schema, _registry, index) = perf07d_batch_fixture();
        let pit = index.pin().expect("pin");
        let schema = perf07d_batch_schema();
        let registry = AnalyzerRegistry::builtin();
        let policy = perf07d_batch_policy(1_000_000_000);
        let mut request = QueryRequest::new(perf07d_batch_term());
        request.sort = perf07d_batch_sort();
        request.top_k = TopK::new(3).expect("top-k");
        request.projection = perf07d_batch_projection();
        request.demand = QueryDemand::NoScores;

        let mut cursor = None;
        let mut first_no_scores_token = None;
        let mut seen = Vec::new();
        for page in 0..4 {
            let response = perf07d_pinned(
                &pit,
                &schema,
                &registry,
                &policy,
                request.clone(),
                cursor.clone(),
            );
            let hit = match response.slot(0).expect("slot") {
                PerQueryOutcome::Success(hit) => hit,
                other => panic!("page {page}: {other:?}"),
            };
            assert_eq!(hit.total_hits, 10);
            assert!(hit.hits.iter().all(|hit| hit.score.is_none()));
            seen.push(
                hit.hits
                    .iter()
                    .map(|hit| hit.key.as_str().to_owned())
                    .collect::<Vec<_>>(),
            );
            if page == 0 {
                first_no_scores_token = hit.next_cursor.clone();
            }
            cursor = hit.next_cursor.clone();
            if page < 3 {
                assert!(cursor.is_some());
            } else {
                assert!(cursor.is_none());
            }
        }
        assert_eq!(
            seen,
            vec![
                vec!["doc000000", "doc000002", "doc000004"],
                vec!["doc000006", "doc000008", "doc000010"],
                vec!["doc000012", "doc000014", "doc000016"],
                vec!["doc000018"],
            ]
        );

        let mut legacy = request.clone();
        legacy.demand = QueryDemand::Legacy;
        let legacy_page = perf07d_pinned(&pit, &schema, &registry, &policy, legacy.clone(), None);
        let legacy_token = match legacy_page.slot(0).expect("slot") {
            PerQueryOutcome::Success(hit) => hit.next_cursor.clone().expect("token"),
            other => panic!("{other:?}"),
        };
        let mut no_scores_with_legacy = request.clone();
        no_scores_with_legacy.demand = QueryDemand::NoScores;
        assert!(matches!(
            perf07d_pinned(
                &pit,
                &schema,
                &registry,
                &policy,
                no_scores_with_legacy,
                Some(legacy_token.clone())
            )
            .slot(0),
            Some(PerQueryOutcome::Failure(QueryError::InvalidQuery(
                InvalidQueryReason::CursorSortMismatch
            )))
        ));
        let no_scores_token = first_no_scores_token.expect("call-1 NoScores token");
        assert!(matches!(
            perf07d_pinned(
                &pit,
                &schema,
                &registry,
                &policy,
                legacy,
                Some(no_scores_token.clone())
            )
            .slot(0),
            Some(PerQueryOutcome::Failure(QueryError::InvalidQuery(
                InvalidQueryReason::CursorSortMismatch
            )))
        ));
        let mut count_with_token = QueryRequest::count_only(perf07d_batch_term());
        count_with_token.cursor = Some(legacy_token.clone());
        assert!(matches!(
            perf07d_pinned(
                &pit,
                &schema,
                &registry,
                &policy,
                count_with_token,
                Some(legacy_token.clone())
            )
            .slot(0),
            Some(PerQueryOutcome::Failure(QueryError::InvalidQuery(
                InvalidQueryReason::InvalidDemandCombination {
                    reason: "count-only does not accept a cursor"
                }
            )))
        ));

        {
            let mut writer = index.writer().expect("writer");
            writer
                .apply(crate::contract::document::MutationRequest::delete(
                    DocumentKey::new("doc000000").expect("key"),
                ))
                .expect("delete");
            let mut updated = perf07d_batch_document(2);
            updated
                .insert(
                    "body",
                    FieldValues::Single(FieldValue::Text("gamma delta".to_owned())),
                )
                .expect("body");
            writer
                .apply(crate::contract::document::MutationRequest::upsert(updated))
                .expect("upsert");
            writer.commit().expect("commit");
            writer.refresh().expect("refresh");
        }
        let count = QueryRequest::count_only(perf07d_batch_term());
        let held =
            match perf07d_pinned(&pit, &schema, &registry, &policy, count.clone(), None).slot(0) {
                Some(PerQueryOutcome::Success(hit)) => hit.total_hits,
                other => panic!("held: {other:?}"),
            };
        assert_eq!(held, 10);
        let fresh_index =
            Index::open_existing(Arc::clone(&directory), schema.clone(), registry.clone())
                .expect("fresh opener");
        let fresh_pit = fresh_index.pin().expect("fresh pin");
        let fresh =
            match perf07d_pinned(&fresh_pit, &schema, &registry, &policy, count, None).slot(0) {
                Some(PerQueryOutcome::Success(hit)) => {
                    assert!(hit.hits.is_empty());
                    assert!(hit.next_cursor.is_none());
                    hit.total_hits
                }
                other => panic!("fresh: {other:?}"),
            };
        assert_eq!(fresh, 8);

        // Old first-page token against the fresh PIT: the shared PIT mismatch
        // wins before cursor shape validation.
        let mut old_token_request = request.clone();
        old_token_request.demand = QueryDemand::NoScores;
        assert!(matches!(
            perf07d_pinned(
                &fresh_pit,
                &schema,
                &registry,
                &policy,
                old_token_request,
                Some(no_scores_token)
            )
            .slot(0),
            Some(PerQueryOutcome::Failure(QueryError::InvalidQuery(
                InvalidQueryReason::CursorPitMismatch
            )))
        ));
    }
}

#[cfg(test)]
mod perf07e_q06 {
    //! PERF-07-E Q06: batch slot errors, aggregation and retained accounting.

    use std::sync::Arc;

    use super::*;
    use crate::analysis::{AnalyzerRegistry, NeverCancel};
    use crate::contract::document::{Cardinality, Document, DocumentKey, FieldValues};
    use crate::contract::query::Query;
    use crate::contract::schema::{FieldDefinition, FieldOptions, PostingsDetail, Schema};
    use crate::contract::value::{FieldType, FieldValue};
    use crate::contract::{
        Aggregate, Aggregation, BatchBudget, BudgetPolicy, Budgets, CapabilitySet, Projection,
        QueryDemand, Sort, SortDirection, SortField, TopK,
    };
    use crate::index::Index;
    use crate::segment::value as segment_value_marker;
    use crate::storage::{Directory, MemoryDirectory};

    fn registry() -> AnalyzerRegistry {
        AnalyzerRegistry::builtin()
    }

    /// Independent BM25 contribution for the six-document unit corpus.
    fn bm25_oracle(tf: u64, dl: u64) -> f64 {
        let n = 6.0_f64;
        let df = 3.0_f64;
        let avgdl = 12.0_f64 / n;
        let idf = (1.0_f64 + (n - df + 0.5) / (df + 0.5)).ln();
        let tf = tf as f64;
        let dl = dl as f64;
        0.0_f64 + (idf * (tf * (1.2 + 1.0)) / (tf + 1.2 * (1.0 - 0.75 + 0.75 * dl / avgdl)))
    }

    fn schema() -> Schema {
        Schema::new(
            vec![
                FieldDefinition::new(
                    "d",
                    FieldType::Text,
                    Cardinality::Multi,
                    FieldOptions::new(true, true, false),
                )
                .with_analyzer("standard_folded")
                .with_postings_detail(PostingsDetail::Docs),
                FieldDefinition::new(
                    "f",
                    FieldType::Text,
                    Cardinality::Multi,
                    FieldOptions::new(true, true, false),
                )
                .with_analyzer("standard_folded")
                .with_postings_detail(PostingsDetail::DocsAndFreqs),
                FieldDefinition::new(
                    "n",
                    FieldType::I64,
                    Cardinality::Single,
                    FieldOptions::new(false, true, true),
                ),
                FieldDefinition::new(
                    "p",
                    FieldType::Text,
                    Cardinality::Multi,
                    FieldOptions::new(true, true, false),
                )
                .with_analyzer("standard_folded")
                .with_postings_detail(PostingsDetail::Positions),
            ],
            None,
        )
        .expect("schema")
    }

    fn document(key_value: &str, values: Option<&[&str]>, n: i64) -> Document {
        let mut document = Document::new(DocumentKey::new(key_value).expect("key"));
        for field in ["d", "f", "p"] {
            let state = match values {
                None => FieldValues::Absent,
                Some([]) => FieldValues::Empty,
                Some(items) => FieldValues::Multi(
                    items
                        .iter()
                        .map(|item| FieldValue::Text((*item).to_owned()))
                        .collect(),
                ),
            };
            document.insert(field, state).expect("lexical");
        }
        document
            .insert("n", FieldValues::Single(FieldValue::I64(n)))
            .expect("n");
        document
    }

    fn corpus() -> (Arc<dyn Directory>, Arc<crate::index::ReaderSnapshot>) {
        let directory: Arc<dyn Directory> = Arc::new(MemoryDirectory::new());
        let index = Index::create(Arc::clone(&directory), schema(), registry()).expect("create");
        let mut writer = index.writer().expect("writer");
        for document in [
            document("a", Some(&["alpha alpha beta"]), 30),
            document("b", Some(&["alpha gamma"]), 10),
            document("c", Some(&["beta gamma gamma"]), 20),
            document("d", Some(&["alpha beta", "gamma alpha"]), 10),
            document("e", None, 40),
            document("f", Some(&[]), 50),
        ] {
            writer.insert(document).expect("insert");
        }
        writer.commit().expect("commit");
        let snapshot = writer.reader();
        (directory, snapshot)
    }

    fn numeric_sort() -> Sort {
        Sort::new(vec![SortField::new("n", SortDirection::Asc)])
    }

    fn fields_projection() -> Projection {
        Projection::Fields(vec![
            "d".to_owned(),
            "f".to_owned(),
            "n".to_owned(),
            "p".to_owned(),
        ])
    }

    fn term(field: &str, value: &str) -> Query {
        Query::Term {
            field: field.to_owned(),
            value: FieldValue::Text(value.to_owned()),
        }
    }

    fn slot_requests() -> Vec<QueryRequest> {
        let mut no_scores_d = QueryRequest::new(term("d", "alpha"));
        no_scores_d.demand = QueryDemand::NoScores;
        no_scores_d.sort = numeric_sort();
        no_scores_d.top_k = TopK { limit: 3 };
        no_scores_d.projection = fields_projection();

        let mut legacy_d = QueryRequest::new(term("d", "alpha"));
        legacy_d.sort = numeric_sort();
        legacy_d.top_k = TopK { limit: 3 };
        legacy_d.projection = fields_projection();

        let mut legacy_f = QueryRequest::new(term("f", "alpha"));
        legacy_f.sort = numeric_sort();
        legacy_f.top_k = TopK { limit: 3 };
        legacy_f.projection = fields_projection();

        let mut count_d = QueryRequest::count_only(term("d", "alpha"));
        count_d.aggregation = Some(Aggregation {
            aggregates: vec![Aggregate::sum("n")],
            ..Aggregation::default()
        });

        let mut phrase_f = QueryRequest::count_only(Query::Phrase {
            field: "f".to_owned(),
            terms: vec!["alpha".to_owned(), "beta".to_owned()],
        });
        phrase_f.demand = QueryDemand::CountOnly;

        let mut no_scores_p = QueryRequest::new(term("p", "alpha"));
        no_scores_p.demand = QueryDemand::NoScores;
        no_scores_p.sort = numeric_sort();
        no_scores_p.top_k = TopK { limit: 3 };
        no_scores_p.projection = fields_projection();

        vec![
            no_scores_d,
            legacy_d,
            legacy_f,
            count_d,
            phrase_f,
            no_scores_p,
        ]
    }

    fn expected_fields(key: &str) -> Vec<(String, FieldValues)> {
        let (values, n) = match key {
            "b" => (vec!["alpha gamma"], 10),
            "d" => (vec!["alpha beta", "gamma alpha"], 10),
            "a" => (vec!["alpha alpha beta"], 30),
            other => panic!("unexpected Q06 key {other}"),
        };
        let lexical = FieldValues::Multi(
            values
                .into_iter()
                .map(|value| FieldValue::Text(value.to_owned()))
                .collect(),
        );
        vec![
            ("d".to_owned(), lexical.clone()),
            ("f".to_owned(), lexical.clone()),
            ("n".to_owned(), FieldValues::Single(FieldValue::I64(n))),
            ("p".to_owned(), lexical),
        ]
    }

    fn assert_slot_success(slot: usize, response: &SearchResponse) {
        assert_eq!(response.total_hits, 3, "slot {} total", slot + 1);
        assert!(response.next_cursor.is_none(), "slot {} cursor", slot + 1);
        match slot {
            0 | 2 | 5 => {
                assert!(
                    response.aggregation.is_none(),
                    "slot {} aggregation",
                    slot + 1
                );
                assert_eq!(response.hits.len(), 3, "slot {} hit count", slot + 1);
                let expected = [
                    ("b", bm25_oracle(1, 2)),
                    ("d", bm25_oracle(2, 4)),
                    ("a", bm25_oracle(2, 3)),
                ];
                for (hit, (key, score)) in response.hits.iter().zip(expected) {
                    assert_eq!(hit.key.as_str(), key, "slot {} key", slot + 1);
                    assert_eq!(
                        hit.fields,
                        expected_fields(key),
                        "slot {} key {key} complete projection",
                        slot + 1
                    );
                    if slot == 2 {
                        // The public batch contract narrows the independent f64
                        // BM25 oracle to f32 exactly once.
                        assert_eq!(
                            hit.score.expect("scored frequency slot").to_bits(),
                            (score as f32).to_bits(),
                            "slot 3 key {key}"
                        );
                    } else {
                        assert_eq!(hit.score, None, "slot {} key {key} score", slot + 1);
                    }
                }
            }
            3 => {
                assert!(response.hits.is_empty(), "CountOnly has no hits");
                let aggregation = response.aggregation.as_ref().expect("slot 4 aggregation");
                assert_eq!(aggregation.groups.len(), 1);
                assert_eq!(aggregation.groups[0].key, vec![0]);
                assert!(aggregation.groups[0].components.is_empty());
                assert_eq!(
                    aggregation.groups[0].metrics,
                    vec![crate::contract::aggregation::AggregationMetricValue::Sum(
                        crate::contract::aggregation::NumericAggregate::Signed(50)
                    )]
                );
                assert!(aggregation.groups[0].frequencies.is_none());
            }
            other => panic!("slot {} is not a successful Q06 slot", other + 1),
        }
    }

    fn assert_slot_capability_error(slot: usize, error: &QueryError) {
        let (field, required, available) = match slot {
            1 => ("d", PostingsDetail::DocsAndFreqs, PostingsDetail::Docs),
            4 => ("f", PostingsDetail::Positions, PostingsDetail::DocsAndFreqs),
            other => panic!("slot {} is not a failing Q06 slot", other + 1),
        };
        assert_eq!(
            error,
            &QueryError::InvalidQuery(InvalidQueryReason::UnsupportedPostingsDetail {
                field: field.to_owned(),
                required,
                available,
            }),
            "slot {} complete capability error",
            slot + 1
        );
    }

    #[test]
    fn perf07e_q06_batch_detail_errors_and_aggregation() {
        let (directory, snapshot) = corpus();
        let generation = snapshot.generation();
        let view = snapshot.view_ordinal();
        assert_eq!((generation, view), (Some(1), 0), "committed Q06 fixture");
        let registry = registry();
        let schema = schema();
        let requests = slot_requests();
        let batch_limits = Budgets::new()
            .with(crate::contract::budget::BudgetKind::QueriesPerBatch, 64)
            .expect("queries")
            .with(
                crate::contract::budget::BudgetKind::BatchAggregate,
                1u64 << 32,
            )
            .expect("aggregate")
            .with(
                crate::contract::budget::BudgetKind::BatchMemoryBytes,
                1u64 << 30,
            )
            .expect("memory")
            .with(
                crate::contract::budget::BudgetKind::BatchResponseBytes,
                1u64 << 30,
            )
            .expect("response");
        let policy = BudgetPolicy::new(
            batch_limits.clone(),
            Budgets::new(),
            Budgets::new(),
            Budgets::new(),
        );
        let budget = BatchBudget::new(requests.len()).with_limits(batch_limits);
        // Every slot carries the same explicit budget so no slot is limited by a
        // missing value.
        let requests: Vec<QueryRequest> = requests
            .into_iter()
            .map(|mut request| {
                request.budgets = budget.limits.clone();
                request
            })
            .collect();
        let batch = BatchQueryRequest::new(requests.clone(), None, budget);
        let response = execute_batch(
            &snapshot,
            &schema,
            &registry,
            SearchLimits::default(),
            &batch,
            &policy,
            &CapabilitySet::new(),
            &NeverCancel,
        )
        .expect("public batch");
        let results = response.results();
        assert_eq!(results.len(), 6, "six ordered slots");
        // Slots 1, 3, 6 succeed; 2 and 5 fail locally; 4 counts with aggregation.
        for slot in [0usize, 2, 3, 5] {
            match &results[slot] {
                crate::contract::batch::PerQueryOutcome::Success(success) => {
                    assert_slot_success(slot, success);
                }
                other => panic!("slot {slot} must succeed, got {other:?}"),
            }
        }
        for slot in [1usize, 4] {
            match &results[slot] {
                crate::contract::batch::PerQueryOutcome::Failure(error) => {
                    assert_slot_capability_error(slot, error);
                }
                other => panic!("slot {slot} must be a local capability error, got {other:?}"),
            }
        }
        // Response metadata is unchanged before/after the batch.
        assert_eq!(snapshot.generation(), generation);
        assert_eq!(snapshot.view_ordinal(), view);

        // ---- Private per-slot retained-amount accounting. ----
        let searcher = UnifiedSearcher::new(&snapshot, &schema, &registry, SearchLimits::default());
        let high = u64::MAX;
        let f = std::mem::size_of::<crate::contract::document::FieldValues>() as u64;
        let mut total = 0u64;
        let expected_slots: [Option<u64>; 6] = [
            Some(1103 + 12 * f),
            None,
            Some(1103 + 12 * f),
            Some(137),
            None,
            Some(1103 + 12 * f),
        ];
        for (index, request) in requests.iter().enumerate() {
            let mut meter = BatchExecutionMeter::new(high, high, high);
            let before = meter.memory.current();
            assert_eq!(before, 0);
            let result = execute_slot(&searcher, request, &NeverCancel, &mut meter, None);
            match (expected_slots[index], result) {
                (Some(expected), Ok((response, retained))) => {
                    assert_slot_success(index, &response);
                    assert_eq!(retained, expected, "slot {} retained", index + 1);
                    assert_eq!(meter.memory.current() - before, expected);
                    assert_eq!(response_bytes(&response).expect("size"), expected);
                    total += expected;
                    drop(response);
                    meter.memory.release_memory(expected).expect("release");
                    assert_eq!(meter.memory.current(), 0, "slot {} released", index + 1);
                }
                (None, Err(SearchError::Query(error))) => {
                    assert_slot_capability_error(index, &error);
                    assert_eq!(
                        meter.memory.current(),
                        0,
                        "failed slot {} retains nothing",
                        index + 1
                    );
                }
                (expected, other) => {
                    panic!("slot {}: expected {:?}, got {other:?}", index + 1, expected)
                }
            }
        }
        assert_eq!(total, 3446 + 36 * f, "combined retained bytes");
        assert_eq!(snapshot.generation(), generation, "after all private slots");
        assert_eq!(snapshot.view_ordinal(), view, "after all private slots");
        drop(snapshot);
        drop(directory);
        let _ = segment_value_marker::STATE_SINGLE;
    }
}
