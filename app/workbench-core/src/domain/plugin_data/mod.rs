//! Versioned, plugin-owned user artifacts. No paths, script engine, host
//! configuration or trust grants are stored here.
pub mod receipts;
mod records;
pub use records::*;

#[cfg(test)]
mod tests;
