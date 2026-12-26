//! Asks the router to let players in while a public game runs: with PCP, with its older form NAT-PMP, and with UPnP.
//! The opening has a time limit and is renewed while the game runs, so a crash does not leave the port open for long.
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::notices::{Level, tell};

/// How long the router keeps the port open without a renewal.
const LEASE_S: u32 = 3600;
/// The port of PCP and NAT-PMP on the router.
const PMP_PORT: u16 = 5351;
const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const DESCRIPTION: &str = "d2r-client game";
/// Closing must not hold up the return to the characters.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Where to ask.
#[derive(Clone, Copy, Debug)]
struct Network {
    /// This computer in the network of the router.
    here: Ipv4Addr,
    router: Option<SocketAddrV4>,
    ssdp: SocketAddrV4,
}

/// How a port was opened, and so how it is closed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    Pcp { nonce: [u8; 12] },
    NatPmp,
    Upnp { control: Url, service: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Opening {
    way: Way,
    /// Where players reach the game.
    outside: SocketAddrV4,
}

/// The open port of one game. Dropping it closes the port.
pub struct OpenPort {
    stop: Option<mpsc::Sender<()>>,
    closed: mpsc::Receiver<()>,
}

impl OpenPort {
    /// Opens `port` in the background. `answered` gets the address for players, or why the router did not agree.
    pub fn start(port: u16, answered: impl FnOnce(Result<SocketAddrV4, String>) + Send + 'static) -> Option<Self> {
        let here = super::lan_address()?;
        let network = Network { here, router: gateway().map(|ip| SocketAddrV4::new(ip, PMP_PORT)), ssdp: SSDP };
        Self::start_in(network, port, answered)
    }

    fn start_in(network: Network, port: u16, answered: impl FnOnce(Result<SocketAddrV4, String>) + Send + 'static) -> Option<Self> {
        let (stop, stopped) = mpsc::channel();
        let (done, closed) = mpsc::channel();
        let run = move || {
            let _done = done;
            let mut opening = match open(&network, port) {
                Ok(opening) => opening,
                Err(why) => {
                    tell(Level::Warning, format!("The router did not open port {port}, so only players in your own network can join: {why}"));
                    return answered(Err(why));
                }
            };
            tell(Level::Info, format!("The router opened {} ({}).", opening.outside, opening.way.name()));
            if !reachable(*opening.outside.ip()) {
                tell(Level::Warning, format!("{} is not an address of the internet: another router or your provider is in front, so others cannot join from outside.", opening.outside.ip()));
            }
            if stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
                answered(Ok(opening.outside));
                while stopped.recv_timeout(Duration::from_secs(u64::from(LEASE_S / 2))) == Err(RecvTimeoutError::Timeout) {
                    match opening.way.renew(&network, port, opening.outside.port()) {
                        Ok(again) => opening = again,
                        Err(why) => tell(Level::Warning, format!("The router did not renew port {port}: {why}")),
                    }
                }
            }
            match opening.way.close(&network, port, opening.outside.port()) {
                Ok(()) => eprintln!("own-games: the router closed port {port}"),
                Err(why) => tell(Level::Info, format!("The router did not close port {port}: {why}")),
            }
        };
        std::thread::Builder::new().name("own-games-router".into()).spawn(run).ok()?;
        Some(Self { stop: Some(stop), closed })
    }
}

impl Drop for OpenPort {
    fn drop(&mut self) {
        self.stop = None;
        let _ = self.closed.recv_timeout(CLOSE_WAIT);
    }
}

/// True for an address players on the internet can reach.
pub fn reachable(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    // 100.64.0.0/10: many customers of a provider behind one address
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || (a == 100 && (64..128).contains(&b)))
}

fn open(network: &Network, port: u16) -> Result<Opening, String> {
    let mut why = Vec::new();
    if let Some(router) = network.router {
        let nonce = d2_bnet::auth::random_bytes();
        for way in [Way::Pcp { nonce }, Way::NatPmp] {
            match way.map(router, network.here, port, port, LEASE_S) {
                Ok(outside) => return Ok(Opening { way, outside }),
                Err(e) => why.push(format!("{}: {e}", way.name())),
            }
        }
    }
    match upnp_open(network, port) {
        Ok(opening) => Ok(opening),
        Err(e) => {
            why.push(format!("UPnP: {e}"));
            Err(why.join("; "))
        }
    }
}

fn other(text: impl Into<String>) -> io::Error {
    io::Error::other(text.into())
}

impl Way {
    fn name(&self) -> &'static str {
        match self {
            Self::Pcp { .. } => "PCP",
            Self::NatPmp => "NAT-PMP",
            Self::Upnp { .. } => "UPnP",
        }
    }

    /// PCP and NAT-PMP: opens (or, with no lease, closes) a port and gives the address outside.
    fn map(&self, router: SocketAddrV4, here: Ipv4Addr, port: u16, outside: u16, lease: u32) -> io::Result<SocketAddrV4> {
        match self {
            Self::Pcp { nonce } => {
                let mut ask = vec![2, 1, 0, 0];
                ask.extend(lease.to_be_bytes());
                ask.extend(here.to_ipv6_mapped().octets());
                ask.extend(nonce);
                ask.extend([6, 0, 0, 0]); // TCP
                ask.extend(port.to_be_bytes());
                ask.extend(outside.to_be_bytes());
                ask.extend(Ipv4Addr::UNSPECIFIED.to_ipv6_mapped().octets());
                let reply = ask_router(router, &ask, |r| r.len() >= 4 && (r[0] != 2 || r[1] == 0x81 && (r[3] != 0 || r.len() >= 60 && r[24..36] == nonce[..])))?;
                if reply[0] != 2 {
                    return Err(other("the router knows only the older form"));
                }
                if reply[3] != 0 {
                    return Err(other(format!("refused, code {}", reply[3])));
                }
                let ip = <[u8; 16]>::try_from(&reply[44..60]).ok().and_then(|ip| std::net::Ipv6Addr::from(ip).to_ipv4_mapped());
                Ok(SocketAddrV4::new(ip.ok_or_else(|| other("no IPv4 address"))?, u16::from_be_bytes([reply[42], reply[43]])))
            }
            Self::NatPmp => {
                let code = |r: &[u8]| u16::from_be_bytes([r[2], r[3]]);
                let mut ask = vec![0, 2, 0, 0]; // TCP
                ask.extend(port.to_be_bytes());
                // Closing asks for port 0.
                ask.extend(if lease == 0 { 0 } else { outside }.to_be_bytes());
                ask.extend(lease.to_be_bytes());
                let reply = ask_router(router, &ask, |r| r.len() >= 4 && r[0] == 0 && r[1] == 130 && (code(r) != 0 || r.len() >= 16))?;
                if code(&reply) != 0 {
                    return Err(other(format!("refused, code {}", code(&reply))));
                }
                let given = u16::from_be_bytes([reply[10], reply[11]]);
                if lease == 0 {
                    return Ok(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
                }
                let reply = ask_router(router, &[0, 0], |r| r.len() >= 12 && r[0] == 0 && r[1] == 128)?;
                if code(&reply) != 0 {
                    return Err(other(format!("no address, code {}", code(&reply))));
                }
                Ok(SocketAddrV4::new([reply[8], reply[9], reply[10], reply[11]].into(), given))
            }
            Self::Upnp { .. } => Err(other("UPnP uses its own calls")),
        }
    }

    fn renew(&self, network: &Network, port: u16, outside: u16) -> io::Result<Opening> {
        let outside = match self {
            Self::Upnp { control, service } => upnp_map(network, control, service, port)?,
            _ => self.map(network.router.ok_or_else(|| other("no router"))?, network.here, port, outside, LEASE_S)?,
        };
        Ok(Opening { way: self.clone(), outside })
    }

    fn close(&self, network: &Network, port: u16, outside: u16) -> io::Result<()> {
        match self {
            Self::Upnp { control, service } => {
                let body = format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{outside}</NewExternalPort><NewProtocol>TCP</NewProtocol>");
                soap(control, service, "DeletePortMapping", &body).map(drop)
            }
            _ => self.map(network.router.ok_or_else(|| other("no router"))?, network.here, port, outside, 0).map(drop),
        }
    }
}

/// Sends `ask` until the router gives an answer `fits` accepts. Routers without the service stay silent.
fn ask_router(router: SocketAddrV4, ask: &[u8], fits: impl Fn(&[u8]) -> bool) -> io::Result<Vec<u8>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.connect(router)?;
    let mut buffer = [0; 1100];
    for wait in [250, 500, 1000] {
        socket.send(ask)?;
        let end = Instant::now() + Duration::from_millis(wait);
        while let Some(left) = end.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) {
            socket.set_read_timeout(Some(left))?;
            match socket.recv(&mut buffer) {
                Ok(n) if fits(&buffer[..n]) => return Ok(buffer[..n].to_vec()),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                Err(e) => return Err(e),
            }
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// An `http` address in the own network; UPnP uses no other.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Url {
    host: SocketAddrV4,
    path: String,
}

impl Url {
    fn parse(text: &str) -> Option<Self> {
        let rest = text.trim().strip_prefix("http://")?;
        let (host, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
        let host = host.parse().ok().or_else(|| Some(SocketAddrV4::new(host.parse().ok()?, 80)))?;
        Self::with(host, path)
    }

    fn with(host: SocketAddrV4, path: &str) -> Option<Self> {
        let clean = path.starts_with('/') && !path.contains(|c: char| c.is_whitespace() || c.is_control());
        clean.then(|| Self { host, path: path.to_owned() })
    }

    /// `path` of the same router: a whole address or a path.
    fn join(&self, path: &str) -> Option<Self> {
        let path = path.trim();
        if path.starts_with("http://") {
            return Self::parse(path).filter(|url| url.host.ip() == self.host.ip());
        }
        Self::with(self.host, &if path.starts_with('/') { path.to_owned() } else { format!("/{path}") })
    }

    fn request(&self, method: &str, headers: &str, body: &str) -> io::Result<(u16, String)> {
        const WAIT: Duration = Duration::from_secs(5);
        const LIMIT: u64 = 1 << 20;
        let mut stream = TcpStream::connect_timeout(&SocketAddr::V4(self.host), WAIT)?;
        stream.set_read_timeout(Some(WAIT))?;
        stream.set_write_timeout(Some(WAIT))?;
        // HTTP/1.0: the answer ends with the connection and has no chunks. Sent as one piece: a simple router may read only once.
        let ask = format!("{method} {} HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}", self.path, self.host, body.len());
        stream.write_all(ask.as_bytes())?;
        let mut answer = Vec::new();
        match stream.take(LIMIT).read_to_end(&mut answer) {
            Err(e) if answer.is_empty() => return Err(e),
            // Some routers keep the connection open after the whole answer.
            _ => {}
        }
        let answer = String::from_utf8_lossy(&answer);
        let status = answer.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| other("no HTTP answer"))?;
        let body = answer.split_once("\r\n\r\n").map_or("", |(_, body)| body);
        Ok((status, body.to_owned()))
    }
}

/// The text of the first `<name>` in `xml`, whatever its prefix.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(open) = xml[from..].find('<').map(|i| from + i + 1) {
        let end = open + xml[open..].find('>')?;
        let tag = xml[open..end].split_whitespace().next().unwrap_or("");
        if tag.rsplit(':').next() == Some(name) {
            let close = format!("</{tag}>");
            return Some(xml[end + 1..][..xml[end + 1..].find(&close)?].trim());
        }
        from = end + 1;
    }
    None
}

/// The port service in a router's description: its control address and its type.
fn port_service(base: &Url, xml: &str) -> Option<(Url, String)> {
    let base = element(xml, "URLBase").and_then(|text| base.join(text)).unwrap_or_else(|| base.clone());
    let mut found = Vec::new();
    for part in xml.split("<service>").skip(1) {
        let kind = element(part, "serviceType").unwrap_or("");
        if (kind.contains(":WANIPConnection:") || kind.contains(":WANPPPConnection:"))
            && kind.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '.'))
            && let Some(url) = element(part, "controlURL").and_then(|path| base.join(path))
        {
            found.push((url, kind.to_owned()));
        }
    }
    found.into_iter().next()
}

fn soap(control: &Url, service: &str, action: &str, body: &str) -> io::Result<String> {
    let envelope = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\">{body}</u:{action}></s:Body></s:Envelope>"
    );
    let headers = format!("Content-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{service}#{action}\"\r\n");
    let (status, answer) = control.request("POST", &headers, &envelope)?;
    if status != 200 {
        return Err(other(format!("{action} refused, code {}", element(&answer, "errorCode").unwrap_or(&status.to_string()))));
    }
    Ok(answer)
}

fn upnp_open(network: &Network, port: u16) -> io::Result<Opening> {
    let mut why = other("no router answered");
    for place in upnp_routers(network)? {
        let opened = (|| {
            let (_, xml) = place.request("GET", "", "")?;
            let (control, service) = port_service(&place, &xml).ok_or_else(|| other("the router has no port service"))?;
            let outside = upnp_map(network, &control, &service, port)?;
            Ok(Opening { way: Way::Upnp { control, service }, outside })
        })();
        match opened {
            Ok(opening) => return Ok(opening),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// The description addresses of the routers that answer a search.
fn upnp_routers(network: &Network) -> io::Result<Vec<Url>> {
    let socket = UdpSocket::bind((network.here, 0))?;
    for kind in ["device:InternetGatewayDevice:1", "device:InternetGatewayDevice:2"] {
        let search = format!("M-SEARCH * HTTP/1.1\r\nHOST: {}\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: urn:schemas-upnp-org:{kind}\r\n\r\n", network.ssdp);
        socket.send_to(search.as_bytes(), network.ssdp)?;
    }
    let end = Instant::now() + Duration::from_secs(2);
    let mut found: Vec<Url> = Vec::new();
    let mut buffer = [0; 2048];
    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) {
        // After the first answer the others come soon.
        socket.set_read_timeout(Some(if found.is_empty() { left } else { left.min(Duration::from_millis(300)) }))?;
        let (n, from) = match socket.recv_from(&mut buffer) {
            Ok(got) => got,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&buffer[..n]);
        let place = text
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("location"))
            .and_then(|(_, url)| Url::parse(url));
        // An answer may speak only for the machine that sent it.
        if let Some(url) = place.filter(|url| from.ip() == *url.host.ip() && !found.contains(url)) {
            found.push(url);
        }
    }
    Ok(found)
}

fn upnp_map(network: &Network, control: &Url, service: &str, port: u16) -> io::Result<SocketAddrV4> {
    let add = |lease: u32| {
        let body = format!(
            "<NewRemoteHost></NewRemoteHost><NewExternalPort>{port}</NewExternalPort><NewProtocol>TCP</NewProtocol>\
             <NewInternalPort>{port}</NewInternalPort><NewInternalClient>{}</NewInternalClient><NewEnabled>1</NewEnabled>\
             <NewPortMappingDescription>{DESCRIPTION}</NewPortMappingDescription><NewLeaseDuration>{lease}</NewLeaseDuration>",
            network.here
        );
        soap(control, service, "AddPortMapping", &body)
    };
    // 725: the router opens ports only without a time limit.
    add(LEASE_S).or_else(|e| if e.to_string().ends_with("code 725") { add(0) } else { Err(e) })?;
    let answer = soap(control, service, "GetExternalIPAddress", "")?;
    let ip = element(&answer, "NewExternalIPAddress").and_then(|ip| ip.parse().ok()).ok_or_else(|| other("the router does not know its address"))?;
    Ok(SocketAddrV4::new(ip, port))
}

/// The router this computer sends to the internet through.
#[cfg(windows)]
fn gateway() -> Option<Ipv4Addr> {
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        // MIB_IPFORWARDROW is 14 numbers; the fourth is the next hop. Addresses are in network order.
        fn GetBestRoute(to: u32, from: u32, row: *mut [u32; 14]) -> u32;
    }
    let mut row = [0; 14];
    let to = u32::from_ne_bytes([192, 0, 2, 1]);
    // SAFETY: `row` is a whole writable MIB_IPFORWARDROW.
    let failed = unsafe { GetBestRoute(to, 0, &mut row) };
    let hop = Ipv4Addr::from(row[3].to_ne_bytes());
    (failed == 0 && !hop.is_unspecified()).then_some(hop)
}

#[cfg(target_os = "linux")]
fn gateway() -> Option<Ipv4Addr> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    routes.lines().skip(1).find_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let hop = u32::from_str_radix(words.get(2)?, 16).ok().filter(|&hop| hop != 0)?;
        (words[1] == "00000000").then(|| Ipv4Addr::from(hop.to_ne_bytes()))
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn gateway() -> Option<Ipv4Addr> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;
    const OUTSIDE: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 20);

    /// A router on loopback that answers with `answer` and notes what it was asked.
    fn udp_router(answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static) -> (SocketAddrV4, Arc<Mutex<Vec<Vec<u8>>>>) {
        let socket = UdpSocket::bind((HERE, 0)).unwrap();
        let SocketAddr::V4(at) = socket.local_addr().unwrap() else { unreachable!() };
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            let mut buffer = [0; 2048];
            while let Ok((n, from)) = socket.recv_from(&mut buffer) {
                log.lock().unwrap().push(buffer[..n].to_vec());
                if let Some(reply) = answer(&buffer[..n]) {
                    let _ = socket.send_to(&reply, from);
                }
            }
        });
        (at, asked)
    }

    /// Opens a port, waits for its address and closes it again.
    fn open_and_close(network: Network) -> SocketAddrV4 {
        let (tell, told) = mpsc::channel();
        let port = OpenPort::start_in(network, 4000, move |at| tell.send(at.unwrap()).unwrap()).unwrap();
        let at = told.recv_timeout(Duration::from_secs(10)).expect("the port was opened");
        drop(port);
        at
    }

    #[test]
    fn pcp_opens_and_closes_a_port() {
        let (router, asked) = udp_router(|ask| {
            let mut reply = vec![2, 0x81, 0, 0];
            reply.extend(&ask[4..8]);
            reply.extend([0; 16]);
            reply.extend(&ask[24..40]);
            reply.extend(&ask[40..42]);
            reply.extend(4321u16.to_be_bytes()); // another port than asked for
            reply.extend(OUTSIDE.to_ipv6_mapped().octets());
            Some(reply)
        });
        let network = Network { here: HERE, router: Some(router), ssdp: router };
        assert_eq!(open_and_close(network), SocketAddrV4::new(OUTSIDE, 4321));
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!((&asked[0][4..8], &asked[1][4..8]), (&LEASE_S.to_be_bytes()[..], &[0; 4][..]));
        assert_eq!(asked[0][24..42], asked[1][24..42], "the same opening is closed");
    }

    #[test]
    fn a_router_with_only_nat_pmp_is_asked_again_in_that_form() {
        let (router, asked) = udp_router(|ask| match ask {
            [2, ..] => Some(vec![0, 129, 0, 1, 0, 0, 0, 0]), // unsupported version
            [0, 0] => Some([&[0, 128, 0, 0, 0, 0, 0, 0][..], &OUTSIDE.octets()].concat()),
            _ => Some([&[0, 130, 0, 0, 0, 0, 0, 0][..], &ask[4..12]].concat()),
        });
        let network = Network { here: HERE, router: Some(router), ssdp: router };
        assert_eq!(open_and_close(network), SocketAddrV4::new(OUTSIDE, 4000));
        assert_eq!(asked.lock().unwrap().last().unwrap()[..], [0, 2, 0, 0, 0x0f, 0xa0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn upnp_opens_and_closes_a_port_on_a_router_without_time_limits() {
        let http = TcpListener::bind((HERE, 0)).unwrap();
        let place = http.local_addr().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let log = calls.clone();
        std::thread::spawn(move || {
            for stream in http.incoming() {
                let mut stream = stream.unwrap();
                let mut text = String::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap();
                    text.push_str(std::str::from_utf8(&buffer[..n]).unwrap());
                    if n == 0 || (text.starts_with("GET") && text.contains("\r\n\r\n")) || text.contains("</s:Envelope>") {
                        break;
                    }
                }
                let action = text.split('#').nth(1).and_then(|t| t.split('"').next()).unwrap_or("description").to_owned();
                let timed = text.contains("<NewLeaseDuration>3600");
                let (status, body) = match action.as_str() {
                    "description" => (200, "<root><service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType><controlURL>/no</controlURL></service>\
                        <service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>ctl/ip</controlURL></service></root>".to_owned()),
                    "AddPortMapping" if timed => (500, "<s:Fault><errorCode>725</errorCode></s:Fault>".to_owned()),
                    "GetExternalIPAddress" => (200, format!("<u:R xmlns:u=\"x\"><NewExternalIPAddress>{OUTSIDE}</NewExternalIPAddress></u:R>")),
                    _ => (200, String::new()),
                };
                log.lock().unwrap().push((text.split_whitespace().nth(1).unwrap().to_owned(), action));
                let _ = write!(stream, "HTTP/1.1 {status} X\r\n\r\n{body}");
            }
        });
        let (ssdp, _) = udp_router(move |ask| ask.starts_with(b"M-SEARCH").then(|| format!("HTTP/1.1 200 OK\r\nLocation: http://{place}/d.xml\r\n\r\n").into_bytes()));
        let network = Network { here: HERE, router: None, ssdp };
        assert_eq!(open_and_close(network), SocketAddrV4::new(OUTSIDE, 4000));
        let calls = calls.lock().unwrap();
        let names: Vec<_> = calls.iter().map(|(_, action)| action.as_str()).collect();
        assert_eq!(names, ["description", "AddPortMapping", "AddPortMapping", "GetExternalIPAddress", "DeletePortMapping"]);
        assert_eq!((calls[0].0.as_str(), calls[1].0.as_str()), ("/d.xml", "/ctl/ip"));
    }

    #[test]
    fn a_silent_network_opens_nothing_and_addresses_of_a_provider_are_told_apart() {
        let (silent, _) = udp_router(|_| None);
        assert!(open(&Network { here: HERE, router: Some(silent), ssdp: silent }, 4000).is_err());
        assert!(reachable(OUTSIDE));
        for inside in [[10, 0, 0, 1], [192, 168, 1, 1], [100, 64, 0, 1], [100, 127, 9, 9], [0; 4]] {
            assert!(!reachable(inside.into()), "{inside:?}");
        }
    }
}
