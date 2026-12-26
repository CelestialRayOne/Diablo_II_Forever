//! Native negotiation runs on the pending admission worker under the logon's deadline.

use std::{
    io::{self, Read, Write},
    thread,
    time::Instant,
};

use d2_gs::{
    d2r::{Opening, Profile, negotiate_server_opening, negotiate_server_with_mods},
    resume::Sessions,
};
use d2_transport::PeerStream;

use crate::{host::StopHandle, session::SOCKET_POLL};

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
    negotiate_server_with_mods(&mut stream, profile, &manifest).map(|_| ())
}

/// Negotiates on a TCP connection whose player may return later, or returns now. `None` when a session took the
/// connection over.
pub(super) fn open(
    mut socket: PeerStream,
    profile: Profile,
    sessions: &Sessions,
    stop: &StopHandle,
    deadline: Instant,
) -> io::Result<Option<PeerStream>> {
    let Some(tcp) = socket.as_tcp().map(std::net::TcpStream::try_clone).transpose()? else {
        return negotiate(&mut socket, profile, stop, deadline).map(|()| Some(socket));
    };
    socket.set_nonblocking(true)?;
    let mut stream = AdmissionSocket { socket: &mut socket, stop, deadline };
    match negotiate_server_opening(&mut stream, profile, &crate::mods::active_mod_manifest())? {
        Opening::Plain => Ok(Some(socket)),
        Opening::Kept(secret) => sessions.keep(tcp, secret).map(Some),
        Opening::Return => sessions.give_back(&mut stream, || Ok(tcp)).map(|()| None),
    }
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
