//! Socket address utilities.

use std::net::{SocketAddr, ToSocketAddrs};
use std::str::FromStr;
use std::{fmt, io};

use rand::rngs::OsRng;
use rand::RngCore;


/// A socket address with a range of ports, as `<ip>:<first>-<last>`, or a single one, as
/// `<ip>:<port>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeSocketAddr {
    /// The address of its first port.
    first: SocketAddr,
    /// The last port of the range, included, the first one for a single port.
    last_port: u16,
}

/// Its addresses are given from a random port, up to the last one, then from the first one.
/// So a socket bound to it takes a random port, else the next free one, and the system
/// settles which program gets a port that several try at once.
impl ToSocketAddrs for RangeSocketAddr {

    type Iter = RangeSocketAddrIter;

    fn to_socket_addrs(&self) -> io::Result<Self::Iter> {
        let ports_count = u32::from(self.last_port - self.first.port()) + 1;
        Ok(RangeSocketAddrIter {
            range: *self,
            next_port: self.first.port() + (OsRng.next_u32() % ports_count) as u16,
            remaining: ports_count,
        })
    }

}

impl From<SocketAddr> for RangeSocketAddr {
    fn from(addr: SocketAddr) -> Self {
        Self { first: addr, last_port: addr.port() }
    }
}

impl FromStr for RangeSocketAddr {

    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {

        let bounds = value.split_once('-');
        let first = bounds.map_or(value, |(first, _)| first);
        let first = first.parse::<SocketAddr>()
            .map_err(|e| format!("Expected <ip>:<port> or <ip>:<first>-<last>, got {value}: {e}"))?;

        let Some((_, last_port)) = bounds else { return Ok(first.into()) };
        let last_port = last_port.parse::<u16>()
            .map_err(|e| format!("Expected a last port, got {last_port}: {e}"))?;

        if last_port < first.port() {
            return Err(format!("Expected the last port after the first, got {value}"));
        }

        Ok(Self { first, last_port })

    }

}

impl fmt::Display for RangeSocketAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.first)?;
        if self.last_port != self.first.port() {
            write!(f, "-{}", self.last_port)?;
        }
        Ok(())
    }
}


/// The addresses of a range, each once, from a random port.
#[derive(Debug, Clone)]
pub struct RangeSocketAddrIter {
    /// The range.
    range: RangeSocketAddr,
    /// The port of the next address.
    next_port: u16,
    /// How many addresses are left.
    remaining: u32,
}

impl Iterator for RangeSocketAddrIter {

    type Item = SocketAddr;

    fn next(&mut self) -> Option<Self::Item> {

        self.remaining = self.remaining.checked_sub(1)?;

        let port = self.next_port;
        self.next_port = if port == self.range.last_port { self.range.first.port() } else { port + 1 };

        Some(SocketAddr::new(self.range.first.ip(), port))

    }

}


#[cfg(test)]
mod tests {

    use std::net::UdpSocket;

    use super::*;

    /// This range, displayed once parsed, none if refused.
    fn displayed(value: &str) -> Option<String> {
        value.parse::<RangeSocketAddr>().ok().map(|range| range.to_string())
    }

    #[test]
    fn parse() {

        assert_eq!(displayed("0.0.0.0:20017-20020").as_deref(), Some("0.0.0.0:20017-20020"));
        assert_eq!(displayed("127.0.0.1:20017").as_deref(), Some("127.0.0.1:20017"));
        assert_eq!(displayed("127.0.0.1:20017-20017").as_deref(), Some("127.0.0.1:20017"));
        assert_eq!(displayed("[::1]:20017-20020").as_deref(), Some("[::1]:20017-20020"));

        assert_eq!(displayed("127.0.0.1:20020-20017"), None);
        assert_eq!(displayed("127.0.0.1:20017-"), None);
        assert_eq!(displayed("20017-20020"), None);

    }

    /// Every port is given once, each following the one before, or the last.
    #[test]
    fn addrs() {

        let range = "127.0.0.1:65526-65535".parse::<RangeSocketAddr>().unwrap();
        for _ in 0..50 {

            let mut ports = range.to_socket_addrs().unwrap()
                .map(|addr| addr.port())
                .collect::<Vec<_>>();
            assert!(ports.windows(2).all(|pair| pair[1] == pair[0].checked_add(1).unwrap_or(65526)));

            ports.sort();
            assert_eq!(ports, (65526..=65535).collect::<Vec<_>>());

        }

        let single = "127.0.0.1:20017".parse::<RangeSocketAddr>().unwrap();
        assert_eq!(single.to_socket_addrs().unwrap().count(), 1);

    }

    /// A socket bound to a range skips the ports in use, and fails once they all are.
    #[test]
    fn bind() {

        let used = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = used.local_addr().unwrap().port();

        // Other programs may use some of these ports.
        let range = format!("127.0.0.1:{}-{}", port - 5, port + 5).parse::<RangeSocketAddr>().unwrap();
        let mut bound = Vec::new();
        let error = loop {
            match UdpSocket::bind(range) {
                Ok(socket) => bound.push(socket),
                Err(e) => break e,
            }
        };

        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert!((1..=10).contains(&bound.len()));

    }

}
