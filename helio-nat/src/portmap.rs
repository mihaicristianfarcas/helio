//! Asking the router to forward the tunnel's port, as Sunshine does (`upnp.cpp`): UPnP IGD
//! first, then NAT-PMP. With a mapping, a client anywhere reaches the host
//! at the router's public address, with no hole punching (and past NATs
//! that defeat it on the host's side).
//!
//! Best effort: many routers have neither, and one behind another NAT (the
//! ISP's box, carrier-grade NAT) grants a mapping that opens nothing -- its
//! "public" address is private. That is found out here and the mapping
//! given back, so only a mapping that helps is used.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const SEARCH_FOR: Duration = Duration::from_millis(2500);
const HTTP_TIMEOUT: Duration = Duration::from_secs(4);
const NATPMP_PORT: u16 = 5351;
const DESCRIPTION: &str = "Helio Host";

/// A port the router forwards to this host.
#[derive(Debug, Clone)]
pub struct Mapping {
    /// Where clients on the internet reach the tunnel.
    pub external: SocketAddr,
    pub internal_port: u16,
    /// The lease the router granted (0: permanent on UPnP).
    pub lease: Duration,
    /// The lease originally asked for, used when renewing so a short grant or
    /// permanent fallback never shrinks future renewals (or deletes a NAT-PMP
    /// mapping with lifetime 0).
    requested_lease: Duration,
    how: How,
}

#[derive(Debug, Clone)]
enum How {
    Upnp {
        control: String,
        service: String,
        local: Ipv4Addr,
    },
    NatPmp {
        gateway: Ipv4Addr,
    },
}

impl Mapping {
    /// "UPnP" or "NAT-PMP".
    pub fn protocol(&self) -> &'static str {
        match self.how {
            How::Upnp { .. } => "UPnP",
            How::NatPmp { .. } => "NAT-PMP",
        }
    }

    /// Ask again before the lease runs out, and re-check the router's public
    /// address in case the ISP changed it (or put the router behind CGNAT).
    pub fn renew(&mut self) -> Result<(), String> {
        let ask = self.requested_lease.as_secs().max(1) as u32;
        match self.how.clone() {
            How::Upnp {
                control,
                service,
                local,
            } => {
                let external_ip = upnp_external_ip(&control, &service)?;
                if !is_public(external_ip) {
                    self.remove();
                    return Err(format!(
                        "the router's public address is now {external_ip} (behind another NAT)"
                    ));
                }
                let secs = add_upnp(
                    &control,
                    &service,
                    local,
                    self.internal_port,
                    self.external.port(),
                    ask,
                )?;
                self.external.set_ip(external_ip);
                self.lease = Duration::from_secs(secs as u64);
                Ok(())
            }
            How::NatPmp { gateway } => {
                let public = natpmp_public(gateway)?;
                if !is_public(IpAddr::V4(public)) {
                    self.remove();
                    return Err(format!(
                        "the router's public address is now {public} (behind another NAT)"
                    ));
                }
                let (ext, secs) =
                    natpmp_map(gateway, self.internal_port, self.external.port(), ask)?;
                self.external = SocketAddr::new(IpAddr::V4(public), ext);
                self.lease = Duration::from_secs(secs as u64);
                Ok(())
            }
        }
    }

    /// Give the port back.
    pub fn remove(&self) {
        let r = match &self.how {
            How::Upnp {
                control, service, ..
            } => soap(
                control,
                service,
                "DeletePortMapping",
                &[
                    ("NewRemoteHost", String::new()),
                    ("NewExternalPort", self.external.port().to_string()),
                    ("NewProtocol", "UDP".into()),
                ],
            )
            .map(|_| ()),
            How::NatPmp { gateway } => natpmp_map(*gateway, self.internal_port, 0, 0).map(|_| ()),
        };
        match r {
            Ok(()) => tracing::info!(
                protocol = self.protocol(),
                port = self.external.port(),
                "port mapping removed"
            ),
            Err(e) => tracing::debug!(error = e, "removing the port mapping"),
        }
    }
}

/// Map UDP `port` (the tunnel's) on the router for `lease`, at the same
/// port outside if it is free. Err says why not (no router that maps, or
/// one whose mapping would not reach the internet).
pub fn map(port: u16, lease: Duration) -> Result<Mapping, String> {
    let upnp = match map_upnp(port, lease) {
        Ok(m) => return usable(m),
        Err(e) => e,
    };
    let natpmp = match map_natpmp(port, lease) {
        Ok(m) => return usable(m),
        Err(e) => e,
    };
    Err(format!("UPnP: {upnp}; NAT-PMP: {natpmp}"))
}

/// A mapping whose outside address is private opens nothing: the router is
/// behind another NAT.
fn usable(m: Mapping) -> Result<Mapping, String> {
    if is_public(m.external.ip()) {
        return Ok(m);
    }
    let why = format!(
        "the router ({}) says its public address is {}: it is behind another NAT (the \
            ISP's box, or carrier-grade NAT), so a mapping on it would not reach the \
            internet",
        m.protocol(),
        m.external.ip()
    );
    m.remove();
    Err(why)
}

/// An address the internet can reach (global unicast: not private, shared,
/// loopback, link-local, multicast, broadcast, documentation, reserved or
/// unspecified).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                // 0.0.0.0/8: "this network" (RFC 1122).
                || o[0] == 0
                // 100.64.0.0/10: carrier-grade NAT (RFC 6598).
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                // 192.0.0.0/24: IETF protocol assignments (RFC 6890).
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                // 198.18.0.0/15: benchmarking (RFC 2544).
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                // 240.0.0.0/4: reserved for future use (RFC 1112).
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // Global unicast (2000::/3), excluding documentation (2001:db8::/32).
            // Automatically excludes ::1, ::, fc00::/7, fe80::/10, ff00::/8,
            // and IPv4-mapped addresses (::ffff:0:0/96).
            (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8)
        }
    }
}

// --- UPnP IGD ---------------------------------------------------------------

fn upnp_external_ip(control: &str, service: &str) -> Result<IpAddr, String> {
    let body = soap(control, service, "GetExternalIPAddress", &[])?;
    xml_value(&body, "NewExternalIPAddress")
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| "the router did not report an external address".into())
}

fn map_upnp(port: u16, lease: Duration) -> Result<Mapping, String> {
    let gateway = default_gateway();
    let (location, router) = discover(gateway)?;
    let (control, service) = igd_service(&location, Some(router))?;
    let local = local_ip_towards(router)?;
    let external_ip =
        upnp_external_ip(&control, &service).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    // Nothing to map on a router without a public address of its own.
    if !is_public(external_ip) {
        let said = if external_ip.is_unspecified() {
            "none".to_string()
        } else {
            external_ip.to_string()
        };
        return Err(format!(
            "the router has no public address ({said}): it is behind \
                another NAT (the ISP's box, or carrier-grade NAT)"
        ));
    }
    // Another device may hold the port: the next few are as good.
    let mut last = String::new();
    for external in port..port.saturating_add(4) {
        match add_upnp(
            &control,
            &service,
            local,
            port,
            external,
            lease.as_secs() as u32,
        ) {
            Ok(secs) => {
                return Ok(Mapping {
                    external: SocketAddr::new(external_ip, external),
                    internal_port: port,
                    lease: Duration::from_secs(secs as u64),
                    requested_lease: lease,
                    how: How::Upnp {
                        control,
                        service,
                        local,
                    },
                })
            }
            // 718: ConflictInMappingEntry.
            Err(e) if e.contains("718") => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Add (or refresh) the mapping; the lease granted, in seconds.
fn add_upnp(
    control: &str,
    service: &str,
    local: Ipv4Addr,
    internal: u16,
    external: u16,
    lease: u32,
) -> Result<u32, String> {
    let args = |lease: u32| {
        vec![
            ("NewRemoteHost", String::new()),
            ("NewExternalPort", external.to_string()),
            ("NewProtocol", "UDP".to_string()),
            ("NewInternalPort", internal.to_string()),
            ("NewInternalClient", local.to_string()),
            ("NewEnabled", "1".to_string()),
            ("NewPortMappingDescription", DESCRIPTION.to_string()),
            ("NewLeaseDuration", lease.to_string()),
        ]
    };
    match soap(control, service, "AddPortMapping", &args(lease)) {
        Ok(_) => Ok(lease),
        // 725: OnlyPermanentLeasesSupported.
        Err(e) if e.contains("725") => {
            soap(control, service, "AddPortMapping", &args(0)).map(|_| 0)
        }
        Err(e) => Err(e),
    }
}

/// The first Internet Gateway Device that answers an SSDP search: its
/// description's URL and IPv4 address. With the default gateway known, only
/// its answers count; without it, only a private/link-local responder other
/// than this machine counts, and its `LOCATION` must point back to itself.
fn discover(gateway: Option<Ipv4Addr>) -> Result<(String, Ipv4Addr), String> {
    // From the address that reaches the router, and to the router itself
    // as well as the group: a host with several networks (a VPN, virtual
    // adapters) may send the group's search out of another.
    let local = gateway
        .and_then(|g| local_ip_towards(g).ok())
        .unwrap_or(Ipv4Addr::UNSPECIFIED);
    let own_ips = local_ipv4s();
    let sock = UdpSocket::bind(SocketAddrV4::new(local, 0))
        .or_else(|_| UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)))
        .map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|e| e.to_string())?;
    let targets = [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
        "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
    ];
    let search = |st: &str| {
        format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nST: {st}\r\nMAN: \
                \"ssdp:discover\"\r\nMX: 2\r\n\r\n"
        )
    };
    let started = Instant::now();
    let mut buf = [0u8; 2048];
    let mut sent = 0;
    while started.elapsed() < SEARCH_FOR {
        // Twice, in case a datagram is lost.
        if sent < 2 && started.elapsed() >= Duration::from_millis(700) * sent {
            for st in targets {
                let _ = sock.send_to(search(st).as_bytes(), SSDP);
                if let Some(g) = gateway {
                    let _ = sock.send_to(search(st).as_bytes(), SocketAddrV4::new(g, 1900));
                }
            }
            sent += 1;
        }
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let IpAddr::V4(from_v4) = from.ip() else {
            continue;
        };
        let allowed = match gateway {
            Some(g) => from_v4 == g,
            None => {
                (from_v4.is_private() || from_v4.is_link_local())
                    && !from_v4.is_loopback()
                    && !own_ips.contains(&from_v4)
            }
        };
        if !allowed {
            continue;
        }
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some(loc) = header(&text, "location") {
            // Pin LOCATION to the gateway (or the LAN responder itself) so one
            // LAN device cannot steer HTTP requests onto another.
            if let Ok(ip) = checked_url_with(loc, Some(from_v4), &own_ips) {
                return Ok((loc.to_string(), ip));
            }
        }
    }
    Err("no router answered a UPnP search".into())
}

fn header<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The WAN IP (or PPP) connection service in the device's description:
/// its control URL (absolute) and type.
fn igd_service(location: &str, gateway: Option<Ipv4Addr>) -> Result<(String, String), String> {
    let router = checked_url(location, gateway)?;
    let (status, body) = http(location, "GET", &[], "")?;
    if status != 200 {
        return Err(format!("the router's description: HTTP {status}"));
    }
    let base = xml_value(&body, "URLBase")
        .map(|b| b.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| origin(location));
    let mut last_err = None;
    for block in body.split("<service>").skip(1) {
        let block = block.split("</service>").next().unwrap_or_default();
        let Some(ty) = xml_value(block, "serviceType") else {
            continue;
        };
        if !(ty.contains("WANIPConnection") || ty.contains("WANPPPConnection")) {
            continue;
        }
        let ty = ty.trim();
        if !is_wan_service(ty) {
            continue;
        }
        let Some(url) = xml_value(block, "controlURL") else {
            continue;
        };
        let url = url.trim();
        let control = if url.starts_with("http://") {
            url.to_string()
        } else {
            format!("{base}/{}", url.trim_start_matches('/'))
        };
        // Pin the control URL to the router that served the description: even
        // when `gateway` was None, the XML cannot redirect SOAP POSTs to
        // another LAN host.
        match checked_url(&control, Some(router)) {
            Ok(_) => return Ok((control, ty.to_string())),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| "the router offers no WAN connection service".into()))
}

/// Whether `ty` is `urn:schemas-upnp-org:service:WANIPConnection:N` or
/// `WANPPPConnection:N`. The type goes into a SOAP header and the XML
/// namespace of a request, so nothing else is let through.
fn is_wan_service(ty: &str) -> bool {
    let Some(rest) = ty.strip_prefix("urn:schemas-upnp-org:service:") else {
        return false;
    };
    let Some((name, version)) = rest.split_once(':') else {
        return false;
    };
    matches!(name, "WANIPConnection" | "WANPPPConnection")
        && !version.is_empty()
        && version.bytes().all(|b| b.is_ascii_digit())
}

fn local_ipv4s() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        })
        .collect()
}

/// The address a router's `http://` URL names, if the URL is one the host
/// may talk to: an IPv4 literal (with an optional non-zero port) that is the
/// default gateway, or, with none known, a private or link-local address that
/// is not this machine; and a path with no spaces or control characters, which
/// would otherwise break the request line.
fn checked_url(url: &str, gateway: Option<Ipv4Addr>) -> Result<Ipv4Addr, String> {
    checked_url_with(url, gateway, &local_ipv4s())
}

fn checked_url_with(
    url: &str,
    gateway: Option<Ipv4Addr>,
    own_ips: &[Ipv4Addr],
) -> Result<Ipv4Addr, String> {
    let bad = |why: &str| format!("the router's URL is not one to use ({why}): {url:.80}");
    let rest = url.strip_prefix("http://").ok_or_else(|| bad("not http"))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    if path.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return Err(bad("odd characters in the path"));
    }
    let ip = match authority.parse::<SocketAddrV4>() {
        Ok(a) if a.port() != 0 => *a.ip(),
        Ok(_) => return Err(bad("port 0")),
        Err(_) => authority
            .parse::<Ipv4Addr>()
            .map_err(|_| bad("not an IPv4 address"))?,
    };
    let fine = match gateway {
        Some(g) => ip == g,
        None => {
            (ip.is_private() || ip.is_link_local()) && !ip.is_loopback() && !own_ips.contains(&ip)
        }
    };
    if fine {
        Ok(ip)
    } else {
        Err(bad("not the router"))
    }
}

/// Call `action` on the service; the response body, or its error code.
fn soap(
    control: &str,
    service: &str,
    action: &str,
    args: &[(&str, String)],
) -> Result<String, String> {
    let mut inner = String::new();
    for (k, v) in args {
        inner.push_str(&format!("<{k}>{}</{k}>", xml_escape(v)));
    }
    let body = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
            s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\">{inner}</u:{action}></s:Body></s:Envelope>\r\n"
    );
    let soap_action = format!("\"{service}#{action}\"");
    let headers = [
        ("Content-Type", "text/xml; charset=\"utf-8\""),
        ("SOAPAction", soap_action.as_str()),
    ];
    let (status, resp) = http(control, "POST", &headers, &body)?;
    if status == 200 {
        return Ok(resp);
    }
    let code = xml_value(&resp, "errorCode").unwrap_or_default();
    let desc = xml_value(&resp, "errorDescription").unwrap_or_default();
    Err(
        format!("{action}: HTTP {status} {} {}", code.trim(), desc.trim())
            .trim()
            .to_string(),
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The text of the first `<name>` element (any namespace prefix).
fn xml_value(xml: &str, name: &str) -> Option<String> {
    let mut rest = xml;
    loop {
        let open = rest.find('<')?;
        rest = &rest[open + 1..];
        let end = rest.find('>')?;
        let tag = &rest[..end];
        let local = tag.split_whitespace().next().unwrap_or_default();
        let local = local.rsplit(':').next().unwrap_or(local);
        if local == name && !tag.ends_with('/') {
            let body = &rest[end + 1..];
            let close = body.find("</")?;
            return Some(body[..close].to_string());
        }
    }
}

fn origin(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    format!("http://{host}")
}

/// Whether a raw HTTP response has received its full body according to
/// `Content-Length` or `Transfer-Encoding: chunked`, so a router that ignores
/// `Connection: close` does not stall the request until the read timeout.
fn response_complete(raw: &[u8]) -> bool {
    let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..pos]);
    let body = &raw[pos + 4..];
    if header(&head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        return chunked_complete(body);
    }
    if let Some(len) = header(&head, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        return body.len() >= len;
    }
    false
}

fn chunked_complete(mut b: &[u8]) -> bool {
    loop {
        let Some(crlf) = b.windows(2).position(|w| w == b"\r\n") else {
            return false;
        };
        let Ok(line) = std::str::from_utf8(&b[..crlf]) else {
            return false;
        };
        let Ok(n) = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16) else {
            return false;
        };
        b = &b[crlf + 2..];
        if n == 0 {
            return b.starts_with(b"\r\n") || b.windows(4).any(|w| w == b"\r\n\r\n");
        }
        let Some(next) = n.checked_add(2).and_then(|skip| b.get(skip..)) else {
            return false;
        };
        b = next;
    }
}

/// A plain HTTP/1.1 request: (status, body).
fn http(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Result<(u16, String), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("not an http URL: {url}"))?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    // Parse IPv4 literals directly so no DNS lookup can ever happen here.
    let addr: SocketAddr = match hostport.parse::<SocketAddrV4>() {
        Ok(a) if a.port() != 0 => SocketAddr::V4(a),
        Ok(_) => return Err("port 0".into()),
        Err(_) => {
            let ip: Ipv4Addr = hostport.parse().map_err(|_| "not an IPv4 address")?;
            SocketAddr::V4(SocketAddrV4::new(ip, 80))
        }
    };
    let mut s =
        TcpStream::connect_timeout(&addr, HTTP_TIMEOUT).map_err(|e| format!("{addr}: {e}"))?;
    s.set_write_timeout(Some(HTTP_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\n");
    if method == "POST" || !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;

    // One overall deadline across the entire response: a per-read timeout alone
    // lets a slow-loris peer trickle 1 byte every few seconds and stall the
    // host's presence thread indefinitely.
    const MAX_RESPONSE: usize = 1 << 20;
    let deadline = Instant::now() + HTTP_TIMEOUT;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    while raw.len() < MAX_RESPONSE {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let _ = s.set_read_timeout(Some(remaining));
        let cap = (MAX_RESPONSE - raw.len()).min(chunk.len());
        match s.read(&mut chunk[..cap]) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if response_complete(&raw) {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, content) = text
        .split_once("\r\n\r\n")
        .ok_or("an incomplete HTTP answer")?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or("an HTTP answer without a status")?;
    let chunked =
        header(head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    Ok((
        status,
        if chunked {
            unchunk(content)
        } else {
            content.to_string()
        },
    ))
}

fn unchunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else {
            break;
        };
        // `get`: the answer is decoded lossily and a size may end inside a
        // character; slicing there would panic.
        let (Some(chunk), Some(after)) = (rest.get(..n), rest.get(n..)) else {
            break;
        };
        if n == 0 {
            break;
        }
        out.push_str(chunk);
        s = after.trim_start_matches("\r\n");
    }
    out
}

/// This host's address on the network that reaches `to`.
fn local_ip_towards(to: Ipv4Addr) -> Result<Ipv4Addr, String> {
    let s =
        UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
    s.connect(SocketAddrV4::new(to, 1900))
        .map_err(|e| e.to_string())?;
    match s.local_addr().map_err(|e| e.to_string())?.ip() {
        IpAddr::V4(v4) => Ok(v4),
        IpAddr::V6(_) => Err("no IPv4 address towards the router".into()),
    }
}

// --- NAT-PMP (RFC 6886) -----------------------------------------------------

fn map_natpmp(port: u16, lease: Duration) -> Result<Mapping, String> {
    let gateway = default_gateway().ok_or("no default gateway found")?;
    let public = natpmp_public(gateway)?;
    if !is_public(IpAddr::V4(public)) {
        return Err(format!(
            "the router (NAT-PMP) says its public address is {public}: it is behind another NAT \
                (the ISP's box, or carrier-grade NAT), so a mapping on it would not reach the \
                internet"
        ));
    }
    let ask = lease.as_secs().max(1) as u32;
    let (external, secs) = natpmp_map(gateway, port, port, ask)?;
    Ok(Mapping {
        external: SocketAddr::new(IpAddr::V4(public), external),
        internal_port: port,
        lease: Duration::from_secs(secs as u64),
        requested_lease: lease,
        how: How::NatPmp { gateway },
    })
}

/// One request, retried with the RFC's back-off (250 ms, doubling) for a
/// few seconds; the answer.
fn natpmp_ask(gateway: Ipv4Addr, req: &[u8], answer_op: u8) -> Result<Vec<u8>, String> {
    let s =
        UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
    s.connect(SocketAddrV4::new(gateway, NATPMP_PORT))
        .map_err(|e| e.to_string())?;
    let mut wait = Duration::from_millis(250);
    let mut buf = [0u8; 64];
    for _ in 0..4 {
        s.send(req).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + wait;
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if rem.is_zero() {
                break;
            }
            s.set_read_timeout(Some(rem)).map_err(|e| e.to_string())?;
            let Ok(n) = s.recv(&mut buf) else { break };
            if n >= 4 && buf[0] == 0 && buf[1] == answer_op {
                let result = u16::from_be_bytes([buf[2], buf[3]]);
                if result != 0 {
                    return Err(match result {
                        1 => "unsupported version".into(),
                        2 => "refused (turned off on the router)".into(),
                        3 => "network failure (the router has no public address)".into(),
                        4 => "out of resources".into(),
                        5 => "unsupported request".into(),
                        n => format!("error {n}"),
                    });
                }
                return Ok(buf[..n].to_vec());
            }
        }
        wait *= 2;
    }
    Err("the router did not answer".into())
}

fn natpmp_public(gateway: Ipv4Addr) -> Result<Ipv4Addr, String> {
    let a = natpmp_ask(gateway, &[0, 0], 128)?;
    let ip: [u8; 4] = a
        .get(8..12)
        .ok_or("a short answer")?
        .try_into()
        .map_err(|_| "a short answer")?;
    Ok(Ipv4Addr::from(ip))
}

/// Parse a NAT-PMP UDP mapping response (RFC 6886 §3.3), verifying that it is
/// for `internal` and, for a non-zero mapping request, grants a usable port
/// and non-zero lifetime (0 means destroyed/not created).
fn parse_natpmp_map_reply(a: &[u8], internal: u16, lifetime: u32) -> Result<(u16, u32), String> {
    let got_internal = u16::from_be_bytes(
        a.get(8..10)
            .ok_or("a short answer")?
            .try_into()
            .map_err(|_| "a short answer")?,
    );
    if got_internal != internal {
        return Err(format!(
            "the router answered for internal port {got_internal}, not {internal}"
        ));
    }
    let ext = u16::from_be_bytes(
        a.get(10..12)
            .ok_or("a short answer")?
            .try_into()
            .map_err(|_| "a short answer")?,
    );
    let secs = u32::from_be_bytes(
        a.get(12..16)
            .ok_or("a short answer")?
            .try_into()
            .map_err(|_| "a short answer")?,
    );
    if lifetime > 0 && (ext == 0 || secs == 0) {
        return Err("the router refused to create the mapping".into());
    }
    Ok((ext, secs))
}

/// Map UDP `internal` (lifetime 0: remove it); the port outside and the
/// lifetime granted.
fn natpmp_map(
    gateway: Ipv4Addr,
    internal: u16,
    external: u16,
    lifetime: u32,
) -> Result<(u16, u32), String> {
    let mut req = vec![0, 1, 0, 0];
    req.extend_from_slice(&internal.to_be_bytes());
    req.extend_from_slice(&external.to_be_bytes());
    req.extend_from_slice(&lifetime.to_be_bytes());
    let a = natpmp_ask(gateway, &req, 129)?;
    parse_natpmp_map_reply(&a, internal, lifetime)
}

/// Parse Linux's `/proc/net/route`, picking the lowest-metric `/0` default
/// route with `RTF_UP | RTF_GATEWAY`.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_net_route(table: &str) -> Option<Ipv4Addr> {
    let mut best: Option<(u32, Ipv4Addr)> = None;
    for line in table.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        // Destination 0.0.0.0, Mask 0.0.0.0, Flags has RTF_UP (1) | RTF_GATEWAY (2).
        if f.len() > 7 && f[1] == "00000000" && f[7] == "00000000" {
            let Ok(flags) = u32::from_str_radix(f[3], 16) else {
                continue;
            };
            if flags & 0x3 != 0x3 {
                continue;
            }
            let Ok(g) = u32::from_str_radix(f[2], 16) else {
                continue;
            };
            if g != 0 {
                let metric = f[6].parse::<u32>().unwrap_or(u32::MAX);
                let ip = Ipv4Addr::from(g.to_ne_bytes());
                if best.is_none_or(|(m, _)| metric < m) {
                    best = Some((metric, ip));
                }
            }
        }
    }
    best.map(|(_, ip)| ip)
}

/// The router: the default route's next hop.
pub fn default_gateway() -> Option<Ipv4Addr> {
    #[cfg(target_os = "linux")]
    {
        let table = std::fs::read_to_string("/proc/net/route").ok()?;
        parse_proc_net_route(&table)
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/sbin/route")
            .args(["-n", "get", "default"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines()
            .find_map(|l| l.trim().strip_prefix("gateway:"))
            .and_then(|g| g.trim().parse().ok())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashes on the user's desktop.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Absolute path: helio-host runs as SYSTEM on Windows, so never resolve
        // `route` through PATH or the current directory.
        let route = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
            .join(r"System32\route.exe");
        let out = std::process::Command::new(route)
            .args(["print", "-4", "0.0.0.0"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines().find_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 3 && f[0] == "0.0.0.0" && f[1] == "0.0.0.0")
                .then(|| f[2].parse().ok())
                .flatten()
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_addresses() {
        for private in [
            "192.168.0.1",
            "10.1.2.3",
            "172.16.5.4",
            "100.64.1.1",
            "100.127.255.255",
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "169.254.1.1",
            "192.0.0.1",
            "198.18.0.1",
            "203.0.113.7",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:127.0.0.1",
            "::ffff:1.1.1.1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
        for public in ["1.1.1.1", "8.8.8.8", "100.128.0.1", "2606:4700:4700::1111"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }

    #[test]
    fn descriptions_and_answers_are_read() {
        let desc = r#"<?xml version="1.0"?><root><URLBase>http://192.168.0.1:1900/</URLBase><device><serviceList>
            <service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType><controlURL>/ctl/L3F</controlURL></service>
            </serviceList><deviceList><device><serviceList>
            <service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
            <controlURL>/ctl/IPConn</controlURL></service></serviceList></device></deviceList></device></root>"#;
        assert_eq!(
            xml_value(desc, "URLBase").as_deref(),
            Some("http://192.168.0.1:1900/")
        );
        let answer = r#"<s:Envelope><s:Body><u:GetExternalIPAddressResponse xmlns:u="x"><NewExternalIPAddress>203.0.113.7</NewExternalIPAddress></u:GetExternalIPAddressResponse></s:Body></s:Envelope>"#;
        assert_eq!(
            xml_value(answer, "NewExternalIPAddress").as_deref(),
            Some("203.0.113.7")
        );
        let fault = "<s:Fault><detail><UPnPError><errorCode>718</errorCode><errorDescription>ConflictInMappingEntry</errorDescription></UPnPError></detail></s:Fault>";
        assert_eq!(xml_value(fault, "errorCode").as_deref(), Some("718"));
        assert_eq!(
            checked_url_with("http://192.168.0.1:1900/ctl/IPConn", None, &[]),
            Ok(Ipv4Addr::new(192, 168, 0, 1))
        );
        assert_eq!(
            origin("http://192.168.0.1:1900/rootDesc.xml"),
            "http://192.168.0.1:1900"
        );
        assert_eq!(
            unchunk("5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"),
            "hello world"
        );
        assert_eq!(
            header("HTTP/1.1 200 OK\r\nLOCATION: http://x/y\r\n", "location"),
            Some("http://x/y")
        );
    }

    #[test]
    fn a_chunk_size_inside_a_character_is_not_a_panic() {
        // U+FFFD is three bytes: sizes 1 and 2 end inside it.
        for size in ["1", "2", "4"] {
            let body = format!("{size}\r\n{}\r\n0\r\n\r\n", '\u{fffd}');
            let _ = unchunk(&body);
        }
        assert_eq!(unchunk("3\r\n\u{fffd}\r\n0\r\n\r\n"), "\u{fffd}");
    }

    #[test]
    fn only_the_router_is_a_router() {
        let gw = Some(Ipv4Addr::new(192, 168, 0, 1));
        let own = [Ipv4Addr::new(192, 168, 0, 42)];
        let ok = |u: &str, g| checked_url_with(u, g, &own).is_ok();
        assert!(ok("http://192.168.0.1:1900/rootDesc.xml", gw));
        assert!(ok("http://192.168.0.1/ctl/IPConn", gw));
        assert!(!ok("http://192.168.0.1:0/x", gw), "port 0");
        assert!(!ok("http://192.168.0.77:1900/x", gw), "another device");
        assert!(!ok("http://127.0.0.1:8080/x", gw), "this machine");
        assert!(
            !ok("http://127.0.0.1:8080/x", None),
            "this machine, no gateway"
        );
        assert!(
            !ok("http://192.168.0.42:1900/x", None),
            "this machine's own LAN IP, no gateway"
        );
        assert!(!ok("http://203.0.113.7/x", None), "a public address");
        assert!(
            ok("http://192.168.0.77/x", None),
            "a LAN address, no gateway"
        );
        assert!(!ok("https://192.168.0.1/x", gw));
        assert!(!ok("http://192.168.0.1@127.0.0.1/x", gw));
        assert!(!ok("http://router.local/x", gw), "a name");
        assert!(!ok("http://192.168.0.1/x y", gw), "a space");
        assert!(!ok("http://192.168.0.1/x\r\nHost: a", gw), "a header");
    }

    #[test]
    fn natpmp_reply_checks_internal_port_and_nonzero_grant() {
        let make = |internal: u16, ext: u16, secs: u32| {
            let mut r = vec![0u8, 129, 0, 0, 0, 0, 0, 1];
            r.extend_from_slice(&internal.to_be_bytes());
            r.extend_from_slice(&ext.to_be_bytes());
            r.extend_from_slice(&secs.to_be_bytes());
            r
        };
        assert_eq!(
            parse_natpmp_map_reply(&make(47800, 47800, 3600), 47800, 3600),
            Ok((47800, 3600))
        );
        assert!(parse_natpmp_map_reply(&make(9999, 47800, 3600), 47800, 3600).is_err());
        assert!(parse_natpmp_map_reply(&make(47800, 0, 3600), 47800, 3600).is_err());
        assert!(parse_natpmp_map_reply(&make(47800, 47800, 0), 47800, 3600).is_err());
        // Removal request (lifetime 0) legitimately returns ext=0, secs=0.
        assert_eq!(
            parse_natpmp_map_reply(&make(47800, 0, 0), 47800, 0),
            Ok((0, 0))
        );
    }

    #[test]
    fn http_response_completion_detects_content_length_and_chunked() {
        assert!(!response_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel"
        ));
        assert!(response_complete(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello"
        ));
        assert!(!response_complete(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"
        ));
        assert!(response_complete(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n"
        ));
    }

    #[test]
    fn http_does_not_wait_for_keepalive_close() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 512];
            let _ = s.read(&mut req);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
            // Keep the connection open longer than the test waits.
            std::thread::sleep(Duration::from_secs(2));
        });
        let started = Instant::now();
        let (status, body) = http(&format!("http://{addr}/desc.xml"), "GET", &[], "").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "hello");
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(server);
    }

    #[test]
    fn linux_route_parser_picks_lowest_metric_default_gateway() {
        let gw_a = format!("{:08X}", u32::from_ne_bytes([192, 168, 1, 1]));
        let gw_b = format!("{:08X}", u32::from_ne_bytes([10, 0, 0, 1]));
        let gw_vpn = format!("{:08X}", u32::from_ne_bytes([10, 8, 0, 1]));
        let table = format!(
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             tun0\t00000000\t{gw_vpn}\t0003\t0\t0\t10\t00000080\t0\t0\t0\n\
             eth1\t00000000\t{gw_b}\t0001\t0\t0\t50\t00000000\t0\t0\t0\n\
             wlan0\t00000000\t{gw_b}\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
             eth0\t00000000\t{gw_a}\t0003\t0\t0\t100\t00000000\t0\t0\t0\n"
        );
        assert_eq!(
            parse_proc_net_route(&table),
            Some(Ipv4Addr::new(192, 168, 1, 1))
        );
    }

    #[test]
    fn only_wan_connection_services_are_used() {
        assert!(is_wan_service(
            "urn:schemas-upnp-org:service:WANIPConnection:1"
        ));
        assert!(is_wan_service(
            "urn:schemas-upnp-org:service:WANPPPConnection:2"
        ));
        for bad in [
            "urn:schemas-upnp-org:service:WANIPConnection:1\r\nX: y",
            "urn:schemas-upnp-org:service:WANIPConnection:",
            "urn:evil:service:WANIPConnection:1",
            "WANIPConnection",
            "urn:schemas-upnp-org:service:WANIPConnection:1\"><x/>",
        ] {
            assert!(!is_wan_service(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_lan_device_cannot_steer_the_hosts_requests() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/rootDesc.xml", listener.local_addr().unwrap());
        for gateway in [None, Some(Ipv4Addr::new(192, 168, 0, 1))] {
            assert!(igd_service(&url, gateway).is_err());
        }
        assert!(
            listener.accept().is_err(),
            "the host connected to a device that is not the router"
        );
    }

    /// Against this network's router, when asked: HELIO_PORTMAP_TEST=1.
    #[test]
    fn maps_on_this_network() {
        if std::env::var("HELIO_PORTMAP_TEST").is_err() {
            return;
        }
        println!("gateway: {:?}", default_gateway());
        match map(47899, Duration::from_secs(120)) {
            Ok(m) => {
                println!("mapped: {m:?}");
                m.remove();
            }
            Err(e) => println!("no mapping: {e}"),
        }
    }
}
