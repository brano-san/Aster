use std::ffi::CString;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

pub(super) fn resolve(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let host = CString::new(host)?;
    let hints = libc::addrinfo { ai_socktype: libc::SOCK_STREAM, ..unsafe { std::mem::zeroed() } };
    let mut list = std::ptr::null_mut();
    let status = unsafe { libc::getaddrinfo(host.as_ptr(), std::ptr::null(), &hints, &mut list) };
    if status != 0 {
        return Err(lookup_error(status));
    }
    let mut addresses = Vec::new();
    let mut current = list;
    while let Some(entry) = unsafe { current.as_ref() } {
        match entry.ai_family {
            libc::AF_INET => {
                let addr = unsafe { &*entry.ai_addr.cast::<libc::sockaddr_in>() };
                addresses.push(SocketAddr::new(Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes()).into(), port));
            }
            libc::AF_INET6 => {
                let addr = unsafe { &*entry.ai_addr.cast::<libc::sockaddr_in6>() };
                addresses.push(SocketAddrV6::new(Ipv6Addr::from(addr.sin6_addr.s6_addr), port, u32::from_be(addr.sin6_flowinfo), addr.sin6_scope_id).into());
            }
            _ => {}
        }
        current = entry.ai_next;
    }
    unsafe { libc::freeaddrinfo(list); }
    Ok(addresses)
}

fn lookup_error(status: libc::c_int) -> io::Error {
    match status {
        libc::EAI_AGAIN => ErrorKind::WouldBlock.into(),
        libc::EAI_NONAME => ErrorKind::NotFound.into(),
        libc::EAI_SYSTEM => io::Error::last_os_error(),
        _ => ErrorKind::InvalidInput.into(),
    }
}

#[cfg(test)]
#[path = "../test/dns.rs"]
mod tests;
