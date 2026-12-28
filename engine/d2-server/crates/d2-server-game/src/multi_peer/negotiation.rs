//! Native negotiation runs on the pending admission worker under the logon's deadline.

use std::{
    io::{self, Read, Write},
    net::IpAddr,
    thread,
    time::Instant,
};

use d2_gs::{
    d2r::{Opening, Profile, negotiate_server_opening},
    resume::{Returning, Secret, Sessions},
};
use d2_transport::PeerStream;

use crate::{host::StopHandle, session::SOCKET_POLL};

/// The plain negotiation alone.
#[cfg(test)]
pub(super) fn negotiate(
    socket: &mut PeerStream,
    profile: Profile,
    stop: &StopHandle,
    deadline: Instant,
) -> io::Result<()> {
    // Blocking receive timeouts can invalidate a Windows socket. Admission switches back
    // to blocking mode before greeting. No buffered reader may consume the pipelined logon.
    socket.set_nonblocking(true)?;
    let mut stream = AdmissionSocket {
        socket,
        stop,
        deadline,
    };
    let manifest = crate::mods::active_mod_manifest();
    d2_gs::d2r::negotiate_server_with_mods(&mut stream, profile, &manifest).map(|_| ())
}

/// Who a line without the realm proof brought.
pub(super) enum Served {
    /// A new session, with the secret of one its player can return to.
    Join(Option<Secret>),
    Return(Returning),
}

/// Negotiates on a line whose player may return later, or returns now. `binding` is the channel binding of QUIC.
pub(super) fn serve(
    socket: &mut PeerStream,
    profile: Profile,
    binding: &[u8],
    sessions: &Sessions,
    stop: &StopHandle,
    deadline: Instant,
) -> io::Result<Served> {
    socket.set_nonblocking(true)?;
    let mut stream = AdmissionSocket { socket, stop, deadline };
    Ok(match negotiate_server_opening(&mut stream, profile, &crate::mods::active_mod_manifest())? {
        Opening::Plain => Served::Join(None),
        Opening::Kept(secret) => Served::Join(Some(secret)),
        Opening::Return => Served::Return(sessions.recognise(&mut stream, binding)?),
    })
}

/// [`serve`] on plain TCP. `None` when a session took the connection over.
pub(super) fn open(
    mut socket: PeerStream,
    profile: Profile,
    address: IpAddr,
    sessions: &Sessions,
    stop: &StopHandle,
    deadline: Instant,
) -> io::Result<Option<PeerStream>> {
    match serve(&mut socket, profile, &[], sessions, stop, deadline)? {
        Served::Join(None) => Ok(Some(socket)),
        Served::Join(Some(secret)) => sessions.keep(socket, address, secret, None).map(Some),
        Served::Return(player) => sessions.attach(player, socket, address).map(|()| None),
    }
}

/// Serves a player who returns, and nobody else.
#[cfg(feature = "quic")]
pub(super) fn take_back(
    socket: &mut PeerStream,
    profile: Profile,
    binding: &[u8],
    sessions: &Sessions,
    stop: &StopHandle,
    deadline: Instant,
) -> io::Result<Returning> {
    socket.set_nonblocking(true)?;
    let mut stream = AdmissionSocket { socket, stop, deadline };
    d2_gs::d2r::negotiate_server_return(&mut stream, profile)?;
    sessions.recognise(&mut stream, binding)
}

struct AdmissionSocket<'a> {
    socket: &'a mut PeerStream,
    stop: &'a StopHandle,
    deadline: Instant,
}

impl AdmissionSocket<'_> {
    fn poll(
        &mut self,
        mut transfer: impl FnMut(&mut PeerStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            if self.stop.is_requested() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match transfer(self.socket) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(SOCKET_POLL.min(remaining));
                }
                result => return result,
            }
        }
    }
}

impl Read for AdmissionSocket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.poll(|socket| socket.read(buf))
    }
}

impl Write for AdmissionSocket<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.poll(|socket| socket.write(buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
