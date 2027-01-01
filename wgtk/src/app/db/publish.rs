//! The address each client is told to reach a base at, among those the base publishes, see
//! [`PublishAddr`]: that of the most specific network the client is in. It can be given as a
//! host name, resolved once as it is read, since clients are told an IPv4 address.
//!
//! ```text
//!   0.0.0.0/0=203.0.113.7:20017                 anyone: the public address, the
//!                                               router's port forwarded
//!   0.0.0.0/0=play.example.org                  anyone: the address of a host name
//!   192.168.1.0/24=192.168.1.10:20017           the LAN: the machine's address on it
//!   127.0.0.0/8=127.0.0.1                       the machine itself, the base app's port
//! ```

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::str::FromStr;
use std::fmt;


/// Any address of the internet, to find which of the computer's own leads there: nothing is
/// sent to it. Our choice, one kept for documentation.
const INTERNET_ADDR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(203, 0, 113, 1), 9);


/// The address the clients of a network are told, see the module's documentation: as
/// `<network>/<prefix>=<host>[:<port>]`, a network without a prefix being one address,
/// and the host an IPv4 address or a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishAddr {
    /// The network its clients are in.
    network: Ipv4Addr,
    /// How many leading bits of the network's address theirs share.
    prefix: u8,
    /// The address they are told.
    ip: Ipv4Addr,
    /// The port they are told, that of the base if none, which it fills in as it publishes it.
    port: Option<u16>,
}

impl PublishAddr {

    /// What a base bound to this address publishes, given these addresses: those without a port
    /// get its own, and one is added for every client, unless there is one already. It tells
    /// the address the base is bound to, or its computer's main one if bound to all.
    pub fn complete(addrs: Box<[Self]>, bound: SocketAddrV4) -> Box<[Self]> {

        let mut addrs = addrs.into_vec();
        for addr in &mut addrs {
            addr.port.get_or_insert(bound.port());
        }

        if !addrs.iter().any(|addr| addr.prefix == 0) {
            addrs.push(Self::default_for(bound));
        }

        addrs.into_boxed_slice()

    }

    /// The address a base is bound to, for every client. For one bound to every address, it is
    /// the one its computer reaches the internet from, or the loopback if it has no network.
    fn default_for(bound: SocketAddrV4) -> Self {

        let ip = if bound.ip().is_unspecified() {
            local_ip(INTERNET_ADDR).unwrap_or(Ipv4Addr::LOCALHOST)
        } else {
            *bound.ip()
        };

        Self {
            network: Ipv4Addr::UNSPECIFIED,
            prefix: 0,
            ip,
            port: Some(bound.port()),
        }

    }

    /// The address a client at this one is told, among those a base publishes. None for a client
    /// without an IPv4 address.
    pub fn told_addr(addrs: &[Self], client: SocketAddr) -> Option<SocketAddrV4> {

        let ip = match client.ip() {
            IpAddr::V4(ip) => ip,
            IpAddr::V6(ip) => ip.to_ipv4_mapped()?,
        };

        let addr = addrs.iter()
            .filter(|addr| addr.contains(ip))
            .max_by_key(|addr| addr.prefix)?;

        Some(SocketAddrV4::new(addr.ip, addr.port?))

    }

    /// Whether a client at this address is in its network.
    fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = u32::MAX.checked_shl(32 - u32::from(self.prefix)).unwrap_or(0);
        u32::from(ip) & mask == u32::from(self.network) & mask
    }

}

impl FromStr for PublishAddr {

    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {

        let (network, addr) = value.split_once('=')
            .ok_or_else(|| format!("Expected <network>/<prefix>=<host>[:<port>], got {value}"))?;

        let (network, prefix) = match network.split_once('/') {
            Some((network, prefix)) => (network, prefix.parse::<u8>().map_err(|e| format!("Invalid prefix {prefix}: {e}"))?),
            None => (network, 32),
        };

        if prefix > 32 {
            return Err(format!("Invalid prefix {prefix}: over 32"));
        }

        let network = network.parse::<Ipv4Addr>().map_err(|e| format!("Invalid network {network}: {e}"))?;
        let (host, port) = match addr.rsplit_once(':') {
            Some((host, port)) => (host, Some(port.parse::<u16>().map_err(|e| format!("Invalid port {port}: {e}"))?)),
            None => (addr, None),
        };
        let ip = resolve(host)?;

        Ok(Self {
            network,
            prefix,
            ip,
            port,
        })

    }

}

/// As it is read, its host resolved.
impl fmt::Display for PublishAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}={}", self.network, self.prefix, self.ip)?;
        if let Some(port) = self.port {
            write!(f, ":{port}")?;
        }
        Ok(())
    }
}

/// A host's IPv4 address: the host itself if one, else the first its name resolves to.
fn resolve(host: &str) -> Result<Ipv4Addr, String> {

    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }

    let addrs = (host, 0).to_socket_addrs().map_err(|e| format!("Failed to resolve {host}: {e}"))?;
    addrs
        .filter_map(|addr| match addr {
            SocketAddr::V4(addr) => Some(*addr.ip()),
            SocketAddr::V6(_) => None,
        })
        .next()
        .ok_or_else(|| format!("Failed to resolve {host}: no IPv4 address"))

}

/// The local address the system sends to this one from: that of a socket connected to it,
/// which sends nothing.
fn local_ip(addr: SocketAddrV4) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(addr).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A public address, that on a LAN and that of the computer itself.
    fn addrs() -> Box<[PublishAddr]> {
        ["0.0.0.0/0=203.0.113.7:30017", "192.168.1.0/24=192.168.1.10:20017", "127.0.0.0/8=127.0.0.1"]
            .into_iter()
            .map(|addr| addr.parse().unwrap())
            .collect()
    }

    /// What a client at this address is told among these, by a base bound to this one.
    fn told(addrs: Box<[PublishAddr]>, bound: &str, client: &str) -> String {
        let addrs = PublishAddr::complete(addrs, bound.parse().unwrap());
        PublishAddr::told_addr(&addrs, client.parse().unwrap()).unwrap().to_string()
    }

    #[test]
    fn tells_each_network_its_address() {
        let bound = "0.0.0.0:20017";
        assert_eq!(told(addrs(), bound, "198.51.100.4:5000"), "203.0.113.7:30017");
        assert_eq!(told(addrs(), bound, "192.168.1.34:5000"), "192.168.1.10:20017");
        assert_eq!(told(addrs(), bound, "192.168.2.34:5000"), "203.0.113.7:30017");
        assert_eq!(told(addrs(), bound, "127.0.0.1:5000"), "127.0.0.1:20017");
    }

    #[test]
    fn tells_its_own_address_by_default() {

        assert_eq!(told(Box::new([]), "10.0.0.5:20017", "198.51.100.4:5000"), "10.0.0.5:20017");

        // Beside that of a network.
        let addrs = Box::new(["127.0.0.0/8=127.0.0.1".parse().unwrap()]);
        assert_eq!(told(addrs.clone(), "10.0.0.5:20017", "198.51.100.4:5000"), "10.0.0.5:20017");
        assert_eq!(told(addrs, "10.0.0.5:20017", "127.0.0.1:5000"), "127.0.0.1:20017");

        // Bound to all, one of the computer's.
        let addr = told(Box::new([]), "0.0.0.0:20017", "198.51.100.4:5000").parse::<SocketAddrV4>().unwrap();
        assert!(!addr.ip().is_unspecified());
        assert_eq!(addr.port(), 20017);

    }

    #[test]
    fn completes_once() {
        let bound = "10.0.0.5:20017".parse().unwrap();
        let complete = PublishAddr::complete(addrs(), bound);
        assert_eq!(complete.len(), addrs().len());
        assert_eq!(PublishAddr::complete(complete.clone(), bound), complete);
    }

    #[test]
    fn resolves_host_names() {
        let addr = "0.0.0.0/0=localhost:30017".parse::<PublishAddr>().unwrap();
        assert_eq!(addr.to_string(), "0.0.0.0/0=127.0.0.1:30017");
    }

    #[test]
    fn written_as_read() {
        for addr in addrs().into_vec() {
            assert_eq!(addr.to_string().parse(), Ok(addr));
        }
    }

    #[test]
    fn refuses_bad_ones() {
        for addr in ["192.168.1.0/24", "192.168.1.0/33=1.2.3.4", "192.168.1/24=1.2.3.4", "0.0.0.0/0=1.2.3.4:x", "0.0.0.0/0=host.invalid"] {
            assert!(addr.parse::<PublishAddr>().is_err(), "{addr}");
        }
    }

}
