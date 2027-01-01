#![allow(unused_crate_dependencies)]

//! LAN discovery, QUIC transfer and conflict-free merge engine.

pub mod atomic_fs;
pub mod discovery;
pub mod file_transfer;
pub mod merge_engine;
pub mod quic_control;
pub mod security;
pub mod sync_payload;
pub mod udp_fallback;

pub fn crate_ready() -> bool {
    true
}
