//! fp-cli library target: shared plumbing for the CLI binary and fp-server.
//! shortcut: this should eventually split into fp-store / fp-decode crates;
//! kept together while the Gate-B server is being built.

pub mod decode;
pub mod store;
