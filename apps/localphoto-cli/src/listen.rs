//! Where `denoise-serve` may listen. Its protocol is plain TCP, so every interface needs an explicit
//! `--all-interfaces`; a specific address (loopback, or this computer's VPN/LAN address) needs nothing.
//! `--listen` must name that address: a port without a host, or a name that resolves to several addresses
//! outside loopback, is refused (the bind would take whichever of them works first). The decision is made on
//! the resolved addresses, which are then the ones bound.

use std::net::{SocketAddr, ToSocketAddrs};

/// The flag that allows listening on every interface.
pub(crate) const ALL_INTERFACES_FLAG: &str = "--all-interfaces";

/// Refuse a `--listen` without a host (`:7990`, `[]:7990`), read from the text before anything is resolved.
pub(crate) fn check_host(listen: &str) -> Result<(), String> {
    let (host, port) = match listen.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or((rest, ""), |(h, p)| (h, p.trim_start_matches(':'))),
        None => listen.rsplit_once(':').unwrap_or((listen, "")),
    };
    if !host.is_empty() {
        return Ok(());
    }
    let port = if port.is_empty() { "PORT" } else { port };
    Err(format!(
        "denoise-serve: --listen {listen} has no host, which would listen on every address of this computer. \
         Give the address to listen on: this computer's VPN or LAN address (e.g. --listen 100.101.102.103:{port}), \
         or --listen 127.0.0.1:{port} for this computer only."
    ))
}

/// Resolve `--listen` once and check it; the addresses returned are the ones to bind.
pub(crate) fn listen_addrs(listen: &str, all_interfaces: bool) -> Result<Vec<SocketAddr>, String> {
    check_host(listen)?;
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

/// Refuse every interface unless `all_interfaces` (the flag) was given, and several addresses unless they are
/// all loopback (`localhost`). The flag allows the unspecified address only, not a name's other addresses.
pub(crate) fn check_listen(listen: &str, addrs: &[SocketAddr], all_interfaces: bool) -> Result<(), String> {
    if !all_interfaces && every_interface(addrs) {
        return Err(format!(
            "denoise-serve: --listen {listen} is every network interface, and the protocol is not encrypted. \
             Listen on this computer's VPN or LAN address instead (e.g. its Tailscale IP: --listen 100.101.102.103:7990), \
             or pass {ALL_INTERFACES_FLAG} and firewall the port to your VPN/LAN."
        ));
    }
    if addrs.len() > 1 && addrs.iter().any(|a| !a.ip().to_canonical().is_loopback()) {
        return Err(format!(
            "denoise-serve: --listen {listen} resolves to {} addresses, not all of them loopback, and only one would be \
             used. Give the address itself (e.g. this computer's Tailscale IP: --listen 100.101.102.103:7990); \
             {ALL_INTERFACES_FLAG} does not change this.",
            addrs.len()
        ));
    }
    Ok(())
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

    /// `0:P` is no address literal and has a host, so it passes the text check and goes to the system resolver
    /// (not called here); what it resolves to is checked like any other address.
    #[test]
    fn a_bare_zero_host_is_checked_after_resolving() {
        assert!("0:7990".parse::<SocketAddr>().is_err());
        check_host("0:7990").unwrap();
    }

    /// `:P` would make the resolver answer with every address of this computer (public ones included); it is
    /// refused from the text alone.
    #[test]
    fn a_port_without_a_host_is_refused_before_resolving() {
        for listen in [":7990", "[]:7990", ":0"] {
            let e = check_host(listen).unwrap_err();
            assert!(e.contains("127.0.0.1:"), "{listen}: the error shows an address to give: {e}");
        }
        for listen in ["127.0.0.1:7990", "[::1]:7990", "localhost:7990", "0:7990"] {
            check_host(listen).unwrap();
        }
    }

    /// A name that resolves to several addresses, one of them outside loopback, is refused even with the flag:
    /// the bind would take whichever works first.
    #[test]
    fn several_addresses_with_one_outside_loopback_are_refused() {
        let addrs: Vec<SocketAddr> = vec!["127.0.0.1:7990".parse().unwrap(), "192.0.2.5:7990".parse().unwrap()];
        for flag in [false, true] {
            let e = check_listen("host:7990", &addrs, flag).unwrap_err();
            assert!(e.contains("2 addresses"), "{e}");
        }
    }

    /// `localhost` (`::1` and `127.0.0.1`) and a name with one specific address stay allowed.
    #[test]
    fn several_loopback_addresses_or_one_specific_address_pass() {
        let loopback: Vec<SocketAddr> =
            vec!["[::1]:7990".parse().unwrap(), "127.0.0.1:7990".parse().unwrap(), "[::ffff:127.0.0.1]:7990".parse().unwrap()];
        check_listen("localhost:7990", &loopback, false).unwrap();
        check_listen("vpn-name:7990", &["192.0.2.5:7990".parse().unwrap()], false).unwrap();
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

    /// A name that resolves to a specific address and to every interface is refused: without the flag for
    /// every interface, with it for the several addresses.
    #[test]
    fn one_unspecified_address_among_several_is_refused() {
        let addrs: Vec<SocketAddr> = vec!["192.0.2.5:7990".parse().unwrap(), "0.0.0.0:7990".parse().unwrap()];
        assert!(check_listen("both:7990", &addrs, false).unwrap_err().contains(ALL_INTERFACES_FLAG));
        assert!(check_listen("both:7990", &addrs, true).unwrap_err().contains("2 addresses"));
    }
}
