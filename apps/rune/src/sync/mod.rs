//! End-to-end encrypted cloud sync (SYNC-06/07) for the Rune desktop app: the same wire
//! format, encryption, ledger and merge rules as the macOS and iOS apps and
//! `sync.matilde.page`.

pub mod crypto;
pub mod engine;
pub mod https;
pub mod ledger;
pub mod records;
pub mod settings;
pub mod store;
pub mod ui;
#[cfg(test)]
mod vectors;
pub mod wire;
pub mod wordlist;
#[cfg(test)]
mod engine_tests;
#[cfg(test)]
pub(crate) mod live_tests;
