//! A task describes a promise. Runs record separate attempts, independently
//! of a provider's execution policy or the current editable task text.
mod model;
mod read;
mod write;

pub use model::*;
pub use read::{list, read};
pub use write::{append, start};

#[cfg(test)]
mod tests;
