//! The game's own battle replays, `.wotreplay` files: the battle's description, then
//! every packet its client received during it, with when, see [`Replay`].
//!
//! Layout, all integers little endian:
//!
//! ```text
//! file:    u32 magic 0x11343212, u32 block count, block × count, stream
//! block:   u32 len, [u8; len] JSON: the battle's description, then its results
//! stream:  u32 decompressed len, u32 compressed len, [u8; 8] × n
//! packet:  u32 len, u32 kind, f32 time, [u8; len]
//! ```
//!
//! The stream's 8-byte blocks are each deciphered with Blowfish, the game's replay key,
//! then XORed with the previous deciphered block, but the first one, and the whole is
//! a zlib stream of packets, until one of kind `0xFFFFFFFF`. A packet's time is in
//! seconds since the client started recording.
//!
//! Its NRL packets are the client's `Nrl*` elements, which an [`NrlTree`] follows, but
//! they number dynamic components as the scripts the replay was recorded on did, which
//! may differ from those it is read with, see [`ScriptDispatch::set_nrl_id_offset`].
//!
//! [`NrlTree`]: crate::app::nrl::NrlTree
//! [`ScriptDispatch::set_nrl_id_offset`]: crate::app::dispatch::ScriptDispatch::set_nrl_id_offset

use std::io::{self, Read};
use std::path::Path;
use std::fs;

use blowfish::cipher::{BlockDecrypt, KeyInit, Block};
use byteorder::{LittleEndian as LE, ReadBytesExt};
use flate2::read::ZlibDecoder;
use blowfish::Blowfish;
use glam::Vec3;

use crate::app::client::element::NrlStream;


/// The magic number every replay starts with.
const REPLAY_MAGIC: u32 = 0x11343212;

/// The Blowfish key the game's client enciphers its replays' stream with, from the
/// community's replay unpackers.
const REPLAY_KEY: [u8; 16] = [
    0xDE, 0x72, 0xBE, 0xA0, 0xDE, 0x04, 0xBE, 0xB1,
    0xDE, 0xFE, 0xBE, 0xEF, 0xDE, 0xAD, 0xBE, 0xEF,
];

/// The kind of the packet ending a replay's stream.
const END_KIND: u32 = 0xFFFF_FFFF;


/// A battle replay read whole, see the module's documentation.
#[derive(Debug)]
pub struct Replay {
    /// Its JSON blocks: the battle's description, then its results if the battle ended
    /// while recording.
    pub blocks: Vec<String>,
    /// Its packets, deciphered and decompressed, as recorded.
    stream: Vec<u8>,
}

impl Replay {

    /// Read the replay at this path, its stream deciphered and decompressed.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::read(&fs::read(path)?)
    }

    /// Read a replay from its file's bytes, its stream deciphered and decompressed.
    pub fn read(data: &[u8]) -> io::Result<Self> {

        let mut reader = data;
        if reader.read_u32::<LE>()? != REPLAY_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a replay: wrong magic number"));
        }

        let block_count = reader.read_u32::<LE>()?;
        let mut blocks = Vec::with_capacity(block_count as usize);
        for _ in 0..block_count {
            let len = reader.read_u32::<LE>()? as usize;
            let block = reader.get(..len).ok_or(io::ErrorKind::UnexpectedEof)?;
            blocks.push(String::from_utf8_lossy(block).into_owned());
            reader = &reader[len..];
        }

        let decompressed_len = reader.read_u32::<LE>()? as usize;
        let _compressed_len = reader.read_u32::<LE>()?;
        let compressed = decipher(reader);
        let mut stream = Vec::with_capacity(decompressed_len);
        ZlibDecoder::new(&compressed[..]).read_to_end(&mut stream)?;

        Ok(Self { blocks, stream })

    }

    /// Its packets, in the order recorded, until its end packet.
    pub fn packets(&self) -> ReplayPackets<'_> {
        ReplayPackets { stream: &self.stream }
    }

}

/// Decipher a replay's stream, see the module's documentation: a trailing partial block
/// is left out.
fn decipher(enciphered: &[u8]) -> Vec<u8> {

    let cipher: Blowfish = Blowfish::new_from_slice(&REPLAY_KEY).unwrap();
    let mut deciphered = Vec::with_capacity(enciphered.len());
    let mut previous: Option<[u8; 8]> = None;

    for chunk in enciphered.chunks_exact(8) {
        let mut block = Block::<Blowfish>::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        let mut bytes: [u8; 8] = block.into();
        if let Some(previous) = previous {
            for (byte, previous_byte) in bytes.iter_mut().zip(previous) {
                *byte ^= previous_byte;
            }
        }
        previous = Some(bytes);
        deciphered.extend_from_slice(&bytes);
    }

    deciphered

}

/// The packets of a replay, see [`Replay::packets`].
#[derive(Debug)]
pub struct ReplayPackets<'a> {
    /// What is left of its stream.
    stream: &'a [u8],
}

impl<'a> Iterator for ReplayPackets<'a> {

    type Item = io::Result<ReplayPacket<'a>>;

    fn next(&mut self) -> Option<Self::Item> {

        if self.stream.is_empty() {
            return None;
        }

        let packet = ReplayPacket::read(&mut self.stream);
        match packet {
            Ok(packet) if packet.kind == END_KIND => {
                self.stream = &[];
                None
            }
            Ok(packet) => Some(Ok(packet)),
            Err(e) => {
                self.stream = &[];
                Some(Err(e))
            }
        }

    }

}

/// One packet of a replay, as its client received it.
#[derive(Debug, Clone, Copy)]
pub struct ReplayPacket<'a> {
    /// Its kind, which [`Self::record`] tells what it holds by.
    pub kind: u32,
    /// When its client got it, in seconds since it started recording.
    pub time: f32,
    /// What it holds, see [`ReplayRecord`].
    pub data: &'a [u8],
}

impl<'a> ReplayPacket<'a> {

    /// Read a packet off a replay's stream, which is left after it.
    fn read(stream: &mut &'a [u8]) -> io::Result<Self> {

        let len = stream.read_u32::<LE>()? as usize;
        let kind = stream.read_u32::<LE>()?;
        let time = stream.read_f32::<LE>()?;
        let data = stream.get(..len).ok_or(io::ErrorKind::UnexpectedEof)?;
        *stream = &stream[len..];

        Ok(Self { kind, time, data })

    }

    /// What it holds, for the kinds known, see [`ReplayRecord`].
    pub fn record(&self) -> io::Result<ReplayRecord<'a>> {

        let mut data = self.data;
        Ok(match self.kind {
            0x05 => ReplayRecord::EntityCreate(ReplayEntityCreate::read(&mut data)?),
            0x07 => ReplayRecord::EntityProperty(ReplayEntityValue::read(&mut data)?),
            0x08 => ReplayRecord::EntityMethod(ReplayEntityValue::read(&mut data)?),
            0x0A => ReplayRecord::Position(ReplayPosition::read(&mut data)?),
            0x0F => ReplayRecord::Space(ReplaySpace::read(&mut data)?),
            0x32 => ReplayRecord::NrlCreate(NrlStream::read_with(&mut read_nrl(&mut data)?, Some(0))?),
            0x35 => ReplayRecord::NrlUnlinkFlag,
            0x36 => ReplayRecord::NrlUpdateFlag,
            0x37 => ReplayRecord::NrlData(read_nrl(&mut data)?),
            _ => ReplayRecord::Other,
        })

    }

}

/// What a replay's packet holds, see [`ReplayPacket::record`].
#[derive(Debug, Clone)]
pub enum ReplayRecord<'a> {
    /// An entity entering its client's view (kind 5).
    EntityCreate(ReplayEntityCreate<'a>),
    /// One of an entity's properties changing (kind 7).
    EntityProperty(ReplayEntityValue<'a>),
    /// A method called on an entity's client (kind 8).
    EntityMethod(ReplayEntityValue<'a>),
    /// Where an entity is (kind 10).
    Position(ReplayPosition),
    /// The space the battle is in (kind 15).
    Space(ReplaySpace),
    /// NRL nodes created, an `NrlCreateNode` element's stream (kind 50).
    NrlCreate(NrlStream),
    /// One NRL node unlinked, its id the next record of the `NrlData` buffer, as an
    /// `NrlUnlinkTreeFlag` element says (kind 53).
    NrlUnlinkFlag,
    /// One NRL node updated, its id and update the next record of the `NrlData`
    /// buffer, as an `NrlUpdateNodeFlag` element says (kind 54).
    NrlUpdateFlag,
    /// A fragment of the NRL records the flags read, an `NrlData` element's (kind 55).
    NrlData(&'a [u8]),
    /// A kind not known here.
    Other,
}

/// An entity entering a replay's client's view, see [`ReplayRecord::EntityCreate`].
#[derive(Debug, Clone)]
pub struct ReplayEntityCreate<'a> {
    /// The entity's id.
    pub entity_id: u32,
    /// Its entity type's id, 1-based.
    pub type_id: u16,
    /// The id of the entity it is on, 0 for none.
    pub vehicle_id: u32,
    /// The id of its space.
    pub space_id: u32,
    /// Where it is.
    pub position: Vec3,
    /// Its direction: roll, pitch and yaw.
    pub direction: Vec3,
    /// The properties its client is given: a count byte, then each as its exposed
    /// index byte and its value.
    pub properties: &'a [u8],
}

impl<'a> ReplayEntityCreate<'a> {

    /// Read it off a packet's data.
    fn read(data: &mut &'a [u8]) -> io::Result<Self> {

        let entity_id = data.read_u32::<LE>()?;
        let type_id = data.read_u16::<LE>()?;
        let vehicle_id = data.read_u32::<LE>()?;
        let space_id = data.read_u32::<LE>()?;
        let _unknown = data.read_u32::<LE>()?;
        let position = read_vec3(data)?;
        // Sent as yaw, pitch and roll.
        let [yaw, pitch, roll] = read_vec3(data)?.to_array();
        let direction = Vec3::new(roll, pitch, yaw);
        let len = data.read_u32::<LE>()? as usize;
        let properties = data.get(..len).ok_or(io::ErrorKind::UnexpectedEof)?;

        Ok(Self { entity_id, type_id, vehicle_id, space_id, position, direction, properties })

    }

}

/// A property or a method of an entity and its value or arguments, see
/// [`ReplayRecord::EntityProperty`] and [`ReplayRecord::EntityMethod`].
#[derive(Debug, Clone, Copy)]
pub struct ReplayEntityValue<'a> {
    /// The entity's id.
    pub entity_id: u32,
    /// The property's or method's exposed index on the entity's client.
    pub index: u32,
    /// The property's value, or the method's arguments.
    pub data: &'a [u8],
}

impl<'a> ReplayEntityValue<'a> {

    /// Read it off a packet's data.
    fn read(data: &mut &'a [u8]) -> io::Result<Self> {

        let entity_id = data.read_u32::<LE>()?;
        let index = data.read_u32::<LE>()?;
        let len = data.read_u32::<LE>()? as usize;
        let value = data.get(..len).ok_or(io::ErrorKind::UnexpectedEof)?;

        Ok(Self { entity_id, index, data: value })

    }

}

/// Where an entity is, see [`ReplayRecord::Position`].
#[derive(Debug, Clone, Copy)]
pub struct ReplayPosition {
    /// The entity's id.
    pub entity_id: u32,
    /// The id of the entity it is on, 0 for none.
    pub vehicle_id: u32,
    /// Where it is.
    pub position: Vec3,
    /// How far its position may be off, as its client got it.
    pub position_error: Vec3,
    /// Its yaw, in radians.
    pub yaw: f32,
    /// Its pitch, in radians.
    pub pitch: f32,
    /// Its roll, in radians.
    pub roll: f32,
    /// Whether its client got it as an error correction.
    pub is_error: bool,
}

impl ReplayPosition {

    /// Read it off a packet's data.
    fn read(data: &mut &[u8]) -> io::Result<Self> {
        Ok(Self {
            entity_id: data.read_u32::<LE>()?,
            vehicle_id: data.read_u32::<LE>()?,
            position: read_vec3(data)?,
            position_error: read_vec3(data)?,
            yaw: data.read_f32::<LE>()?,
            pitch: data.read_f32::<LE>()?,
            roll: data.read_f32::<LE>()?,
            is_error: data.read_u8()? != 0,
        })
    }

}

/// The space a replay's battle is in, see [`ReplayRecord::Space`].
#[derive(Debug, Clone)]
pub struct ReplaySpace {
    /// The space's id.
    pub space_id: u32,
    /// The arena's id.
    pub arena_id: u32,
    /// The path of its space's directory, `spaces/<map>`.
    pub path: String,
}

impl ReplaySpace {

    /// Read it off a packet's data.
    fn read(data: &mut &[u8]) -> io::Result<Self> {

        let space_id = data.read_u32::<LE>()?;
        let arena_id = data.read_u32::<LE>()?;
        let len = data.read_u8()? as usize;
        let path = data.get(..len).ok_or(io::ErrorKind::UnexpectedEof)?;

        Ok(Self { space_id, arena_id, path: String::from_utf8_lossy(path).into_owned() })

    }

}

/// Read the NRL bytes of a packet's data, after their `u32` length.
fn read_nrl<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let len = data.read_u32::<LE>()? as usize;
    data.get(..len).ok_or(io::ErrorKind::UnexpectedEof.into())
}

/// Read a vector of three `f32`.
fn read_vec3(data: &mut &[u8]) -> io::Result<Vec3> {
    Ok(Vec3::new(data.read_f32::<LE>()?, data.read_f32::<LE>()?, data.read_f32::<LE>()?))
}
