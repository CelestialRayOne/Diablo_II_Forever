//! What this client does around the games a player runs or joins by address: the map they keep, copies of their
//! heroes, the router and the code others type to join. The choices are the player's own (`d2r_options::extras`).
pub mod backups;
pub mod game_id;
pub mod maps;
pub mod router;

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Mutex, MutexGuard};

/// Where others reach the open game. None: a game nobody can join.
static REACHED_AT: Mutex<Option<SocketAddrV4>> = Mutex::new(None);

fn reached_at() -> MutexGuard<'static, Option<SocketAddrV4>> {
    REACHED_AT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Announces the address of the open game, or that there is none.
pub fn announce(address: Option<SocketAddrV4>) {
    *reached_at() = address;
}

/// The code others type to join the open game.
pub fn game_id() -> Option<String> {
    reached_at().map(game_id::encode)
}

/// This computer's address in its own network.
pub fn lan_address() -> Option<Ipv4Addr> {
    // Connecting a datagram socket sends nothing; it only picks the route.
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}
