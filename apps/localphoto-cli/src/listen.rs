//! Where `denoise-serve` may listen. Its protocol is plain TCP, so every interface needs an explicit
//! `--all-interfaces`; a specific address (loopback, or this computer's VPN/LAN address) needs nothing.
//! The decision is made on the resolved addresses, which are then the ones bound.

use std::net::{SocketAddr, ToSocketAddrs};

/// The flag that allows listening on every interface.
pub(crate) const ALL_INTERFACES_FLAG: &str = "--all-interfaces";

/// Resolve `--listen` once and check it; the addresses returned are the ones to bind.
pub(crate) fn listen_addrs(listen: &str, all_interfaces: bool) -> Result<Vec<SocketAddr>, String> {
    let addrs: Vec<SocketAddr> = listen.to_socket_addrs().map_err(|e| format!("denoise-serve: --listen {listen}: {e}"))?.collect();
    if addrs.is_empty() {
        return Err(format!("denoise-serve: --listen {listen}: no address"));
    }
    check_listen(listen, &addrs, all_interfaces)?;
    Ok(addrs)
}

/// Whether any of `addrs` is an unspecified address (every interface), IPv4-mapped IPv6 included.
pub(crate) fn every_interface(addrs: &[SocketAddr]) -> bool {
    addrs.iter().any(|a| a.ip().to_canonical().is_unspecified())
}

/// Refuse every interface unless `all_interfaces` (the flag) was given.
pub(crate) fn check_listen(listen: &str, addrs: &[SocketAddr], all_interfaces: bool) -> Result<(), String> {
    if all_interfaces || !every_interface(addrs) {
        return Ok(());
    }
    Err(format!(
        "denoise-serve: --listen {listen} is every network interface, and the protocol is not encrypted. \
         Listen on this computer's VPN or LAN address instead (e.g. its Tailscale IP: --listen 100.101.102.103:7990), \
         or pass {ALL_INTERFACES_FLAG} and firewall the port to your VPN/LAN."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_INTERFACE: [&str; 4] = ["0.0.0.0:7990", "[::]:7990", "[::ffff:0.0.0.0]:7990", "[0:0:0:0:0:0:0:0]:7990"];

    #[test]
    fn every_interface_needs_the_flag() {
        for listen in EVERY_INTERFACE {
            let e = listen_addrs(listen, false).unwrap_err();
            assert!(e.contains(ALL_INTERFACES_FLAG), "{listen}: {e}");
            assert!(e.contains("VPN"), "{listen}: the error names the alternative: {e}");
        }
    }

    /// `0:P` is no address literal, so it goes to the system resolver (not called here: on Windows that may be
    /// a DNS query). glibc's resolver reads the bare `0` as 0.0.0.0; that answer is every interface.
    #[test]
    fn a_bare_zero_host_resolved_to_zero_is_every_interface() {
        assert!("0:7990".parse::<SocketAddr>().is_err());
        let resolved: Vec<SocketAddr> = vec!["0.0.0.0:7990".parse().unwrap()];
        assert!(every_interface(&resolved));
        assert!(check_listen("0:7990", &resolved, false).unwrap_err().contains(ALL_INTERFACES_FLAG));
    }

    #[test]
    fn with_the_flag_every_interface_passes_the_check() {
        for listen in EVERY_INTERFACE {
            let addrs = listen_addrs(listen, true).unwrap();
            assert!(every_interface(&addrs), "{listen}: {addrs:?}");
        }
    }

    #[test]
    fn loopback_and_a_specific_address_need_no_flag() {
        for listen in ["127.0.0.1:7990", "[::1]:7990", "192.0.2.5:7990", "[2001:db8::5]:7990", "[::ffff:192.0.2.5]:7990"] {
            let addrs: Vec<SocketAddr> = vec![listen.parse().unwrap()];
            assert!(!every_interface(&addrs), "{listen}");
            check_listen(listen, &addrs, false).unwrap();
        }
        assert_eq!(listen_addrs("127.0.0.1:7990", false).unwrap(), vec!["127.0.0.1:7990".parse::<SocketAddr>().unwrap()]);
    }

    /// A name that resolves to a specific address and to every interface is refused.
    #[test]
    fn one_unspecified_address_among_several_is_refused() {
        let addrs: Vec<SocketAddr> = vec!["192.0.2.5:7990".parse().unwrap(), "0.0.0.0:7990".parse().unwrap()];
        assert!(check_listen("both:7990", &addrs, false).unwrap_err().contains(ALL_INTERFACES_FLAG));
        check_listen("both:7990", &addrs, true).unwrap();
    }
}
