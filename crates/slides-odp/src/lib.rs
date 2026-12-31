//! ODP import / export conversion boundary.

mod chart;
mod error;
mod load;
mod save;
mod styles;
mod table;
mod text;
mod warnings;

pub use load::{load, load_with_warnings};
pub use save::save;
pub use warnings::{export_warnings, ConversionWarning};

/// Returns the crate version.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[test]
fn smoke_test() {
    assert!(!version().is_empty());
}
