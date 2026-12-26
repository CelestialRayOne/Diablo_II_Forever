//! Why a game at an address cannot be joined, in words that say what to do.
use std::io::{Error, ErrorKind};
use std::net::SocketAddrV4;

/// What a player reads when the host at `address` did not let this client in. The error of the system follows, for
/// somebody who helps.
pub fn reason(address: SocketAddrV4, error: &Error) -> String {
    use ErrorKind::*;
    let port = address.port();
    let text = error.to_string();
    let why = match error.kind() {
        ConnectionRefused if text.contains("D2R profile") => other_version(),
        ConnectionRefused => format!("No game is open at {address}. Check the address and the port, or ask the host to start the game again."),
        TimedOut | WouldBlock => {
            format!("{address} did not answer. The host's firewall or router may hold back port {port}, or the address is wrong.")
        }
        HostUnreachable | NetworkUnreachable | NetworkDown => format!("There is no way to {} from this network. Check your connection.", address.ip()),
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
            format!("{address} ended the connection. The game may be closing, or it is another version of the game.")
        }
        InvalidData if text.contains("profile") => other_version(),
        InvalidData => format!("The program at {address} is not a game this client can join."),
        _ => return format!("The game at {address} cannot be joined: {text}"),
    };
    format!("{why}\n({text})")
}

fn other_version() -> String {
    "The host plays another version of the game or another mod. Both need the same.".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_port_a_silent_host_and_another_version_read_differently() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let std::net::SocketAddr::V4(closed) = closed else { unreachable!() };
        let refused = std::net::TcpStream::connect(closed).unwrap_err();
        assert!(reason(closed, &refused).starts_with("No game is open at 127.0.0.1:"));
        assert!(reason(closed, &ErrorKind::TimedOut.into()).contains(&format!("may hold back port {}", closed.port())));
        let other = d2_gs::d2r::Profile::new(95032, d2_gs::d2r::ALL_CAPABILITIES);
        let hello = d2_gs::d2r::Profile::new(95032, d2_gs::d2r::EXTENDED_CAPABILITIES).hello().unwrap();
        assert!(reason(closed, &other.select(&hello).unwrap_err()).contains("another mod"));
    }
}
