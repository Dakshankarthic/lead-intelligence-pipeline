#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod adapters;
pub mod drift;
pub mod error;
pub mod models;
pub mod normalize;
pub mod pipeline;
pub mod storage;
