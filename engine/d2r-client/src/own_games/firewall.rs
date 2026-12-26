//! What the firewall of this computer does with players who want into the hosted game. Windows keeps its rules in the
//! registry, where every program may read them; nothing is changed here.

/// The answer for one port of one program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Firewall {
    /// Players are let in, or the firewall is off.
    Open,
    Held,
    /// Only in this kind of network.
    Only(&'static str),
    /// Another system, or the rules cannot be read.
    Unknown,
}

/// How the firewall treats one kind of network.
#[derive(Clone, Copy, Debug)]
struct Kind {
    name: &'static str,
    on: bool,
    /// What happens to a call no rule names.
    lets_in: bool,
}

/// Whether the rule speaks about this program and port, and what it says: `Some(true)` lets players in. A rule with a
/// condition this program cannot check says nothing.
fn says(rule: &str, kind: &str, program: &str, port: u16) -> Option<bool> {
    let (mut allow, mut kinds, mut ports) = (None, Vec::new(), Vec::new());
    for part in rule.split('|').skip(1).filter(|part| !part.is_empty()) {
        let (key, value) = part.split_once('=')?;
        match key {
            "Action" => allow = Some(value.eq_ignore_ascii_case("allow")),
            "Active" if value.eq_ignore_ascii_case("true") => {}
            "Dir" if value.eq_ignore_ascii_case("in") => {}
            "Protocol" if value == "6" => {}
            "Profile" => kinds.push(value),
            "LPort" => ports.push((value.parse().ok()?, value.parse().ok()?)),
            "LPort2_10" => {
                let (from, to) = value.split_once('-')?;
                ports.push((from.parse().ok()?, to.parse().ok()?));
            }
            "App" if value.replace('/', "\\").eq_ignore_ascii_case(program) => {}
            "Name" | "Desc" | "EmbedCtxt" | "Edge" | "Defer" => {}
            _ => return None,
        }
    }
    let fits = (kinds.is_empty() || kinds.contains(&kind)) && (ports.is_empty() || ports.iter().any(|&(from, to): &(u16, u16)| (from..=to).contains(&port)));
    allow.filter(|_| fits)
}

fn judge(kinds: &[Kind], rules: &[String], program: &str, port: u16) -> Firewall {
    let program = program.trim_start_matches(r"\\?\").replace('/', "\\");
    let open = |kind: &&Kind| {
        let mut said = rules.iter().filter_map(|rule| says(rule, kind.name, &program, port)).peekable();
        // A rule that holds back wins over one that lets in.
        !kind.on || if said.peek().is_some() { said.all(|allow| allow) } else { kind.lets_in }
    };
    match (kinds.iter().filter(open).collect::<Vec<_>>().as_slice(), kinds.len()) {
        (_, 0) => Firewall::Unknown,
        ([], _) => Firewall::Held,
        ([one], n) if n > 1 => Firewall::Only(one.name),
        _ => Firewall::Open,
    }
}

/// How the firewall treats players who call `program` on TCP `port`.
pub fn of(program: &std::path::Path, port: u16) -> Firewall {
    let program = std::path::absolute(program).unwrap_or_else(|_| program.into());
    let (kinds, rules) = installed();
    judge(&kinds, &rules, &program.to_string_lossy(), port)
}

#[cfg(not(windows))]
fn installed() -> (Vec<Kind>, Vec<String>) {
    (Vec::new(), Vec::new())
}

/// The firewall of Windows for private and public networks, and its rules.
#[cfg(windows)]
fn installed() -> (Vec<Kind>, Vec<String>) {
    const POLICY: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";
    let kind = |name, key: &str| {
        let key = format!(r"{POLICY}\{key}");
        let on = registry::number(&key, "EnableFirewall")? != 0;
        let strict = registry::number(&key, "DoNotAllowExceptions").unwrap_or(0) != 0;
        Some(Kind { name, on, lets_in: !strict && registry::number(&key, "DefaultInboundAction") == Some(0) })
    };
    let kinds = [kind("Private", "StandardProfile"), kind("Public", "PublicProfile")].into_iter().flatten().collect();
    (kinds, registry::texts(&format!(r"{POLICY}\FirewallRules")))
}

#[cfg(windows)]
mod registry {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RRF_RT_REG_DWORD, RegCloseKey, RegEnumValueW, RegGetValueW, RegOpenKeyExW};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn number(key: &str, name: &str) -> Option<u32> {
        let (key, name, mut value, mut size) = (wide(key), wide(name), 0u32, 4u32);
        // SAFETY: both names end with a zero, and the value and its size are places of ours for four bytes.
        let done = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut size)
        };
        (done == ERROR_SUCCESS).then_some(value)
    }

    /// Every text under `key`.
    pub fn texts(key: &str) -> Vec<String> {
        let (key, mut open): (_, HKEY) = (wide(key), 0);
        // SAFETY: the name ends with a zero and `open` is a place of ours.
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut open) } != ERROR_SUCCESS {
            return Vec::new();
        }
        let (mut out, mut name, mut data) = (Vec::new(), vec![0u16; 16384], vec![0u16; 32768]);
        for index in 0.. {
            let (mut name_len, mut size, mut kind) = (name.len() as u32, (data.len() * 2) as u32, 0);
            // SAFETY: the key is open, and every length says how large its buffer is.
            let done = unsafe {
                RegEnumValueW(open, index, name.as_mut_ptr(), &mut name_len, std::ptr::null(), &mut kind, data.as_mut_ptr().cast(), &mut size)
            };
            if done != ERROR_SUCCESS {
                break;
            }
            if kind == REG_SZ {
                out.push(String::from_utf16_lossy(&data[..size as usize / 2]).trim_end_matches('\0').to_owned());
            }
        }
        // SAFETY: opened above and closed once.
        unsafe { RegCloseKey(open) };
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r"C:\Games\d2-server.exe";

    fn both(rules: &[&str]) -> Firewall {
        let kinds = [Kind { name: "Private", on: true, lets_in: false }, Kind { name: "Public", on: true, lets_in: false }];
        judge(&kinds, &rules.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>(), PROGRAM, 4000)
    }

    #[test]
    fn rules_of_the_program_and_the_port_decide() {
        const ALLOW: &str = r"v2.30|Action=Allow|Active=TRUE|Dir=In|Protocol=6|App=c:\games\D2-SERVER.exe|Name=x|";
        assert_eq!(both(&[]), Firewall::Held);
        assert_eq!(both(&[ALLOW]), Firewall::Open);
        assert_eq!(both(&[&ALLOW.replace("Protocol", "Profile=Private|Protocol")]), Firewall::Only("Private"));
        assert_eq!(both(&[ALLOW, &ALLOW.replace("Allow", "Block")]), Firewall::Held, "holding back wins");
        for other in ["Active=FALSE", "Dir=Out", "Protocol=17", "RA4=LocalSubnet", "LPort=4001", "LPort2_10=4001-4010", r"App=C:\other.exe"] {
            let key = other.split('=').next().unwrap();
            let kept: Vec<_> = ALLOW.split('|').filter(|part| !part.starts_with(&format!("{key}="))).collect();
            assert_eq!(both(&[&format!("{}|{other}|", kept.join("|"))]), Firewall::Held, "{other}");
        }
        assert_eq!(both(&["v2.30|Action=Allow|Active=TRUE|Dir=In|Protocol=6|LPort2_10=3990-4005|LPort=80|Name=x|"]), Firewall::Open);
    }

    #[test]
    fn a_firewall_that_is_off_or_absent_is_told_apart() {
        let kind = |on, lets_in| Kind { name: "Private", on, lets_in };
        assert_eq!(judge(&[kind(false, false)], &[], PROGRAM, 4000), Firewall::Open);
        assert_eq!(judge(&[kind(true, true)], &[], PROGRAM, 4000), Firewall::Open);
        assert_eq!(judge(&[], &[], PROGRAM, 4000), Firewall::Unknown);
    }

    #[cfg(windows)]
    #[test]
    fn the_rules_of_this_computer_can_be_read() {
        let (kinds, rules) = installed();
        assert_eq!(kinds.len(), 2);
        assert!(rules.iter().filter(|rule| rule.starts_with("v2.")).count() > 20, "{}", rules.len());
    }
}
