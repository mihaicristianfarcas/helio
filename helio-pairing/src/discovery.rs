//! LAN discovery over mDNS/DNS-SD, the way Moonlight finds Sunshine hosts.
//!
//! Helio Host advertises `_helio._udp.local.` with its tunnel port, and TXT
//! records for its id, its pairing port, its system (on Linux, with its
//! distribution: os-release's `ID`), and the hardware addresses to wake it
//! by. Helio browses for it, and shows each host with its system's mark.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

pub const SERVICE_TYPE: &str = "_helio._udp.local.";

/// Keeps the advertisement alive; dropping it withdraws the service.
pub struct Advertisement {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Drop for Advertisement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// `wake`: the hardware addresses of the host's network adapters, for
/// Wake-on-LAN (see [`crate::wake`]).
pub fn advertise(
    name: &str,
    id: &str,
    port: u16,
    pairing_port: u16,
    wake: &[crate::wake::Mac],
) -> Result<Advertisement, String> {
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    let host = format!("{}.local.", name.to_lowercase().replace(' ', "-"));
    let mut props = vec![
        ("id", id.to_string()),
        ("pair", pairing_port.to_string()),
        ("v", "3".to_string()),
        // "windows", "macos" or "linux": the client shows the system's mark.
        ("os", std::env::consts::OS.to_string()),
    ];
    if let Some(distro) = distro() {
        props.push(("distro", distro));
    }
    if !wake.is_empty() {
        props.push((
            "mac",
            wake.iter()
                .map(crate::wake::format)
                .collect::<Vec<_>>()
                .join(","),
        ));
    }
    let info = ServiceInfo::new(SERVICE_TYPE, name, &host, "", port, &props[..])
        .map_err(|e| e.to_string())?
        .enable_addr_auto();
    let fullname = info.get_fullname().to_string();
    daemon.register(info).map_err(|e| e.to_string())?;
    Ok(Advertisement { daemon, fullname })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub id: String,
    pub addresses: Vec<IpAddr>,
    pub port: u16,
    /// The host's system as it announces it ("windows", "macos", "linux");
    /// empty when the record has none.
    pub os: String,
    /// A Linux host's distribution, os-release's `ID` ("ubuntu", "fedora");
    /// empty when the record has none.
    pub distro: String,
    pub pairing_port: u16,
    /// Its network adapters, to wake it by (none when the record has none).
    pub wake: Vec<crate::wake::Mac>,
}

/// How good an address is for reaching a host found on the local network:
/// its private IPv4 first, then other IPv4, IPv6, and last the shared
/// 100.64/10 range (Tailscale and other overlays: a detour through a second
/// tunnel). `None`: unusable. A link-local IPv6 address comes without the
/// interface it belongs to, so nothing can send to it.
fn rank(a: &IpAddr) -> Option<u8> {
    match a {
        IpAddr::V4(v4) if v4.is_loopback() || v4.is_unspecified() => None,
        IpAddr::V4(v4) if v4.is_private() => Some(0),
        IpAddr::V4(v4) if v4.octets()[0] == 100 && v4.octets()[1] & 0xC0 == 64 => Some(3),
        IpAddr::V4(_) => Some(1),
        IpAddr::V6(v6) if v6.is_loopback() || v6.segments()[0] & 0xFFC0 == 0xFE80 => None,
        IpAddr::V6(_) => Some(2),
    }
}

/// Browse for `timeout`, returning every host that resolved, its best
/// address first (see [`rank`]).
pub fn browse(timeout: Duration) -> Result<Vec<Found>, String> {
    let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
    let rx = daemon.browse(SERVICE_TYPE).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    let mut found: HashMap<String, Found> = HashMap::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let prop = |k: &str| info.get_property_val_str(k).map(str::to_string);
                // A host resolves more than once (per interface, per record
                // type), each time with the addresses known so far: keep them all.
                let mut addresses: Vec<IpAddr> = info
                    .get_addresses()
                    .iter()
                    .map(|a| a.to_ip_addr())
                    .collect();
                if let Some(before) = found.get(info.get_fullname()) {
                    addresses.extend(
                        before
                            .addresses
                            .iter()
                            .filter(|a| !addresses.contains(a))
                            .copied()
                            .collect::<Vec<_>>(),
                    );
                }
                addresses.retain(|a| rank(a).is_some());
                addresses.sort_by_key(rank);
                let name = info
                    .get_fullname()
                    .trim_end_matches(SERVICE_TYPE)
                    .trim_end_matches('.')
                    .to_string();
                found.insert(
                    info.get_fullname().to_string(),
                    Found {
                        name,
                        id: prop("id").unwrap_or_default(),
                        addresses,
                        port: info.get_port(),
                        os: prop("os").unwrap_or_default(),
                        distro: prop("distro")
                            .and_then(|d| os_release_value(&d))
                            .unwrap_or_default(),
                        pairing_port: prop("pair").and_then(|p| p.parse().ok()).unwrap_or(47801),
                        wake: prop("mac")
                            .map(|m| crate::wake::parse_list(&m))
                            .unwrap_or_default(),
                    },
                );
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = daemon.shutdown();
    Ok(found.into_values().collect())
}

/// This Linux host's distribution, as os-release names it (its `ID`),
/// read where systemd's os-release(5) says to look: `/etc/os-release`, else
/// `/usr/lib/os-release`. None elsewhere, or when neither says.
fn distro() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| os_release_id(&text))
}

/// The most of an os-release value, or a `distro` record, kept: an `ID` is
/// lower-case letters, digits, `.`, `_` and `-` (os-release(5)), in a few
/// characters ("opensuse-tumbleweed" is the longest well known, 19).
const DISTRO_MAX: usize = 32;

/// os-release's `ID`, from its text: `KEY=value` lines, the value bare or
/// quoted. None when there is no `ID`, or it is not one.
fn os_release_id(text: &str) -> Option<String> {
    // The last assignment holds, as in the shell the file is written for.
    text.lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("ID="))
        .and_then(os_release_value)
}

/// An `ID` as os-release(5) allows it, unquoted; None when it is anything
/// else (also from the network: a record is not trusted).
fn os_release_value(raw: &str) -> Option<String> {
    let value = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
    (!value.is_empty() && value.len() <= DISTRO_MAX && value.chars().all(allowed))
        .then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::{os_release_id, os_release_value, rank};
    use std::net::IpAddr;

    #[test]
    fn the_distribution_is_os_releases_id_bare_or_quoted() {
        let ubuntu = "PRETTY_NAME=\"Ubuntu 24.04 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\n\
                      ID=ubuntu\nID_LIKE=debian\n";
        assert_eq!(os_release_id(ubuntu).as_deref(), Some("ubuntu"));
        let fedora = "NAME=\"Fedora Linux\"\nID=\"fedora\"\nVERSION_ID=40\n";
        assert_eq!(os_release_id(fedora).as_deref(), Some("fedora"));
        assert_eq!(os_release_id("ID='arch'").as_deref(), Some("arch"));
        assert_eq!(os_release_id("NAME=Linux\nID_LIKE=debian\n"), None);
    }

    #[test]
    fn a_distribution_that_is_not_an_id_is_dropped() {
        assert_eq!(os_release_value("Ubuntu"), None);
        assert_eq!(os_release_value("ubuntu linux"), None);
        assert_eq!(os_release_value(""), None);
        assert_eq!(os_release_value(&"a".repeat(33)), None);
        assert_eq!(
            os_release_value("opensuse-tumbleweed").as_deref(),
            Some("opensuse-tumbleweed")
        );
    }

    #[test]
    fn the_lan_address_beats_tailscale_and_link_local_is_dropped() {
        let mut v: Vec<IpAddr> = [
            "100.101.102.103",
            "fe80::ebc4:df97:2d24:4cd6",
            "192.168.1.20",
            "2001:db8::1",
            "127.0.0.1",
        ]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
        v.retain(|a| rank(a).is_some());
        v.sort_by_key(rank);
        let v: Vec<String> = v.iter().map(|a| a.to_string()).collect();
        assert_eq!(v, ["192.168.1.20", "2001:db8::1", "100.101.102.103"]);
    }
}
