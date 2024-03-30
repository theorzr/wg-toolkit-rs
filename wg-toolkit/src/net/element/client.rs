//! Definition of the elements that can be sent from server to client
//! once connected to the base application..


use std::io::{self, Write, Read};

use glam::Vec3A;

use crate::util::io::*;

use super::{Element, SimpleElement, TopElement, NoopElement, ElementLength, ElementIdRange};
use super::entity::{MethodCall};


/// This modules defines in constants the numerical identifiers for
/// client app elements.
pub mod id {

    use super::ElementIdRange;

    pub const UPDATE_FREQUENCY_NOTIFICATION: u8 = 0x02;
    pub const SET_GAME_TIME: u8                 = 0x03;
    pub const RESET_ENTITIES: u8                = 0x04;
    pub const CREATE_BASE_PLAYER: u8            = 0x05;
    pub const CREATE_CELL_PLAYER: u8            = 0x06;
    // TODO: 0x07: DummyPacket
    // TODO: 0x08: SpaceProperty
    // TODO: 0x09: AddSpaceGeometryMapping
    // TODO: 0x0A: RemoveSpaceGeometryMapping
    // TODO: 0x0B: CreateEntity
    // TODO: 0x0C: CreateEntityDetailed
    pub const TICK_SYNC: u8                     = 0x13;
    pub const SELECT_PLAYER_ENTITY: u8          = 0x1A;
    pub const FORCED_POSITION: u8               = 0x1B;

    pub const ENTITY_METHOD: ElementIdRange     = ElementIdRange::new(0xA7, 0xFE);

}


/// Gives the number of updates per second that the client will get, with
/// the game time, as [`SetGameTime`] does.
#[derive(Debug, Clone)]
pub struct UpdateFrequencyNotification {
    /// The frequency in hertz.
    pub frequency: u8,
    /// The server game time.
    pub game_time: u32,
}

impl SimpleElement for UpdateFrequencyNotification {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_u8(self.frequency)?;
        write.write_u16(1)?;
        write.write_u32(self.game_time)
    }

    fn decode(read: &mut impl Read, _len: usize) -> io::Result<Self> {
        Ok(Self { 
            frequency: read.read_u8()?,
            // Skip 2 bytes that we don't use.
            game_time: { read.read_u16()?; read.read_u32()? },
        })
    }

}

impl TopElement for UpdateFrequencyNotification {
    const LEN: ElementLength = ElementLength::Fixed(7);
}


/// The server informs us of the current (server) game time.
#[derive(Debug, Clone)]
pub struct SetGameTime {
    /// The server game time.
    pub game_time: u32,
}

impl SimpleElement for SetGameTime {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_u32(self.game_time)
    }

    fn decode(read: &mut impl Read, _len: usize) -> io::Result<Self> {
        Ok(Self { game_time: read.read_u32()? })
    }

}

impl TopElement for SetGameTime {
    const LEN: ElementLength = ElementLength::Fixed(4);
}


/// The client has to forget the entities around its player.
#[derive(Debug, Clone)]
pub struct ResetEntities {
    pub keep_player_on_base: bool,
}

impl SimpleElement for ResetEntities {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_bool(self.keep_player_on_base)
    }

    fn decode(read: &mut impl Read, _len: usize) -> io::Result<Self> {
        Ok(Self { keep_player_on_base: read.read_bool()? })
    }

}

impl TopElement for ResetEntities {
    const LEN: ElementLength = ElementLength::Fixed(1);
}


/// Sent from the base when a player should be created, the entity id
/// is given with its type.
/// 
/// The remaining data will later be decoded properly depending on the
/// entity type, it's used for initializing its properties (TODO).
/// For example the `Login` entity receive the account UID.
#[derive(Debug, Clone)]
pub struct CreateBasePlayer<E> {
    /// The unique identifier of the entity being created.
    pub entity_id: u32,
    /// The entity type identifier being created.
    pub entity_type: u16,
    /// This string's usage is currently unknown.
    pub unk: String,
    /// The actual data to be sent for creating the player's entity.
    pub entity_data: E,
    /// This integer describe the number of entity components composing
    /// the entity, this value must be strictly equal to the same value
    /// as the client.
    /// 
    /// TODO: This number is used to know how much entity components
    /// must be parsed after this number. Components can be seen as
    /// regular components. **It's not currently implemented.**
    pub entity_components_count: u8,
}

impl<E: Element<Config = ()>> SimpleElement for CreateBasePlayer<E> {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_u32(self.entity_id)?;
        write.write_u16(self.entity_type)?;
        write.write_string_variable(&self.unk)?;
        self.entity_data.encode(&mut *write, &())?;
        write.write_u8(self.entity_components_count)
    }

    fn decode(read: &mut impl Read, len: usize) -> io::Result<Self> {
        Ok(Self {
            entity_id: read.read_u32()?,
            entity_type: read.read_u16()?,
            unk: read.read_string_variable()?,
            entity_data: E::decode(&mut *read, len - 7, &())?,
            entity_components_count: read.read_u8()?,
        })
    }
}

impl<E: Element<Config = ()>> TopElement for CreateBasePlayer<E> {
    const LEN: ElementLength = ElementLength::Variable16;
}


/// Tells which tick of the server the elements around it are from.
#[derive(Debug, Clone)]
pub struct TickSync {
    pub tick: u8,
}

impl SimpleElement for TickSync {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_u8(self.tick)
    }

    fn decode(read: &mut impl Read, _len: usize) -> io::Result<Self> {
        Ok(Self { tick: read.read_u8()? })
    }

}

impl TopElement for TickSync {
    const LEN: ElementLength = ElementLength::Fixed(1);
}


/// Sent by the server to inform that subsequent elements will target
/// the player entity.
#[derive(Debug, Default, Clone, Copy)]
pub struct SelectPlayerEntity;

impl NoopElement for SelectPlayerEntity { }
impl TopElement for SelectPlayerEntity {
    const LEN: ElementLength = ElementLength::Fixed(0);
}


/// The server imposes a position on an entity that the client moves by
/// itself, its own player for example, to correct or teleport it.
#[derive(Debug, Clone)]
pub struct ForcedPosition {
    pub entity_id: u32,
    pub space_id: u32,
    pub vehicle_entity_id: u32,
    pub position: Vec3A,
    pub direction: Vec3A,
}

impl SimpleElement for ForcedPosition {

    fn encode(&self, write: &mut impl Write) -> io::Result<()> {
        write.write_u32(self.entity_id)?;
        write.write_u32(self.space_id)?;
        write.write_u32(self.vehicle_entity_id)?;
        write.write_vec3(self.position)?;
        write.write_vec3(self.direction)
    }

    fn decode(read: &mut impl Read, _len: usize) -> io::Result<Self> {
        Ok(Self {
            entity_id: read.read_u32()?,
            space_id: read.read_u32()?,
            vehicle_entity_id: read.read_u32()?,
            position: read.read_vec3()?,
            direction: read.read_vec3()?,
        })
    }

}


pub const ENTITY_METHOD_ID_RANGE: ElementIdRange = ElementIdRange::new(0x4E, 0xA6);


/// Call a method on the currently selected client's entity.
pub struct EntityMethod<M: MethodCall> {
    pub method: M,
}

impl<M: MethodCall> EntityMethod<M> {



}



// /// Setting a selected entity's property value.
// #[derive(Debug)]
// pub struct EntityProperty {

// }

// impl EntityProperty {

//     pub const FIRST_ID: u8 = 0xA7;
//     pub const LAST_ID: u8 = 0xFE;

//     /// Convert a property index to a message id.
//     pub const fn index_to_id(index: u8) -> u8 {
//         Self::FIRST_ID + index
//     }

//     /// Convert a message id to method index.
//     pub const fn id_to_index(id: u8) -> u16 {
//         (id - Self::FIRST_ID) as _
//     }

// }
