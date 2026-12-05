//! Reserved cross-index selection seam (D02 §5.3, D08-owned).
//!
//! D02 deliberately does **not** implement authorization-aware index-set
//! resolution. It reserves a typed request/result shape and a trait with an
//! explicit authorization-scope parameter so a later reviewed D08 change can
//! implement it without changing catalog storage, identity or routing. Nothing
//! here grants authority, expands wildcards, or is returned by any catalog
//! method.

use std::future::Future;
use std::pin::Pin;

use super::types::{
    CatalogError, CatalogResult, CatalogView, EntryVersion, IndexId, IndexLifecycle, IndexMetadata,
    IndexName, SchemaVersion,
};

/// Maximum explicit selectors in one reserved request.
pub const MAX_INDEX_SELECTORS: usize = 32;

/// One explicit index selector. No wildcard or expansion variant exists.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IndexSelector {
    /// Select by allocated logical id.
    Id(IndexId),
    /// Select by exact logical name.
    Name(IndexName),
}

/// A validated request for at most 32 explicit index selectors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexSetRequest {
    selectors: Vec<IndexSelector>,
}

impl IndexSetRequest {
    /// Validate cardinality `1..=32` and reject exact duplicate selectors.
    ///
    /// Alias duplicates (the same index named by both id and name) are a D08
    /// policy decision and are intentionally not resolved here.
    pub fn new(mut selectors: Vec<IndexSelector>) -> CatalogResult<Self> {
        if selectors.is_empty() || selectors.len() > MAX_INDEX_SELECTORS {
            return Err(CatalogError::InvalidInput);
        }
        let mut sorted = selectors.clone();
        sorted.sort();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(CatalogError::InvalidInput);
        }
        selectors.shrink_to_fit();
        Ok(Self { selectors })
    }

    /// The explicit selectors, in caller order.
    #[must_use]
    pub fn selectors(&self) -> &[IndexSelector] {
        &self.selectors
    }
}

/// A typed reserved selection descriptor (never an authorization grant).
#[derive(Clone, Debug)]
pub struct CatalogSelection {
    view: CatalogView,
    entries: Vec<IndexMetadata>,
}

impl CatalogSelection {
    /// Validate shape only: `1..=32` strictly increasing unique ids, one
    /// cluster, entry version not ahead of the view, and no deleted/deleting
    /// entry. This is **not** an activity or authorization proof.
    pub fn new(view: CatalogView, entries: Vec<IndexMetadata>) -> CatalogResult<Self> {
        if entries.is_empty() || entries.len() > MAX_INDEX_SELECTORS {
            return Err(CatalogError::InvalidInput);
        }
        let mut previous: Option<IndexId> = None;
        for entry in &entries {
            if entry.cluster_id() != view.cluster_id() {
                return Err(CatalogError::InvalidInput);
            }
            if entry.entry_version().get() > view.catalog_version().get() {
                return Err(CatalogError::InvalidInput);
            }
            if matches!(
                entry.lifecycle(),
                IndexLifecycle::Deleted | IndexLifecycle::DeletingUnprovisioned
            ) {
                return Err(CatalogError::InvalidInput);
            }
            if let Some(prev) = previous
                && entry.index_id() <= prev
            {
                return Err(CatalogError::InvalidInput);
            }
            previous = Some(entry.index_id());
        }
        Ok(Self { view, entries })
    }

    /// The bound view.
    #[must_use]
    pub const fn view(&self) -> CatalogView {
        self.view
    }

    /// The selected metadata, ascending by [`IndexId`].
    #[must_use]
    pub fn entries(&self) -> &[IndexMetadata] {
        &self.entries
    }

    /// The entry/schema versions of a selected index, for later revalidation.
    pub fn versions(&self) -> impl Iterator<Item = (IndexId, EntryVersion, SchemaVersion)> + '_ {
        self.entries.iter().map(|entry| {
            (
                entry.index_id(),
                entry.entry_version(),
                entry.schema_version(),
            )
        })
    }
}

/// The reserved resolver trait. D02 provides **no** implementation.
pub trait IndexSetResolver {
    /// An authorization scope supplied by the caller (D08-owned).
    type AuthorizedScope: Sync;

    /// Resolve an authorized index set for one view. Reserved for D08.
    fn resolve_index_set<'a>(
        &'a mut self,
        view: &'a CatalogView,
        request: &'a IndexSetRequest,
        scope: &'a Self::AuthorizedScope,
    ) -> Pin<Box<dyn Future<Output = CatalogResult<CatalogSelection>> + Send + 'a>>;
}
