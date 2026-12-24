#![allow(unused_crate_dependencies)]

//! LAN discovery, QUIC transfer and conflict-free merge engine.

pub mod atomic_fs;
pub mod discovery;

pub fn crate_ready() -> bool {
    true
}
