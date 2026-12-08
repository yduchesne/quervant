//! D04-P2 real-boundary test support.
//!
//! The ObjectStore D04-A/B test-only IAM policy builder and signed `Http`
//! helper are reused by module path; they are not copied or modified here.

#[path = "../../../quervant-objectstore/tests/support/credentials.rs"]
pub mod credentials;
#[path = "../../../quervant-objectstore/tests/support/rustfs_fixture.rs"]
pub mod rustfs_fixture;

pub mod publication;
