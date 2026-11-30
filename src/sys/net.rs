//! Network interfaces (/proc/net/dev, sysfs, getifaddrs) and open
//! TCP/UDP sockets (/proc/net/{tcp,udp}{,6}) with their owning process.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use super::util::{rate, read, read_line, read_u64};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfKind {
    Wifi,
    Ethernet,
    Loopback,
    Vpn,
    Virtual,
}

impl IfKind {
    pub fn label(self) -> &'static str {
        match self {
            IfKind::Wifi => "Wi-Fi",
            IfKind::Ethernet => "Ethernet",
            IfKind::Loopback => "Loopback",
            IfKind::Vpn => "VPN/tunnel",
            IfKind::Virtual => "Virtual",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Iface {
    pub name: String,
    pub kind: IfKind,
    pub up: bool,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub errors: u64,
    pub drops: u64,
    pub addrs: Vec<IpAddr>,
    pub speed_mbps: Option<u64>,
    /// Signal quality 0–100 and level in dBm.
    pub wifi: Option<(u8, i32)>,
}

#[derive(Default)]
pub struct NetSampler {
    prev: HashMap<String, (u64, u64)>,
    at: Option<Instant>,
}

/// name, rx bytes, tx bytes, errors, drops
fn parse_dev(text: &str) -> Vec<(String, u64, u64, u64, u64)> {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let v: Vec<u64> = rest.split_whitespace().map(|x| x.parse().unwrap_or(0)).collect();
            let g = |i: usize| v.get(i).copied().unwrap_or(0);
            Some((name.trim().to_string(), g(0), g(8), g(2) + g(10), g(3) + g(11)))
        })
        .collect()
}

fn parse_wireless(text: &str) -> HashMap<String, (u8, i32)> {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let f: Vec<&str> = rest.split_whitespace().collect();
            let q: f32 = f.get(1)?.trim_end_matches('.').parse().ok()?;
            let lvl: f32 = f.get(2)?.trim_end_matches('.').parse().ok()?;
            Some((name.trim().to_string(), ((q / 70.0 * 100.0).clamp(0.0, 100.0)) as u8, lvl as i32))
        })
        .map(|(n, q, l)| (n, (q, l)))
        .collect()
}

fn kind(name: &str) -> IfKind {
    let sys = format!("/sys/class/net/{name}");
    let ty = read_u64(format!("{sys}/type")).unwrap_or(1);
    if ty == 772 {
        IfKind::Loopback
    } else if std::path::Path::new(&format!("{sys}/wireless")).exists() || std::path::Path::new(&format!("{sys}/phy80211")).exists() {
        IfKind::Wifi
    } else if ty == 65534 || name.starts_with("tun") || name.starts_with("wg") || name.starts_with("tailscale") {
        IfKind::Vpn
    } else if std::path::Path::new(&format!("{sys}/device")).exists() {
        IfKind::Ethernet
    } else {
        IfKind::Virtual
    }
}

/// Every address assigned to each interface.
fn addresses() -> HashMap<String, Vec<IpAddr>> {
    let mut out: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a linked list that we walk read-only and free once.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
            let ip = match (*ifa.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)))
                }
                libc::AF_INET6 => {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    IpAddr::V6(Ipv6Addr::from(a.sin6_addr.s6_addr))
                }
                _ => continue,
            };
            out.entry(name).or_default().push(ip);
        }
        libc::freeifaddrs(head);
    }
    out
}

impl NetSampler {
    pub fn sample(&mut self) -> Vec<Iface> {
        let now = Instant::now();
        let secs = self.at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.at = Some(now);
        let wifi = parse_wireless(&read("/proc/net/wireless").unwrap_or_default());
        let mut addrs = addresses();
        let mut next = HashMap::new();
        let mut out = Vec::new();
        for (name, rx, tx, errors, drops) in parse_dev(&read("/proc/net/dev").unwrap_or_default()) {
            let (prx, ptx) = self.prev.get(&name).copied().unwrap_or((rx, tx));
            let sys = format!("/sys/class/net/{name}");
            let oper = read_line(format!("{sys}/operstate")).unwrap_or_default();
            let k = kind(&name);
            out.push(Iface {
                kind: k,
                up: oper == "up" || (oper == "unknown" && k != IfKind::Ethernet),
                rx_bps: rate(rx, prx, secs),
                tx_bps: rate(tx, ptx, secs),
                rx_total: rx,
                tx_total: tx,
                errors,
                drops,
                addrs: addrs.remove(&name).unwrap_or_default(),
                speed_mbps: read_u64(format!("{sys}/speed")).filter(|&s| s > 0 && s < 1_000_000),
                wifi: wifi.get(&name).copied(),
                name: name.clone(),
            });
            next.insert(name, (rx, tx));
        }
        // Physical first, then by name.
        out.sort_by_key(|i| (i.kind == IfKind::Loopback, i.kind == IfKind::Virtual, !i.up, i.name.clone()));
        self.prev = next;
        out
    }
}

// ---------------------------------------------------------------- sockets

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Clone, Debug)]
pub struct Socket {
    pub proto: Proto,
    pub local: SocketAddr,
    pub remote: Option<SocketAddr>,
    pub state: &'static str,
    pub uid: u32,
    pub inode: u64,
    pub pid: Option<i32>,
    pub process: String,
}

impl Socket {
    pub fn listening(&self) -> bool {
        self.state == "listening" || (self.proto == Proto::Udp && self.remote.is_none())
    }
}

fn tcp_state(code: u8) -> &'static str {
    match code {
        0x01 => "connected",
        0x02 => "connecting",
        0x03 => "accepting",
        0x04 | 0x05 => "closing",
        0x06 => "time-wait",
        0x07 => "closed",
        0x08 => "close-wait",
        0x09 => "last-ack",
        0x0A => "listening",
        0x0B => "closing",
        _ => "unknown",
    }
}

fn parse_addr(s: &str) -> Option<SocketAddr> {
    let (ip, port) = s.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match ip.len() {
        8 => IpAddr::V4(Ipv4Addr::from(u32::from_str_radix(ip, 16).ok()?.swap_bytes())),
        32 => {
            // Four host-endian 32-bit words.
            let mut b = [0u8; 16];
            for w in 0..4 {
                let v = u32::from_str_radix(&ip[w * 8..w * 8 + 8], 16).ok()?;
                b[w * 4..w * 4 + 4].copy_from_slice(&v.swap_bytes().to_be_bytes());
            }
            let v6 = Ipv6Addr::from(b);
            v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

pub fn parse_sockets(text: &str, proto: Proto) -> Vec<Socket> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let local = parse_addr(f.get(1)?)?;
            let remote = parse_addr(f.get(2)?).filter(|r| r.port() != 0 || !r.ip().is_unspecified());
            let code = u8::from_str_radix(f.get(3)?, 16).ok()?;
            let state = match proto {
                Proto::Tcp => tcp_state(code),
                Proto::Udp if remote.is_some() => "connected",
                Proto::Udp => "open",
            };
            Some(Socket {
                proto,
                local,
                remote,
                state,
                uid: f.get(7)?.parse().ok()?,
                inode: f.get(9)?.parse().ok()?,
                pid: None,
                process: String::new(),
            })
        })
        .collect()
}

/// All TCP and UDP sockets, owners filled from `owners` (socket inode → pid, name).
pub fn sockets(owners: &HashMap<u64, (i32, String)>) -> Vec<Socket> {
    let mut out = Vec::new();
    for (file, proto) in [("tcp", Proto::Tcp), ("tcp6", Proto::Tcp), ("udp", Proto::Udp), ("udp6", Proto::Udp)] {
        out.extend(parse_sockets(&read(format!("/proc/net/{file}")).unwrap_or_default(), proto));
    }
    for s in &mut out {
        if let Some((pid, name)) = owners.get(&s.inode) {
            s.pid = Some(*pid);
            s.process = name.clone();
        }
    }
    // A socket in TIME_WAIT has no inode and no owner left; keep it, it's real traffic history.
    out
}

/// Common port names, so `:443` reads as https.
pub fn service(port: u16) -> Option<&'static str> {
    Some(match port {
        20 | 21 => "ftp",
        22 => "ssh",
        25 | 465 | 587 => "smtp",
        53 => "dns",
        67 | 68 => "dhcp",
        80 => "http",
        123 => "ntp",
        143 | 993 => "imap",
        443 => "https",
        631 => "ipp",
        853 => "dns-tls",
        1900 => "ssdp",
        3306 => "mysql",
        5353 => "mdns",
        5432 => "postgres",
        6379 => "redis",
        8080 => "http-alt",
        41641 => "tailscale",
        51820 => "wireguard",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_socket_line() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:A197 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 788786 1 0 100 0 0 10 0\n";
        let s = parse_sockets(t, Proto::Tcp);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].local, "127.0.0.1:41367".parse().unwrap());
        assert!(s[0].remote.is_none());
        assert_eq!(s[0].state, "listening");
        assert_eq!((s[0].uid, s[0].inode), (1000, 788786));
    }

    #[test]
    fn v6_addresses() {
        assert_eq!(parse_addr("00000000000000000000000001000000:0016"), Some("[::1]:22".parse().unwrap()));
        assert_eq!(parse_addr("0000000000000000FFFF00000100007F:0050"), Some("127.0.0.1:80".parse().unwrap()));
    }

    #[test]
    fn dev_lines() {
        let t = "Inter-|   Receive\n face |bytes\n  wlan0: 1000 10 1 2 0 0 0 0 2000 20 3 4 0 0 0 0\n";
        assert_eq!(parse_dev(t), vec![("wlan0".to_string(), 1000, 2000, 4, 6)]);
    }

    #[test]
    fn wireless() {
        let t = "h1\nh2\n wlan0: 0000   58.  -52.  -256        0      0      0      0      0        0\n";
        assert_eq!(parse_wireless(t).get("wlan0"), Some(&(82, -52)));
    }
}
