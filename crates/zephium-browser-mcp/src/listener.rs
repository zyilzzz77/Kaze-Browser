//! The loopback port.
use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;

const BACKLOG: i32 = 64;

/// Listens on 127.0.0.1 only, and on no port another program already has.
pub(crate) fn bind(port: u16) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    claim(&socket)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)).into())?;
    socket.listen(BACKLOG)?;
    socket.set_nonblocking(true)?;
    TcpListener::from_std(socket.into())
}

/// Windows lets another program take over a listening port with
/// `SO_REUSEADDR`, and it would then be handed the token. Claim it for us.
#[cfg(target_os = "windows")]
fn claim(socket: &Socket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, SOCKET, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
    };

    let on = 1i32.to_ne_bytes();
    let raw = SOCKET::try_from(socket.as_raw_socket())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `raw` is open for as long as `socket` is borrowed, and the
    // option value points at four initialised bytes, whose length is passed.
    let failed = unsafe {
        setsockopt(
            raw,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            on.as_ptr(),
            on.len() as i32,
        )
    };
    if failed == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Elsewhere a listening port cannot be taken over, and the option only lets
/// a restart have its port back while old connections fade.
#[cfg(not(target_os = "windows"))]
fn claim(socket: &Socket) -> io::Result<()> {
    socket.set_reuse_address(true)
}
