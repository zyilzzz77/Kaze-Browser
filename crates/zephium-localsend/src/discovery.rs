//! On-demand multi-interface UDP multicast discovery (224.0.0.167:53317),
//! physical LAN interface enumeration, ARP neighbor probing, and bounded `/24`
//! HTTP/HTTPS fallback scan.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::{watch, Semaphore};

use crate::protocol::{
    normalize_fingerprint, AnnouncementMessage, LocalSendDiagnostics, LocalSendError, PeerInfo,
    ProtocolKind, RegisterDto, DEFAULT_PORT, MULTICAST_ADDR,
};
use crate::tls::DeviceIdentity;

const ANNOUNCE_BURST_DELAYS: [Duration; 3] = [
    Duration::from_millis(0),
    Duration::from_millis(400),
    Duration::from_millis(1500),
];
const REGISTER_REPLY_TIMEOUT: Duration = Duration::from_millis(1500);
const FALLBACK_PROBE_TIMEOUT: Duration = Duration::from_millis(450);
const FALLBACK_CONCURRENCY: usize = 48;
const MAX_ARP_NEIGHBORS: usize = 128;
const MAX_FALLBACK_INTERFACES: usize = 2;
const MAX_CONSECUTIVE_RECV_ERRORS: u32 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanInterface {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub is_physical: bool,
}

#[derive(Default)]
struct DiagnosticsMeta {
    multicast_interfaces: Vec<String>,
    multicast_error: Option<String>,
    last_discovery_error: Option<String>,
}

#[derive(Default)]
pub struct DiagnosticsCounters {
    pub packets_sent: AtomicU64,
    pub packets_received: AtomicU64,
    pub parse_errors: AtomicU64,
    pub register_ok: AtomicU64,
    pub register_failed: AtomicU64,
    pub subnet_scan_hits: AtomicU64,
    meta: Mutex<DiagnosticsMeta>,
}

impl DiagnosticsCounters {
    pub fn reset_session(&self) {
        self.packets_sent.store(0, Ordering::Relaxed);
        self.packets_received.store(0, Ordering::Relaxed);
        self.parse_errors.store(0, Ordering::Relaxed);
        self.register_ok.store(0, Ordering::Relaxed);
        self.register_failed.store(0, Ordering::Relaxed);
        self.subnet_scan_hits.store(0, Ordering::Relaxed);
        let mut meta = self
            .meta
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        meta.multicast_interfaces.clear();
        meta.multicast_error = None;
        meta.last_discovery_error = None;
    }

    pub fn set_multicast_state(&self, interfaces: Vec<String>, error: Option<String>) {
        let mut meta = self
            .meta
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        meta.multicast_interfaces = interfaces;
        meta.multicast_error = error;
    }

    pub fn set_last_error(&self, err: String) {
        let mut meta = self
            .meta
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        meta.last_discovery_error = Some(err);
    }

    pub fn snapshot(&self) -> LocalSendDiagnostics {
        let meta = self
            .meta
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        LocalSendDiagnostics {
            multicast_interfaces: meta.multicast_interfaces.clone(),
            multicast_error: meta.multicast_error.clone(),
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            packets_received: self.packets_received.load(Ordering::Relaxed),
            parse_errors: self.parse_errors.load(Ordering::Relaxed),
            register_ok: self.register_ok.load(Ordering::Relaxed),
            register_failed: self.register_failed.load(Ordering::Relaxed),
            subnet_scan_hits: self.subnet_scan_hits.load(Ordering::Relaxed),
            last_discovery_error: meta.last_discovery_error.clone(),
        }
    }
}

/// Returns `true` when an adapter name/description looks like a virtual,
/// hypervisor, container, or VPN tunnel adapter rather than physical Wi-Fi/LAN.
pub fn is_virtual_adapter_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "virtualbox",
        "hyper-v",
        "vethernet",
        "wsl",
        "vmware",
        "vmnet",
        "tailscale",
        "wireguard",
        "zerotier",
        "wintun",
        "tap-",
        "tun",
        "utun",
        "awdl",
        "llw",
        "nordlynx",
        "docker",
        "loopback",
        "bluetooth",
        "wi-fi direct",
        "teredo",
        "isatap",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
}

/// Enumerates active non-loopback IPv4 LAN interfaces, ordered with physical
/// Wi-Fi/Ethernet adapters first.
pub fn enumerate_lan_interfaces() -> Vec<LanInterface> {
    let mut list = enumerate_os_ipv4_interfaces();
    list.sort_by(|a, b| {
        b.is_physical
            .cmp(&a.is_physical)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.ip.cmp(&b.ip))
    });
    list
}

/// Best-effort primary LAN IPv4 address, preferring physical Wi-Fi/Ethernet
/// adapters over virtual/VPN interfaces.
pub fn detect_lan_ipv4() -> String {
    let interfaces = enumerate_lan_interfaces();
    if let Some(primary) = interfaces.iter().find(|i| i.is_physical) {
        return primary.ip.to_string();
    }
    if let Some(any) = interfaces.first() {
        return any.ip.to_string();
    }
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                if !local.ip().is_loopback() {
                    return local.ip().to_string();
                }
            }
        }
    }
    "127.0.0.1".to_owned()
}

#[derive(Clone)]
pub struct BoundMulticastSocket {
    pub label: String,
    pub interface_ip: Ipv4Addr,
    pub socket: Arc<UdpSocket>,
}

pub struct MulticastController {
    sockets: Vec<BoundMulticastSocket>,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

impl MulticastController {
    pub fn sockets(&self) -> Vec<BoundMulticastSocket> {
        self.sockets.clone()
    }

    pub fn is_active(&self) -> bool {
        !self.sockets.is_empty()
    }

    pub async fn stop(self) {
        for handle in self.handles {
            handle.abort();
            let _ = handle.await;
        }
        drop(self.sockets);
    }
}

fn bind_interface_multicast_socket(
    port: u16,
    interface_ip: Ipv4Addr,
) -> Result<UdpSocket, std::io::Error> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    {
        let _ = socket.set_reuse_port(true);
    }
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
    socket.bind(&bind_addr.into())?;
    socket.join_multicast_v4(&MULTICAST_ADDR, &interface_ip)?;
    socket.set_multicast_if_v4(&interface_ip)?;
    socket.set_multicast_ttl_v4(1)?;
    socket.set_multicast_loop_v4(true)?;
    socket.set_nonblocking(true)?;

    let std_udp: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_udp)
}

fn is_transient_udp_recv_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
    ) {
        return true;
    }
    #[cfg(windows)]
    {
        // WSAECONNRESET (10054) and WSAENETRESET (10052) surface on Windows UDP
        // sockets after a prior send receives ICMP Port Unreachable.
        if matches!(err.raw_os_error(), Some(10054 | 10052 | 10035)) {
            return true;
        }
    }
    false
}

/// Binds one UDP multicast socket per active physical LAN interface (or active
/// non-APIPA interface if no physical adapter is detected) so Windows never
/// routes all multicast traffic exclusively to a virtual adapter.
#[allow(clippy::too_many_arguments)]
pub fn start_multicast_listeners<F>(
    port: u16,
    identity: DeviceIdentity,
    local_info: RegisterDto,
    shutdown: watch::Receiver<bool>,
    on_peer: Arc<F>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    diagnostics: Arc<DiagnosticsCounters>,
) -> MulticastController
where
    F: Fn(PeerInfo) + Send + Sync + 'static + ?Sized,
{
    let all_interfaces = enumerate_lan_interfaces();
    let physical: Vec<LanInterface> = all_interfaces
        .iter()
        .filter(|i| i.is_physical)
        .cloned()
        .collect();
    let targets = if !physical.is_empty() {
        physical
    } else {
        all_interfaces
    };

    if targets.is_empty() {
        let msg = "No active LAN network adapter found.".to_owned();
        tracing::warn!("{msg}");
        diagnostics.set_multicast_state(Vec::new(), Some(msg));
        return MulticastController {
            sockets: Vec::new(),
            handles: Vec::new(),
        };
    }

    let mut sockets = Vec::new();
    let mut labels = Vec::new();
    let mut first_err: Option<String> = None;

    for iface in targets {
        let label = format!("{} ({})", iface.name, iface.ip);
        match bind_interface_multicast_socket(port, iface.ip) {
            Ok(sock) => {
                tracing::info!(
                    interface = %label,
                    group = %MULTICAST_ADDR,
                    port,
                    "localsend bound UDP multicast socket"
                );
                labels.push(label.clone());
                sockets.push(BoundMulticastSocket {
                    label,
                    interface_ip: iface.ip,
                    socket: Arc::new(sock),
                });
            }
            Err(err) => {
                tracing::warn!(
                    interface = %label,
                    port,
                    error = %err,
                    "localsend failed to bind UDP multicast socket"
                );
                if first_err.is_none() {
                    first_err = Some(format!("Multicast port {port} unavailable: {err}"));
                }
            }
        }
    }

    let multicast_error = if sockets.is_empty() {
        first_err.or_else(|| Some(format!("Multicast port {port} unavailable.")))
    } else {
        None
    };
    diagnostics.set_multicast_state(labels, multicast_error);

    let own_fp = normalize_fingerprint(&local_info.fingerprint);
    let mut handles = Vec::with_capacity(sockets.len());

    for bound in &sockets {
        let socket = bound.socket.clone();
        let label = bound.label.clone();
        let mut shutdown_rx = shutdown.clone();
        let on_peer = on_peer.clone();
        let now_ms = now_ms.clone();
        let local_info = local_info.clone();
        let identity = identity.clone();
        let own_fp = own_fp.clone();
        let diag = diagnostics.clone();

        handles.push(tokio::spawn(async move {
            let mut buf = [0u8; 16 * 1024];
            let mut consecutive_errors: u32 = 0;

            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    recv = socket.recv_from(&mut buf) => {
                        let (len, src) = match recv {
                            Ok(pair) => {
                                consecutive_errors = 0;
                                pair
                            }
                            Err(err) => {
                                if is_transient_udp_recv_error(&err) {
                                    tracing::debug!(
                                        interface = %label,
                                        error = %err,
                                        "localsend transient UDP recv error; continuing"
                                    );
                                    continue;
                                }
                                consecutive_errors = consecutive_errors.saturating_add(1);
                                tracing::warn!(
                                    interface = %label,
                                    error = %err,
                                    consecutive_errors,
                                    "localsend UDP recv error"
                                );
                                if consecutive_errors >= MAX_CONSECUTIVE_RECV_ERRORS {
                                    diag.set_last_error(format!("UDP listener failed on {label}: {err}"));
                                    break;
                                }
                                continue;
                            }
                        };

                        diag.packets_received.fetch_add(1, Ordering::Relaxed);
                        let msg = match serde_json::from_slice::<AnnouncementMessage>(&buf[..len]) {
                            Ok(m) => m,
                            Err(err) => {
                                diag.parse_errors.fetch_add(1, Ordering::Relaxed);
                                tracing::debug!(
                                    interface = %label,
                                    source = %src.ip(),
                                    error = %err,
                                    "localsend ignored malformed UDP announcement"
                                );
                                continue;
                            }
                        };

                        let peer_fp = normalize_fingerprint(&msg.fingerprint);
                        if peer_fp.is_empty() || peer_fp == own_fp {
                            continue;
                        }

                        let ip = src.ip().to_string();
                        let peer = PeerInfo {
                            fingerprint: peer_fp,
                            alias: msg.alias.clone(),
                            version: msg.version.clone(),
                            device_model: msg.device_model.clone(),
                            device_type: msg.device_type,
                            ip: ip.clone(),
                            port: msg.port,
                            protocol: msg.protocol,
                            last_seen_ms: now_ms(),
                        };
                        on_peer(peer);

                        if msg.should_reply() {
                            let reply_info = local_info.clone();
                            let reply_identity = identity.clone();
                            let reply_ts = now_ms();
                            let reply_cb = on_peer.clone();
                            let reply_diag = diag.clone();
                            let reply_sock = socket.clone();
                            tokio::spawn(async move {
                                match crate::client::register_peer_with_timeout(
                                    &ip,
                                    msg.port,
                                    msg.protocol,
                                    &reply_identity,
                                    &reply_info,
                                    reply_ts,
                                    REGISTER_REPLY_TIMEOUT,
                                )
                                .await
                                {
                                    Ok(updated) => {
                                        reply_diag.register_ok.fetch_add(1, Ordering::Relaxed);
                                        reply_cb(updated);
                                    }
                                    Err(err) => {
                                        reply_diag.register_failed.fetch_add(1, Ordering::Relaxed);
                                        reply_diag.set_last_error(format!(
                                            "register reply to {ip}:{} failed: {err}",
                                            msg.port
                                        ));
                                        tracing::debug!(
                                            peer_ip = %ip,
                                            peer_port = msg.port,
                                            error = %err,
                                            "localsend HTTP /register reply failed; sending passive multicast fallback"
                                        );
                                        let fallback = AnnouncementMessage {
                                            alias: reply_info.alias,
                                            version: reply_info.version,
                                            device_model: reply_info.device_model,
                                            device_type: reply_info.device_type,
                                            fingerprint: reply_info.fingerprint,
                                            port: reply_info.port,
                                            protocol: reply_info.protocol,
                                            download: false,
                                            announce: Some(false),
                                        };
                                        if let Ok(payload) = serde_json::to_vec(&fallback) {
                                            let dest = SocketAddr::V4(SocketAddrV4::new(
                                                MULTICAST_ADDR,
                                                DEFAULT_PORT,
                                            ));
                                            if reply_sock.send_to(&payload, dest).await.is_ok() {
                                                reply_diag
                                                    .packets_sent
                                                    .fetch_add(1, Ordering::Relaxed);
                                            }
                                        }
                                    }
                                }
                            });
                        }
                    }
                }
            }
        }));
    }

    MulticastController { sockets, handles }
}

/// Sends a 3-packet UDP multicast announcement burst across every bound
/// per-interface socket (using each socket's pinned `IP_MULTICAST_IF`).
pub async fn send_multicast_burst(
    sockets: &[BoundMulticastSocket],
    msg: &AnnouncementMessage,
    mut cancel: watch::Receiver<bool>,
    diagnostics: &DiagnosticsCounters,
) -> Result<(), LocalSendError> {
    let payload = serde_json::to_vec(msg).map_err(|e| LocalSendError::Protocol(e.to_string()))?;
    let dest = SocketAddr::V4(SocketAddrV4::new(MULTICAST_ADDR, DEFAULT_PORT));

    for delay in ANNOUNCE_BURST_DELAYS {
        if !delay.is_zero() {
            tokio::select! {
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        return Ok(());
                    }
                }
                _ = tokio::time::sleep(delay) => {}
            }
        }
        if *cancel.borrow() {
            return Ok(());
        }
        for bound in sockets {
            match bound.socket.send_to(&payload, dest).await {
                Ok(_) => {
                    diagnostics.packets_sent.fetch_add(1, Ordering::Relaxed);
                }
                Err(err) => {
                    tracing::debug!(
                        interface = %bound.label,
                        error = %err,
                        "localsend multicast send_to failed"
                    );
                }
            }
        }
    }
    Ok(())
}

/// Builds a bounded, prioritized list of LAN IPv4 probe targets:
/// 1. Known / recently seen peer IPs
/// 2. Active OS ARP neighbors on the physical Wi-Fi/Ethernet subnet (critical for `/20` Wi-Fi)
/// 3. Local `/24` around up to 2 physical Wi-Fi/Ethernet interfaces (never scanning 4,094 `/20` hosts)
pub fn build_fallback_scan_targets(
    interfaces: &[LanInterface],
    known_ips: &[String],
    arp_neighbors: &[Ipv4Addr],
) -> Vec<Ipv4Addr> {
    let local_set: HashSet<Ipv4Addr> = interfaces.iter().map(|i| i.ip).collect();
    let mut seen: HashSet<Ipv4Addr> = HashSet::new();
    let mut targets = Vec::new();

    let mut push_unique = |ip: Ipv4Addr| {
        if is_usable_lan_ipv4(ip) && !local_set.contains(&ip) && seen.insert(ip) {
            targets.push(ip);
        }
    };

    for raw in known_ips {
        if let Ok(ip) = raw.parse::<Ipv4Addr>() {
            push_unique(ip);
        }
    }

    for &ip in arp_neighbors.iter().take(MAX_ARP_NEIGHBORS) {
        push_unique(ip);
    }

    let physical: Vec<&LanInterface> = interfaces
        .iter()
        .filter(|i| i.is_physical)
        .take(MAX_FALLBACK_INTERFACES)
        .collect();
    let scan_ifaces: Vec<&LanInterface> = if !physical.is_empty() {
        physical
    } else {
        interfaces.iter().take(1).collect()
    };

    for iface in scan_ifaces {
        let [a, b, c, _] = iface.ip.octets();
        for host in 1u8..=254u8 {
            push_unique(Ipv4Addr::new(a, b, c, host));
        }
    }

    targets
}

/// Runs a cancellable, bounded concurrent HTTP/HTTPS `/register` fallback scan
/// for Wi-Fi networks that drop UDP multicast packets.
#[allow(clippy::too_many_arguments)]
pub async fn run_staged_fallback_scan<F>(
    identity: DeviceIdentity,
    local_info: RegisterDto,
    known_ips: Vec<String>,
    on_peer: Arc<F>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    diagnostics: Arc<DiagnosticsCounters>,
    mut cancel: watch::Receiver<bool>,
) where
    F: Fn(PeerInfo) + Send + Sync + 'static + ?Sized,
{
    if *cancel.borrow() {
        return;
    }

    let interfaces = enumerate_lan_interfaces();
    let physical: Vec<LanInterface> = interfaces
        .iter()
        .filter(|i| i.is_physical)
        .cloned()
        .collect();
    let arp_neighbors = enumerate_arp_neighbors(&physical, MAX_ARP_NEIGHBORS);
    let targets = build_fallback_scan_targets(&interfaces, &known_ips, &arp_neighbors);
    if targets.is_empty() {
        return;
    }

    tracing::info!(
        target_count = targets.len(),
        arp_count = arp_neighbors.len(),
        "localsend starting bounded HTTP/HTTPS fallback scan"
    );

    let sem = Arc::new(Semaphore::new(FALLBACK_CONCURRENCY));
    let own_fp = normalize_fingerprint(&local_info.fingerprint);
    let mut join_set = tokio::task::JoinSet::new();

    for ip in targets {
        if *cancel.borrow() {
            break;
        }
        let permit = tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    break;
                }
                continue;
            }
            p = sem.clone().acquire_owned() => match p {
                Ok(p) => p,
                Err(_) => break,
            }
        };

        let identity = identity.clone();
        let local_info = local_info.clone();
        let on_peer = on_peer.clone();
        let now_ms = now_ms.clone();
        let diag = diagnostics.clone();
        let own_fp = own_fp.clone();

        join_set.spawn(async move {
            let _permit = permit;
            let ip_str = ip.to_string();
            let result = match crate::client::register_peer_with_timeout(
                &ip_str,
                DEFAULT_PORT,
                ProtocolKind::Https,
                &identity,
                &local_info,
                now_ms(),
                FALLBACK_PROBE_TIMEOUT,
            )
            .await
            {
                Ok(peer) => Ok(peer),
                Err(LocalSendError::Tls(_)) => {
                    // Peer answered TCP on 53317 but rejected TLS (e.g. encryption OFF).
                    crate::client::register_peer_with_timeout(
                        &ip_str,
                        DEFAULT_PORT,
                        ProtocolKind::Http,
                        &identity,
                        &local_info,
                        now_ms(),
                        FALLBACK_PROBE_TIMEOUT,
                    )
                    .await
                }
                Err(err) => Err(err),
            };

            if let Ok(peer) = result {
                if !peer.fingerprint.is_empty() && peer.fingerprint != own_fp {
                    diag.subnet_scan_hits.fetch_add(1, Ordering::Relaxed);
                    diag.register_ok.fetch_add(1, Ordering::Relaxed);
                    on_peer(peer);
                }
            }
        });
    }

    loop {
        tokio::select! {
            _ = cancel.changed() => {
                if *cancel.borrow() {
                    join_set.abort_all();
                    while join_set.join_next().await.is_some() {}
                    return;
                }
            }
            next = join_set.join_next() => {
                if next.is_none() {
                    break;
                }
            }
        }
    }
}

fn ipv4_in_subnet(ip: Ipv4Addr, net_ip: Ipv4Addr, prefix_len: u8) -> bool {
    if prefix_len == 0 {
        return true;
    }
    let shift = 32u32.saturating_sub(u32::from(prefix_len.min(32)));
    let mask = if shift == 32 { 0 } else { !0u32 << shift };
    (u32::from(ip) & mask) == (u32::from(net_ip) & mask)
}

#[cfg(target_os = "windows")]
fn enumerate_os_ipv4_interfaces() -> Vec<LanInterface> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
        IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    const IF_OPER_STATUS_UP: i32 = 1;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut buf_len: u32 = 32 * 1024;
    let mut buf: Vec<u8> = vec![0u8; buf_len as usize];

    for _ in 0..3 {
        // SAFETY: `buf` is a valid writable byte vector of length `buf_len`,
        // and `GetAdaptersAddresses` writes adapter records into it or updates `buf_len`.
        let status = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut buf_len,
            )
        };
        if status == ERROR_BUFFER_OVERFLOW {
            buf.resize(buf_len as usize, 0);
            continue;
        }
        if status != NO_ERROR {
            return Vec::new();
        }

        let mut out = Vec::new();
        let mut cursor = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !cursor.is_null() {
            // SAFETY: `cursor` points to a valid `IP_ADAPTER_ADDRESSES_LH` inside `buf`.
            let adapter = unsafe { &*cursor };
            if adapter.OperStatus == IF_OPER_STATUS_UP
                && adapter.IfType != IF_TYPE_SOFTWARE_LOOPBACK
                && adapter.IfType != IF_TYPE_TUNNEL
            {
                let friendly = wide_ptr_to_string(adapter.FriendlyName);
                let desc = wide_ptr_to_string(adapter.Description);
                let is_physical =
                    matches!(adapter.IfType, IF_TYPE_IEEE80211 | IF_TYPE_ETHERNET_CSMACD)
                        && !is_virtual_adapter_name(&friendly)
                        && !is_virtual_adapter_name(&desc);

                let mut ua_ptr = adapter.FirstUnicastAddress;
                while !ua_ptr.is_null() {
                    // SAFETY: `ua_ptr` points to a valid unicast address node inside `buf`.
                    let ua = unsafe { &*ua_ptr };
                    if !ua.Address.lpSockaddr.is_null() {
                        // SAFETY: `lpSockaddr` is non-null and we check `sa_family == AF_INET`.
                        let family = unsafe { (*ua.Address.lpSockaddr).sa_family };
                        if family == AF_INET {
                            // SAFETY: `sa_family == AF_INET`, so casting to `SOCKADDR_IN` is valid.
                            let sin = unsafe { &*(ua.Address.lpSockaddr.cast::<SOCKADDR_IN>()) };
                            // SAFETY: `S_un.S_addr` is an IPv4 address in network byte order.
                            let raw = unsafe { sin.sin_addr.S_un.S_addr };
                            let ip = Ipv4Addr::from(u32::from_be(raw));
                            if is_usable_lan_ipv4(ip) {
                                out.push(LanInterface {
                                    name: if friendly.is_empty() {
                                        desc.clone()
                                    } else {
                                        friendly.clone()
                                    },
                                    ip,
                                    prefix_len: ua.OnLinkPrefixLength,
                                    is_physical,
                                });
                            }
                        }
                    }
                    ua_ptr = ua.Next;
                }
            }
            cursor = adapter.Next;
        }
        return out;
    }

    Vec::new()
}

#[cfg(target_os = "windows")]
fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: Windows API guarantees NUL-terminated UTF-16 strings for adapter names;
    // cap length at 512 code units as a defensive bound.
    unsafe {
        while len < 512 && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

#[cfg(target_os = "windows")]
pub fn enumerate_arp_neighbors(physical_ifaces: &[LanInterface], limit: usize) -> Vec<Ipv4Addr> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetIpNetTable, MIB_IPNETROW_LH, MIB_IPNETTABLE, MIB_IPNET_TYPE_DYNAMIC,
        MIB_IPNET_TYPE_STATIC,
    };

    if physical_ifaces.is_empty() || limit == 0 {
        return Vec::new();
    }

    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u8> = vec![0u8; size as usize];

    for _ in 0..3 {
        // SAFETY: `buf` is a valid writable byte vector of length `size`.
        let status =
            unsafe { GetIpNetTable(buf.as_mut_ptr().cast::<MIB_IPNETTABLE>(), &mut size, 0) };
        if status == ERROR_INSUFFICIENT_BUFFER {
            buf.resize(size as usize, 0);
            continue;
        }
        if status != NO_ERROR {
            return Vec::new();
        }
        if buf.len() < std::mem::size_of::<u32>() {
            return Vec::new();
        }

        // SAFETY: `GetIpNetTable` succeeded and `buf` starts with `MIB_IPNETTABLE`.
        let table = unsafe { &*(buf.as_ptr().cast::<MIB_IPNETTABLE>()) };
        let count = table.dwNumEntries as usize;
        let rows_offset = std::mem::offset_of!(MIB_IPNETTABLE, table);
        let row_size = std::mem::size_of::<MIB_IPNETROW_LH>();
        let max_rows = buf.len().saturating_sub(rows_offset) / row_size;
        let safe_count = count.min(max_rows);

        let mut neighbors = Vec::new();
        let mut seen = HashSet::new();
        for idx in 0..safe_count {
            // SAFETY: `idx < safe_count <= max_rows`, so pointer arithmetic stays inside `buf`.
            let row = unsafe {
                &*(buf
                    .as_ptr()
                    .add(rows_offset + idx * row_size)
                    .cast::<MIB_IPNETROW_LH>())
            };
            // SAFETY: `Anonymous.dwType` holds the MIB_IPNET_TYPE_* constant.
            let entry_type = unsafe { row.Anonymous.dwType };
            if entry_type != MIB_IPNET_TYPE_DYNAMIC as u32
                && entry_type != MIB_IPNET_TYPE_STATIC as u32
            {
                continue;
            }
            let ip = Ipv4Addr::from(u32::from_be(row.dwAddr));
            if !is_usable_lan_ipv4(ip) {
                continue;
            }
            let matches_physical = physical_ifaces
                .iter()
                .any(|iface| iface.ip != ip && ipv4_in_subnet(ip, iface.ip, iface.prefix_len));
            if matches_physical && seen.insert(ip) {
                neighbors.push(ip);
                if neighbors.len() >= limit {
                    break;
                }
            }
        }
        return neighbors;
    }

    Vec::new()
}

#[cfg(unix)]
fn enumerate_os_ipv4_interfaces() -> Vec<LanInterface> {
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` allocates a linked list of interface addresses returned via `ifap`.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 || ifap.is_null() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cursor = ifap;
    while !cursor.is_null() {
        // SAFETY: `cursor` walks the valid linked list returned by `getifaddrs`.
        let ifa = unsafe { &*cursor };
        let flags = ifa.ifa_flags as i32;
        let is_up = (flags & libc::IFF_UP) != 0;
        let is_loopback = (flags & libc::IFF_LOOPBACK) != 0;
        let is_p2p = (flags & libc::IFF_POINTOPOINT) != 0;

        if is_up && !is_loopback && !is_p2p && !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
            // SAFETY: `ifa_addr` is non-null and we check `sa_family == AF_INET`.
            let family = i32::from(unsafe { (*ifa.ifa_addr).sa_family });
            if family == libc::AF_INET {
                // SAFETY: `sa_family == AF_INET`, so casting to `sockaddr_in` is valid.
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if is_usable_lan_ipv4(ip) {
                    // SAFETY: `ifa_name` is a NUL-terminated C string from `getifaddrs`.
                    let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                        .to_string_lossy()
                        .into_owned();
                    let prefix_len = if !ifa.ifa_netmask.is_null() {
                        // SAFETY: `ifa_netmask` for an `AF_INET` interface is `sockaddr_in`.
                        let nm = unsafe { &*(ifa.ifa_netmask.cast::<libc::sockaddr_in>()) };
                        u32::from_be(nm.sin_addr.s_addr).count_ones() as u8
                    } else {
                        24
                    };
                    let is_physical = !is_virtual_adapter_name(&name)
                        && (name.starts_with("en")
                            || name.starts_with("eth")
                            || name.starts_with("wl"));
                    out.push(LanInterface {
                        name,
                        ip,
                        prefix_len,
                        is_physical,
                    });
                }
            }
        }
        cursor = ifa.ifa_next;
    }

    // SAFETY: `ifap` was allocated by `getifaddrs` and is freed exactly once.
    unsafe { libc::freeifaddrs(ifap) };
    out
}

#[cfg(unix)]
pub fn enumerate_arp_neighbors(_physical_ifaces: &[LanInterface], _limit: usize) -> Vec<Ipv4Addr> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", unix)))]
fn enumerate_os_ipv4_interfaces() -> Vec<LanInterface> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", unix)))]
pub fn enumerate_arp_neighbors(_physical_ifaces: &[LanInterface], _limit: usize) -> Vec<Ipv4Addr> {
    Vec::new()
}
