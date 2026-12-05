//! Shared support for the D01 cross-process acceptance tests.
//!
//! Two test binaries (`rpc_contract` and `rpc_process`) include this module and
//! each exercises a different subset of the helpers, so the module allows
//! unused items here rather than dropping coverage of the shared support.
#![allow(dead_code)]

pub mod fixtures;
pub mod pki;
pub mod process;
pub mod trace_capture;
