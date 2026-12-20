//! Stable identities and bounded discovery. Host capabilities are provided by
//! the caller from the current environment. Lookups never execute a locator.
mod index;
mod links;
mod lookup;
mod model;
mod register;

pub use lookup::{describe, discover};
pub use model::*;
pub use register::register;

#[cfg(test)]
mod tests;
