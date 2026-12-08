//! `pact-core` — no_std PACT restore.
//!
//! Restores a PACT/0.1 binary pack + cold SHA sidecar into canonical JSON
//! without an allocator and without a JSON parser. Intended for wasm32 and
//! bare-metal clients.
//!
//! ```ignore
//! let n_scratch = pact_core::scratch_len(pack)?;
//! let mut scratch = vec![0u32; n_scratch];
//! let n_out = pact_core::canonical_len(pack, sidecar, &mut scratch)?;
//! let mut out = vec![0u8; n_out];
//! let n = pact_core::restore_pack(pack, sidecar, &mut scratch, &mut out)?;
//! assert_eq!(&out[..n], expected_canonical_json);
//! ```

#![no_std]

pub mod pact;
pub mod sha256;

pub use pact::{
    canonical_len, restore_pack, restore_zip, restore_zip_named, scratch_len, PactError, Sink,
    ZipRestoreError,
};
