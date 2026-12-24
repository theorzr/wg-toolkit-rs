//! Providing an bundle-oriented socket, backed by an UDP socket.

use std::net::{self, SocketAddr, ToSocketAddrs};
use std::collections::HashMap;
use std::io::{self, Cursor};
use std::sync::Arc;
use std::cell::Cell;

use mio::{Interest, Registry, Token};
use tracing::{debug, trace};
use mio::net::UdpSocket;
use mio::event::Source;
use blowfish::Blowfish;

use super::filter::{BlowfishReader, BlowfishWriter, blowfish::BLOCK_SIZE};
use super::packet::{self, Packet};
use super::bundle::Bundle;


/// Encryption magic, 0xDEADBEEF in little endian.
const ENCRYPTION_MAGIC: [u8; 4] = 0xDEADBEEFu32.to_le_bytes();
/// Encryption footer length, 1 byte for wastage count + 4 bytes magic.
const ENCRYPTION_FOOTER_LEN: usize = ENCRYPTION_MAGIC.len() + 1;

// What encrypting a packet adds at most, its footer and padding, packets leave free.
const _: () = assert!(ENCRYPTION_FOOTER_LEN + BLOCK_SIZE - 1 <= packet::PACKET_ENCRYPTION_SPARE_LEN);


/// A tiny wrapper around UDP socket that allows sending and receiving raw packets, with
/// support for encryption of specific socket addresses.
///
/// It never blocks: receiving fails with [`io::ErrorKind::WouldBlock`] when no packet is
/// there, a [`mio::Poll`] it is registered with telling when one comes.
#[derive(Debug)]
pub struct PacketSocket {
    /// The inner socket.
    socket: UdpSocket,
    /// Possible symmetric encryption on given socket addresses.
    encryption: HashMap<SocketAddr, Arc<Blowfish>>,
    /// What it sent and received.
    stat: Stat,
}

/// What a socket sent and received, counted as it does.
#[derive(Debug, Default)]
struct Stat {
    /// How many bytes it sent.
    total_send_size: Cell<usize>,
    /// How many packets it sent.
    total_send_count: Cell<usize>,
    /// How many bytes it received.
    total_recv_size: Cell<usize>,
    /// How many packets it received.
    total_recv_count: Cell<usize>,
}

impl PacketSocket {

    /// Create a packet socket by creating an underlying UDP socket bound to the given
    /// address, the first that can be if there are several.
    pub fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let socket = net::UdpSocket::bind(addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: UdpSocket::from_std(socket),
            encryption: HashMap::new(),
            stat: Stat::default(),
        })
    }

    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    #[inline]
    pub fn set_encryption(&mut self, addr: SocketAddr, blowfish: Arc<Blowfish>) {
        self.encryption.insert(addr, blowfish);
    }

    #[inline]
    pub fn remove_encryption(&mut self, addr: SocketAddr) {
        self.encryption.remove(&addr);
    }

    /// Get a snapshot of this socket's statistics.
    pub fn stat(&self) -> PacketSocketStat {
        PacketSocketStat {
            total_send_size: self.stat.total_send_size.get(),
            total_send_count: self.stat.total_send_count.get(),
            total_recv_size: self.stat.total_recv_size.get(),
            total_recv_count: self.stat.total_recv_count.get(),
        }
    }

    /// Receive a packet from some peer, without encryption if set for the address. It never
    /// blocks, see [`Self::recv`].
    pub fn recv_without_encryption(&self) -> io::Result<(Packet, SocketAddr)> {
        
        let mut packet = Packet::new();
        let (len, addr) = loop {
            match self.socket.recv_from(packet.buf_mut()) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                res => break res?,
            }
        };

        if len < packet::PACKET_HEADER_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "received packet is too small"));
        }

        // Adjust the data length depending on what have been received.
        packet.set_len(len);

        self.stat.total_recv_size.update(|total| total + len);
        self.stat.total_recv_count.update(|total| total + 1);

        Ok((packet, addr))

    }

    /// Receive a packet from some peer.
    ///
    /// It never blocks: it fails with [`io::ErrorKind::WouldBlock`] when no packet is there.
    /// It must be called until it does before waiting on the [`mio::Poll`] the socket is
    /// registered with, which only tells of packets coming, not of those left unread.
    pub fn recv(&self) -> io::Result<(Packet, SocketAddr)> {
        
        let (mut packet, addr) = self.recv_without_encryption()?;

        if let Some(blowfish) = self.encryption.get(&addr) {
            packet = decrypt_packet(packet, &blowfish)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid encryption"))?;
        }
    
        Ok((packet, addr))

    }

    /// Send a packet to the given peer, without encryption if set for the address.
    ///
    /// It never blocks: with no room left in the system's buffer, the packet is lost as it
    /// could be on its way, and is sent again later if reliable. So nothing has to be waited
    /// for with the [`mio::Poll`].
    pub fn send_without_encryption(&self, packet: &Packet, addr: SocketAddr) -> io::Result<usize> {
        self.stat.total_send_size.update(|total| total + packet.len());
        self.stat.total_send_count.update(|total| total + 1);
        match self.socket.send_to(packet.slice(), addr) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                debug!(%addr, "Lost a packet to send: the socket's buffer is full");
                Ok(packet.len())
            }
            res => res,
        }
    }

    /// Send a packet to the given peer, with the given blowfish encryption.
    /// It never blocks, see [`Self::send_without_encryption`].
    pub fn send_with_encryption(&self, packet: &Packet, addr: SocketAddr, blowfish: &Blowfish) -> io::Result<usize> {
        let mut dst_packet = encryption_packet::take();
        encrypt_packet_raw(packet, blowfish, &mut dst_packet);
        let size = self.send_without_encryption(&dst_packet, addr)?;
        encryption_packet::put(dst_packet);
        Ok(size)
    }

    /// Send a packet to the given peer.
    /// It never blocks, see [`Self::send_without_encryption`].
    pub fn send(&self, packet: &Packet, addr: SocketAddr) -> io::Result<usize> {
        if let Some(blowfish) = self.encryption.get(&addr) {
            self.send_with_encryption(packet, addr, &blowfish)
        } else {
            self.send_without_encryption(packet, addr)
        }
    }

    /// Send all packets in a bundle to the given peer, without encryption if set for the address.
    /// It never blocks, see [`Self::send_without_encryption`].
    pub fn send_bundle_without_encryption(&self, bundle: &Bundle, addr: SocketAddr) -> io::Result<usize> {
        let mut size = 0;
        for packet in bundle.iter() {
            size += self.send_without_encryption(packet, addr)?;
        }
        Ok(size)
    }

    /// Send all packets in a bundle to the given peer, with the given blowfish encryption.
    /// It never blocks, see [`Self::send_without_encryption`].
    pub fn send_bundle_with_encryption(&self, bundle: &Bundle, addr: SocketAddr, blowfish: &Blowfish) -> io::Result<usize> {

        let mut dst_packet = encryption_packet::take();
        let mut size = 0;

        for packet in bundle.iter() {
            dst_packet.reset();
            encrypt_packet_raw(packet, &blowfish, &mut dst_packet);
            size += self.send_without_encryption(&dst_packet, addr)?;
        }

        encryption_packet::put(dst_packet);

        Ok(size)
        
    }

    /// Send all packets in a bundle to the given peer.
    /// It never blocks, see [`Self::send_without_encryption`].
    pub fn send_bundle(&self, bundle: &Bundle, addr: SocketAddr) -> io::Result<usize> {
        if let Some(blowfish) = self.encryption.get(&addr) {
            self.send_bundle_with_encryption(bundle, addr, &blowfish)
        } else {
            self.send_bundle_without_encryption(bundle, addr)
        }
    }

}

impl Source for PacketSocket {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.socket.register(registry, token, interests)
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.socket.reregister(registry, token, interests)
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.socket.deregister(registry)
    }

}

/// A snapshot of packet socket statistics.
#[derive(Debug)]
pub struct PacketSocketStat {
    pub total_send_size: usize,
    pub total_send_count: usize,
    pub total_recv_size: usize,
    pub total_recv_count: usize,
}

/// Decrypt a packet of a given length with a blowfish key. Note that the destination 
/// packet will be completely erased, so the inner data is not relevant.
fn decrypt_packet_raw(src_packet: &Packet, bf: &Blowfish, dst_packet: &mut Packet) -> bool {

    let len = src_packet.len();

    dst_packet.set_len(len);

    // Decrypt the incoming packet into the new clear packet.
    // We don't need to set the length yet because this packet will be synchronized just 
    // after. We don't encrypt the prefix.
    let src = &src_packet.slice()[packet::PACKET_PREFIX_LEN..];
    let dst = &mut dst_packet.slice_mut()[packet::PACKET_PREFIX_LEN..];
    
    // Note that src and dst have the same length, thanks to blowfish encryption.
    // Then we can already check the length and ensures that it is a multiple of
    // blowfish block size *and* can contain the wastage and encryption magic.
    if src.len() % BLOCK_SIZE != 0 {
        trace!("Invalid source body length: {}, block size: {BLOCK_SIZE}", src.len());
        return false;
    } else if src.len() < ENCRYPTION_FOOTER_LEN {
        trace!("Invalid source body length: {}, min len: {ENCRYPTION_FOOTER_LEN}", src.len());
        return false;
    }

    // Unwrapping because we know that source/destination have the same length.
    io::copy(
        &mut BlowfishReader::new(Cursor::new(src), &bf), 
        &mut Cursor::new(&mut *dst),
    ).unwrap();

    let wastage_begin = src.len() - 1;
    let magic_begin = wastage_begin - 4;

    // Check invalid magic.
    if &dst[magic_begin..wastage_begin] != &ENCRYPTION_MAGIC {
        trace!("Invalid destination packet magic: {:X}, expected: {:X}", 
            crate::util::BytesFmt(&dst[magic_begin..wastage_begin]),
            crate::util::BytesFmt(&ENCRYPTION_MAGIC));
        return false;
    }

    // Get the wastage count and compute the packet's length.
    // Note that wastage count also it self length.
    let wastage = dst[wastage_begin];
    assert!(wastage <= BLOCK_SIZE as u8, "temporary check that wastage is not greater than block size");

    dst_packet.set_len(len - wastage as usize - ENCRYPTION_MAGIC.len());
    // Copy the prefix directly because it is clear.
    dst_packet.write_prefix(src_packet.read_prefix());

    true

}

/// Encrypt source packet with the given blowfish key and write it to the destination
/// raw packet. Everything except the packet prefix is encrypted, and the destination
/// packet will have a size that is a multiple of blowfish's block size (8). The clear
/// data is also padded to block size, but with additional data at the end: encryption
/// signature (0xDEADBEEF in little endian) and the wastage count + 1 on the last byte.
fn encrypt_packet_raw(src_packet: &Packet, bf: &Blowfish, dst_packet: &mut Packet) {
    
    // Get the minimum, unpadded length of this packet with encryption footer appended to it.
    let mut len = src_packet.len() - packet::PACKET_PREFIX_LEN + ENCRYPTION_FOOTER_LEN;

    // The wastage amount is basically the padding + 1 for the wastage itself.
    let padding = (BLOCK_SIZE - (len % BLOCK_SIZE)) % BLOCK_SIZE;
    len += padding;

    // Clone the packet data into a new vec and append the padding and the footer.
    let mut clear_data = src_packet.slice()[packet::PACKET_PREFIX_LEN..].to_vec();
    clear_data.reserve_exact(padding + ENCRYPTION_FOOTER_LEN);
    clear_data.extend_from_slice(&[0u8; BLOCK_SIZE - 1][..padding]); // Padding
    clear_data.extend_from_slice(&ENCRYPTION_MAGIC); // Magic
    clear_data.push(padding as u8 + 1); // Wastage count (+1 for it self size)

    debug_assert_eq!(clear_data.len(), len, "incoherent length");
    debug_assert_eq!(clear_data.len() % 8, 0, "data not padded as expected");
    
    // +4 for the prefix.
    dst_packet.set_len(clear_data.len() + 4);

    // Unwrapping because we know that source/destination have the same length.
    io::copy(
        &mut Cursor::new(&clear_data[..]), 
        &mut BlowfishWriter::new(Cursor::new(&mut dst_packet.slice_mut()[packet::PACKET_PREFIX_LEN..]), bf),
    ).unwrap();
    
    // Copy the prefix directly because it is clear.
    dst_packet.write_prefix(src_packet.read_prefix());

}

/// Decrypt a source packet given a blowfish key, return the clear packet if success,
/// if the decryption fails it return the source packet not touched.
pub fn decrypt_packet(src_packet: Packet, bf: &Blowfish) -> Result<Packet, Packet> {
    let mut dst_packet = encryption_packet::take();
    if decrypt_packet_raw(&src_packet, bf, &mut dst_packet) {
        encryption_packet::put(src_packet);
        Ok(dst_packet)
    } else {
        encryption_packet::put(dst_packet);
        Err(src_packet)
    }
}

/// Encrypt a source packet given a blowfish key, return the encrypted packet.
pub fn encrypt_packet(src_packet: Packet, bf: &Blowfish) -> Packet {
    let mut dst_packet = encryption_packet::take();
    encrypt_packet_raw(&src_packet, bf, &mut dst_packet);
    encryption_packet::put(src_packet);
    dst_packet
}

/// Internal module to isolate implementation detail, the goal is just to avoid wasting
/// already allocated packets by keeping an encryption packet around.
mod encryption_packet {

    use crate::net::packet::Packet;
    use std::cell::Cell;
    
    thread_local! {
        static ENCRYPTION_PACKET: Cell<Option<Packet>> = Cell::new(None);
    }

    pub fn take() -> Packet {
        ENCRYPTION_PACKET.take().unwrap_or_else(|| Packet::new())
    }

    pub fn put(mut packet: Packet) {
        packet.reset();
        ENCRYPTION_PACKET.set(Some(packet));
    }

}


#[cfg(test)]
mod tests {

    use std::num::NonZero;

    use blowfish::cipher::KeyInit;

    use super::super::bundle::BUNDLE_PACKET_CAP;
    use super::super::packet::PacketConfig;
    use super::super::seq::Seq;
    use super::*;

    #[test]
    fn full_packet_fits_once_encrypted() {

        // A packet filled with as much data as a bundle puts, and every footer, a
        // hundred single acks pending: encrypted, it still fits.
        let mut packet = Packet::new();
        packet.grow(BUNDLE_PACKET_CAP).fill(0xAA);

        let mut config = PacketConfig::new();
        config.set_sequence_range(Seq::new(1).unwrap(), Seq::new(3).unwrap());
        config.set_first_request_offset(0);
        config.set_last_reliable_sequence_num(Seq::new(1).unwrap());
        config.set_reliable(true);
        config.set_sequence_num(Seq::new(2).unwrap());
        config.set_cumulative_ack(Seq::new(1).unwrap());
        config.set_indexed_channel(NonZero::new(1).unwrap(), NonZero::new(1).unwrap());
        config.set_has_checksum(true);
        config.single_acks_mut().extend((0..100).map(|num| Seq::new(num).unwrap()));
        packet.write_config(&mut config);
        assert!(!config.single_acks().is_empty(), "every ack written");

        let blowfish = Blowfish::new_from_slice(&[7; 16]).unwrap();
        let encrypted = encrypt_packet(packet, &blowfish);
        assert!(encrypted.len() <= packet::PACKET_CAP, "{}", encrypted.len());

    }

}
