//! On-demand UDP multicast discovery (224.0.0.167:53317) + LAN IP detection.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::watch;

use crate::protocol::{
    AnnouncementMessage, LocalSendError, PeerInfo, RegisterDto, DEFAULT_PORT, MULTICAST_ADDR,
};

/// Best-effort primary LAN IPv4 address using a non-sending UDP route probe.
pub fn detect_lan_ipv4() -> String {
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

fn bind_multicast_socket() -> Result<UdpSocket, LocalSendError> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| LocalSendError::Network(format!("UDP socket create failed: {e}")))?;
    socket
        .set_reuse_address(true)
        .map_err(|e| LocalSendError::Network(format!("SO_REUSEADDR failed: {e}")))?;
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DEFAULT_PORT);
    socket
        .bind(&bind_addr.into())
        .map_err(|e| LocalSendError::Network(format!("UDP bind {bind_addr} failed: {e}")))?;
    let _ = socket.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
    let _ = socket.set_multicast_loop_v4(false);
    socket
        .set_nonblocking(true)
        .map_err(|e| LocalSendError::Network(e.to_string()))?;

    let std_udp: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_udp).map_err(|e| LocalSendError::Network(e.to_string()))
}

pub async fn send_multicast_announcement(msg: &AnnouncementMessage) -> Result<(), LocalSendError> {
    let payload = serde_json::to_vec(msg).map_err(|e| LocalSendError::Protocol(e.to_string()))?;
    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| LocalSendError::Network(e.to_string()))?;
    let dest = SocketAddr::V4(SocketAddrV4::new(MULTICAST_ADDR, DEFAULT_PORT));
    let _ = sock.send_to(&payload, dest).await;
    Ok(())
}

/// Runs the multicast listener loop until `shutdown` fires. Exits immediately
/// and drops the UDP socket on stop (zero idle footprint).
pub fn spawn_multicast_listener<F>(
    local_info: RegisterDto,
    mut shutdown: watch::Receiver<bool>,
    on_peer: Arc<F>,
    now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
) -> Option<tokio::task::JoinHandle<()>>
where
    F: Fn(PeerInfo) + Send + Sync + 'static,
{
    let socket = bind_multicast_socket().ok()?;
    let own_fp = local_info.fingerprint.clone();

    Some(tokio::spawn(async move {
        let mut buf = [0u8; 8192];
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                recv = socket.recv_from(&mut buf) => {
                    let Ok((len, src)) = recv else {
                        break;
                    };
                    let Ok(msg) = serde_json::from_slice::<AnnouncementMessage>(&buf[..len]) else {
                        continue;
                    };
                    if msg.fingerprint == own_fp {
                        continue;
                    }
                    let ip = src.ip().to_string();
                    let peer = PeerInfo {
                        fingerprint: msg.fingerprint.clone(),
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

                    if msg.announce {
                        let reply_info = local_info.clone();
                        let reply_ts = now_ms();
                        let reply_cb = on_peer.clone();
                        tokio::spawn(async move {
                            if let Ok(updated) = crate::client::register_peer(
                                &ip,
                                msg.port,
                                msg.protocol,
                                &reply_info,
                                reply_ts,
                            )
                            .await
                            {
                                reply_cb(updated);
                            } else {
                                let fallback = AnnouncementMessage {
                                    alias: reply_info.alias,
                                    version: reply_info.version,
                                    device_model: reply_info.device_model,
                                    device_type: reply_info.device_type,
                                    fingerprint: reply_info.fingerprint,
                                    port: reply_info.port,
                                    protocol: reply_info.protocol,
                                    download: false,
                                    announce: false,
                                };
                                let _ = send_multicast_announcement(&fallback).await;
                            }
                        });
                    }
                }
            }
        }
    }))
}
