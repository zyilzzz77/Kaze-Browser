//! Which Windows account a connection comes from.
//!
//! Every account of a computer can reach a port on 127.0.0.1. Only programs
//! of the account that Zephium runs as get to say anything: one of another
//! account could otherwise sign in as the app the person expects, or use a
//! token that it was sent while it held the port. The account is compared,
//! not the program, so any program of the person's own still gets in.
use std::net::SocketAddr;

use tokio::net::TcpStream;

/// Tells by the two ends of a connection, the client's first, whether the
/// client may be heard.
pub(crate) type Rule = fn(SocketAddr, SocketAddr) -> bool;

/// Asks `rule` about the other end. What cannot be told is a no.
pub(crate) async fn is_heard(stream: &TcpStream, rule: Rule) -> bool {
    let (Ok(theirs), Ok(ours)) = (stream.peer_addr(), stream.local_addr()) else {
        return false;
    };
    // The system's list of connections can be long.
    tokio::task::spawn_blocking(move || rule(theirs, ours))
        .await
        .unwrap_or(false)
}

/// The server never runs elsewhere, but its tests do.
#[cfg(not(target_os = "windows"))]
pub(crate) fn same_account(_theirs: SocketAddr, _ours: SocketAddr) -> bool {
    true
}

#[cfg(target_os = "windows")]
pub(crate) use system::same_account;

#[cfg(target_os = "windows")]
mod system {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, NO_ERROR,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The list may grow between two looks at it.
    const TRIES: usize = 4;
    const MAX_TABLE_BYTES: u32 = 8 * 1024 * 1024;
    /// A `TOKEN_USER` and the longest account id there is fit well.
    const USER_WORDS: usize = 32;

    /// Whether the program at the other end runs as this program's account.
    pub(crate) fn same_account(theirs: SocketAddr, ours: SocketAddr) -> bool {
        let (SocketAddr::V4(theirs), SocketAddr::V4(ours)) = (theirs, ours) else {
            return false;
        };
        owner(theirs, ours).is_some_and(runs_as_us)
    }

    /// The process that has the connection from `client` to `server`.
    fn owner(client: SocketAddrV4, server: SocketAddrV4) -> Option<u32> {
        let table = connections()?;
        let count = usize::try_from(*table.first()?).ok()?;
        let end = |address: u32, port: u32| {
            // Both are in network order, the port in the first two bytes.
            let [high, low, ..] = port.to_ne_bytes();
            SocketAddrV4::new(
                Ipv4Addr::from(address.to_ne_bytes()),
                u16::from_be_bytes([high, low]),
            )
        };
        let words = size_of::<MIB_TCPROW_OWNER_PID>() / size_of::<u32>();
        table
            .get(1..)?
            .chunks_exact(words)
            .take(count)
            .filter_map(|row| <&[u32; 6]>::try_from(row).ok())
            .find(|[_, local, local_port, remote, remote_port, _]| {
                end(*local, *local_port) == client && end(*remote, *remote_port) == server
            })
            .map(|[.., process]| *process)
            // What is left of a connection whose program is gone.
            .filter(|process| *process != 0)
    }

    /// The system's list of IPv4 connections: how many, then that many
    /// [`MIB_TCPROW_OWNER_PID`], all in whole words.
    fn connections() -> Option<Vec<u32>> {
        let mut bytes = 16 * 1024u32;
        for _ in 0..TRIES {
            let mut table = vec![0u32; usize::try_from(bytes).ok()?.div_ceil(size_of::<u32>())];
            // SAFETY: the buffer is aligned for the table and holds at least
            // `bytes`, which is passed along and only written by the call.
            let result = unsafe {
                GetExtendedTcpTable(
                    table.as_mut_ptr().cast::<c_void>(),
                    &mut bytes,
                    0,
                    u32::from(AF_INET),
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            };
            match result {
                NO_ERROR => return Some(table),
                // It said how much it needs; a few more may come meanwhile.
                ERROR_INSUFFICIENT_BUFFER if bytes < MAX_TABLE_BYTES => bytes += 4 * 1024,
                _ => return None,
            }
        }
        None
    }

    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle is this value's own and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn runs_as_us(process: u32) -> bool {
        // SAFETY: takes no pointers. The handle is owned from here on.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
        if process.is_null() {
            return false;
        }
        let process = Owned(process);
        // SAFETY: takes nothing and returns a constant that is never closed.
        let us = unsafe { GetCurrentProcess() };
        let (Some(their_user), Some(our_user)) = (user(process.0), user(us)) else {
            return false;
        };
        // SAFETY: both were filled in by the system, which has each point at
        // an account id inside the same buffer, and both buffers live here.
        unsafe {
            let theirs = &*their_user.as_ptr().cast::<TOKEN_USER>();
            let ours = &*our_user.as_ptr().cast::<TOKEN_USER>();
            EqualSid(theirs.User.Sid, ours.User.Sid) != 0
        }
    }

    /// The account of a process: a `TOKEN_USER` with what it points at. Boxed,
    /// because it points into itself and must not move.
    fn user(process: HANDLE) -> Option<Box<[u64; USER_WORDS]>> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the process handle is open, and `token` takes the new one.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let token = Owned(token);
        let mut buffer = Box::new([0u64; USER_WORDS]);
        let mut written = 0;
        // SAFETY: the buffer is aligned for a TOKEN_USER and its whole length
        // is passed; the token is open.
        let read = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast::<c_void>(),
                (USER_WORDS * size_of::<u64>()) as u32,
                &mut written,
            )
        };
        (read != 0).then_some(buffer)
    }

    #[cfg(test)]
    mod tests {
        use std::net::{Ipv6Addr, TcpListener, TcpStream};

        use socket2::{Domain, Protocol, Socket, Type};

        use super::*;

        #[test]
        fn a_program_of_this_account_is_known_by_its_connection() {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (server, theirs) = listener.accept().unwrap();
            let ours = server.local_addr().unwrap();
            assert!(same_account(theirs, ours));
            // Our own end of it is no client, and neither is one nobody has.
            let nobody = SocketAddr::from((Ipv4Addr::LOCALHOST, 1));
            assert!(!same_account(nobody, ours));
            assert!(!same_account(theirs, nobody));
            let six = SocketAddr::from((Ipv6Addr::LOCALHOST, theirs.port()));
            assert!(!same_account(six, ours));
            drop(client);
        }

        /// Java and others reach IPv4 through an IPv6 socket.
        #[test]
        fn a_client_with_a_socket_for_both_kinds_of_address_is_found_too() {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let ours = listener.local_addr().unwrap();
            let client = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP)).unwrap();
            client.set_only_v6(false).unwrap();
            let mapped = Ipv4Addr::LOCALHOST.to_ipv6_mapped();
            let to = SocketAddr::from((mapped, ours.port()));
            client.connect(&to.into()).unwrap();
            let (_server, theirs) = listener.accept().unwrap();
            assert!(same_account(theirs, ours));
        }

        #[test]
        fn programs_of_another_account_and_none_at_all_are_not_ours() {
            assert!(runs_as_us(std::process::id()));
            // "System Idle Process", "System", and a number that is never one.
            for process in [0, 4, 3] {
                assert!(!runs_as_us(process), "{process}");
            }
        }
    }
}
