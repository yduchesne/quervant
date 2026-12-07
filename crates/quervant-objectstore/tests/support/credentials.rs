//! D04-B test-only canonical addressing and least-privilege IAM policies.
//!
//! This module is compiled only into integration-test binaries. It contains no
//! production key constructor: D04-C/F/G1 own the executable key grammar. The
//! constants here are *fixture addressing* for the credential-isolation
//! qualification and must not be reused as a production API.
//!
//! The three policies are independently attached identity policies with
//! explicit `Allow` statements only. Everything not named here is denied by the
//! provider's default-deny. No statement grants deletion, version mutation,
//! bucket administration, IAM/STS administration, object metadata mutation or
//! multipart-specific actions, and every permitted `PutObject` statement
//! requires an absent `x-amz-copy-source`.
//!
//! # Create-only condition
//!
//! ```text
//! StringEquals(s3:if-none-match, "*")
//! Null(s3:if-match, true)
//! Null(s3:x-amz-copy-source, true)
//! ```
//!
//! # Exact-token replacement condition (Authority CURRENT only)
//!
//! ```text
//! Null(s3:if-match, false)
//! Null(s3:if-none-match, true)
//! Null(s3:x-amz-copy-source, true)
//! StringLike(s3:if-match, "?*")
//! StringNotEquals(s3:if-match, ["*", "\"*\""])
//! StringNotLike(s3:if-match, ["*,*", "*\"*\"*\"*"])
//! ```
//!
//! The replacement branch permits an `If-Match` conditional PUT but forbids an
//! `If-None-Match` creation and any copy source. Combining both conditional
//! headers matches neither branch and is therefore denied.
//!
//! The string conditions are ordinary IAM string operators (an IAM glob, not a
//! hand-written parser). `StringLike` requires the header value to open and
//! close with a quote around at least one character, which also excludes weak
//! (`W/"..."`) and unquoted values because they do not begin with a quote.
//! `StringNotEquals` excludes the HTTP wildcard and a quoted lone star, and
//! `StringNotLike` excludes any comma-separated tag list and any value with a
//! third quote (an internally quoted malformed value). One quoted, nonempty,
//! exact observed ETag satisfies every condition. The provider applies the same
//! replacement rule to plain PUT and multipart completion, so neither route can
//! turn a wildcard or multi-tag condition into a pointer replacement.

#![allow(dead_code)]

use serde_json::{Value, json};

/// Root of the canonical fixture namespace.
pub const CANONICAL_ROOT: &str = "quervant/v1";

/// Returns the fixed-width, lowercase-hex cluster/index/shard identity layout
/// for one logical shard.
///
/// Callers construct values with the required widths:
/// cluster 32 hex characters, index 16 hex characters, shard 8 hex characters.
#[derive(Clone, Debug)]
pub struct Layout {
    /// Bucket holding the shard (already validated by the fixture).
    pub bucket: String,
    /// 32 lowercase hex characters.
    pub cluster: String,
    /// 16 lowercase hex characters.
    pub index: String,
    /// 8 lowercase hex characters.
    pub shard: String,
}

impl Layout {
    /// Create a layout from already-generated canonical identifiers.
    #[must_use]
    pub fn new(
        bucket: impl Into<String>,
        cluster: impl Into<String>,
        index: impl Into<String>,
        shard: impl Into<String>,
    ) -> Self {
        Self {
            bucket: bucket.into(),
            cluster: cluster.into(),
            index: index.into(),
            shard: shard.into(),
        }
    }

    /// The canonical shard root, without a trailing slash.
    #[must_use]
    pub fn shard_root(&self) -> String {
        format!(
            "{CANONICAL_ROOT}/clusters/{}/indexes/{}/shards/{}",
            self.cluster, self.index, self.shard
        )
    }

    /// Join a shard-relative key onto the canonical shard root.
    #[must_use]
    pub fn full(&self, relative: &str) -> String {
        format!("{}/{}", self.shard_root(), relative)
    }

    /// Shard-relative `authority/CURRENT` key.
    #[must_use]
    pub fn rel_current(&self) -> String {
        "authority/CURRENT".to_owned()
    }

    /// Shard-relative immutable publication-intent key.
    ///
    /// `publication_id` is the approved 128-bit operation identity.
    #[must_use]
    pub fn rel_intent(&self, generation: u64, publication_id: u128) -> String {
        format!("authority/intents/g-{generation:016x}-{publication_id:032x}.intent")
    }

    /// Shard-relative immutable committed-history key.
    #[must_use]
    pub fn rel_history(&self, generation: u64) -> String {
        format!("authority/history/g-{generation:016x}.commit")
    }

    /// Shard-relative generation-plus-digest manifest key.
    #[must_use]
    pub fn rel_manifest(&self, generation: u64, digest: &str) -> String {
        format!("data/index/manifests/g-{generation:016x}-{digest}.manifest")
    }

    /// Shard-relative content-addressed segment key.
    #[must_use]
    pub fn rel_segment(&self, digest: &str) -> String {
        format!("data/index/segments/{digest}.seg")
    }

    /// Shard-relative content-addressed mutation-state key.
    #[must_use]
    pub fn rel_state(&self, digest: &str) -> String {
        format!("data/index/state/{digest}.state")
    }

    /// Exact S3 object ARN for a shard-relative key.
    #[must_use]
    pub fn arn_object(&self, relative: &str) -> String {
        format!("arn:aws:s3:::{}/{}", self.bucket, self.full(relative))
    }

    /// Exact S3 object ARN pattern for a shard-relative object prefix.
    ///
    /// The wildcard is confined to the named canonical prefix; it never
    /// expands to another shard, cluster, bucket or non-data object.
    #[must_use]
    pub fn arn_prefix(&self, relative_prefix: &str) -> String {
        format!(
            "arn:aws:s3:::{}/{}/{}/*",
            self.bucket,
            self.shard_root(),
            relative_prefix
        )
    }
}

/// The three independently scoped application principals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Publication Authority: pointer transitions plus create-only metadata.
    Authority,
    /// Writer: create-only immutable data uploads.
    Writer,
    /// Reader: read-only pointer/data access.
    Reader,
}

impl Role {
    /// Every role, in fixture provisioning order.
    pub const ALL: [Role; 3] = [Role::Authority, Role::Writer, Role::Reader];

    /// Stable lowercase label used in fixture resource names.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Role::Authority => "authority",
            Role::Writer => "writer",
            Role::Reader => "reader",
        }
    }
}

fn allow(actions: &[&str], resources: Vec<String>) -> Value {
    json!({
        "Effect": "Allow",
        "Action": actions,
        "Resource": resources,
    })
}

fn allow_with(actions: &[&str], resources: Vec<String>, condition: Value) -> Value {
    json!({
        "Effect": "Allow",
        "Action": actions,
        "Resource": resources,
        "Condition": condition,
    })
}

/// The provider-enforced create-only condition.
#[must_use]
pub fn create_only_condition() -> Value {
    json!({
        "StringEquals": { "s3:if-none-match": "*" },
        "Null": {
            "s3:if-match": "true",
            "s3:x-amz-copy-source": "true",
        }
    })
}

/// The provider-enforced exact-token replacement condition.
///
/// The value must be one quoted, nonempty, exact ETag: the HTTP wildcard, a
/// quoted lone star, the empty tag, weak and unquoted forms, comma-separated
/// tag lists and internally quoted malformed values all fail at least one
/// condition operator.
#[must_use]
pub fn exact_replace_condition() -> Value {
    json!({
        "Null": {
            "s3:if-match": "false",
            "s3:if-none-match": "true",
            "s3:x-amz-copy-source": "true",
        },
        "StringLike": { "s3:if-match": "\"?*\"" },
        "StringNotEquals": { "s3:if-match": ["*", "\"*\""] },
        "StringNotLike": { "s3:if-match": ["*,*", "*\"*\"*\"*"] },
    })
}

/// The three immutable-data prefixes for the primary shard.
fn data_resources(layout: &Layout) -> Vec<String> {
    vec![
        layout.arn_prefix("data/index/manifests"),
        layout.arn_prefix("data/index/segments"),
        layout.arn_prefix("data/index/state"),
    ]
}

/// ARNs every role may read for the primary shard (CURRENT plus data).
fn readable_resources(layout: &Layout) -> Vec<String> {
    let mut resources = vec![layout.arn_object(&layout.rel_current())];
    resources.extend(data_resources(layout));
    resources
}

/// Build the exact identity policy for one role and one shard.
///
/// The returned document contains only explicit `Allow` statements. Default
/// deny applies to every other action, resource and request shape.
#[must_use]
pub fn policy_document(layout: &Layout, role: Role) -> Value {
    let statements = match role {
        Role::Authority => {
            let mut read = readable_resources(layout);
            read.push(layout.arn_prefix("authority/intents"));
            read.push(layout.arn_prefix("authority/history"));
            let pointer = vec![layout.arn_object(&layout.rel_current())];
            let immutable_metadata = vec![
                layout.arn_prefix("authority/intents"),
                layout.arn_prefix("authority/history"),
            ];
            vec![
                allow(&["s3:GetObject"], read),
                allow_with(&["s3:PutObject"], pointer.clone(), create_only_condition()),
                allow_with(&["s3:PutObject"], pointer, exact_replace_condition()),
                allow_with(
                    &["s3:PutObject"],
                    immutable_metadata,
                    create_only_condition(),
                ),
            ]
        }
        Role::Writer => vec![
            allow(&["s3:GetObject"], readable_resources(layout)),
            allow_with(
                &["s3:PutObject"],
                data_resources(layout),
                create_only_condition(),
            ),
        ],
        Role::Reader => vec![allow(&["s3:GetObject"], readable_resources(layout))],
    };
    json!({
        "Version": "2012-10-17",
        "Statement": statements,
    })
}

/// Serialize a role policy as the JSON body expected by the provider's
/// `add-canned-policy` administration route.
#[must_use]
pub fn policy_json(layout: &Layout, role: Role) -> String {
    policy_document(layout, role).to_string()
}
