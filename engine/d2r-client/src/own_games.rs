//! What this client does around the games a player runs or joins by address: the map they keep, copies of their
//! heroes, the router and the code others type to join. The choices are the player's own (`d2r_options::extras`).
pub mod again;
mod firewall;
pub mod game_list;
pub mod backups;
pub mod game_id;
pub mod join_failure;
pub mod maps;
pub mod origin;
pub mod reach;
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

/// How others reach the open game, for the party screen. Empty: nobody can join it.
pub fn ways_in() -> Vec<(&'static str, String)> {
    let at = *reached_at();
    at.map_or_else(Vec::new, |at| ways_to(at, lan_address()))
}

fn ways_to(at: SocketAddrV4, lan: Option<Ipv4Addr>) -> Vec<(&'static str, String)> {
    let here = if at.ip().is_private() { "Address in your network" } else { "Address on the internet" };
    let mut ways = vec![("Join code", game_id::encode(at)), (here, at.to_string())];
    if let Some(lan) = lan.filter(|lan| lan != at.ip()) {
        ways.push(("Address in your network", SocketAddrV4::new(lan, at.port()).to_string()));
    }
    ways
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ways_in_name_each_address_once() {
        let (public, lan) = (Ipv4Addr::new(203, 0, 113, 9), Ipv4Addr::new(192, 168, 1, 20));
        let labels = |at, lan| ways_to(SocketAddrV4::new(at, 4000), lan).into_iter().map(|(l, v)| format!("{l}: {v}")).collect::<Vec<_>>();
        assert_eq!(labels(public, Some(lan))[1..], ["Address on the internet: 203.0.113.9:4000", "Address in your network: 192.168.1.20:4000"]);
        assert_eq!(labels(lan, Some(lan))[1..], ["Address in your network: 192.168.1.20:4000"]);
        assert_eq!(labels(public, None).len(), 2);
    }
}
