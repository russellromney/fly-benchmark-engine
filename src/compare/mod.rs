//! Benchmark result comparison module.
//!
//! Provides functionality to compare two benchmark results and output
//! the differences in various formats.

mod diff;
mod format;
mod loader;

pub use diff::ComparisonResult;
pub use format::format_comparison;
pub use loader::load_result;
