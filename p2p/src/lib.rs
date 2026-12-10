//! Paired Glance devices reaching each other across networks (see `docs/p2p.md`).
//!
//! `meet`: the introducer's client, a device's room as its owner and a knock at another's. `candidates`: where a
//! socket is reached. `punch`: both sides sending to each other till each heard the other. `tunnel`: QUIC over the
//! punched path, carrying TCP connections to the owner's services.

pub mod candidates;
pub mod meet;
pub mod punch;
pub mod tunnel;
