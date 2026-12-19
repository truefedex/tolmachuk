//! # tolmach-models
//!
//! The files behind the model catalogue (`tolmach_core::models`): hashing,
//! HTTPS downloads, unpacking archives, and pinning a catalogue's sizes and
//! SHA-256 (`tolmachd models pin`), and installing them ([`install`]:
//! `tolmachd models download | verify | remove | import`). No GUI links this crate: apps run
//! `tolmachd models … --json` instead.

pub mod fetch;
pub mod files;
pub mod install;
pub mod pin;
pub mod sys;
#[cfg(test)]
mod testserver;

pub use files::{contents_of, hash_file, unpack_tar_bz2, Hashed};
pub use install::{Installer, Verified};
