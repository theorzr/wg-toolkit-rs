//! What the modules and the crew of a vehicle are, see [`VehicleModuleKind`].

use super::collision::VehiclePart;


/// What a module or a crew member of a vehicle is, outside of it, see [`ExternalModule`], or inside, see
/// [`InternalModule`]: a material of the game's common `materials`.
///
/// [`ExternalModule`]: super::external::ExternalModule
/// [`InternalModule`]: super::internal::InternalModule
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VehicleModuleKind {
    /// The left track, `leftTrack`: the inner one, if it has two.
    LeftTrack,
    /// The right track, `rightTrack`: the inner one, if it has two.
    RightTrack,
    /// The outer left track, the `leftTrack` of [`VehiclePart::OuterTracks`].
    OuterLeftTrack,
    /// The outer right track, the `rightTrack` of [`VehiclePart::OuterTracks`].
    OuterRightTrack,
    /// The gun, `gun`.
    Gun,
    /// The optics, `surveyingDevice`.
    Optics,
    /// The engine.
    Engine,
    /// The transmission, which is of the engine, see [`Self::damaged_kind`].
    Transmission,
    /// An ammunition rack.
    AmmoBay,
    /// The fuel tanks.
    FuelTank,
    /// The radio.
    Radio,
    /// The turret's ring.
    TurretRotator,
    /// The commander.
    Commander,
    /// The driver.
    Driver,
    /// The first gunner.
    Gunner1,
    /// The second gunner.
    Gunner2,
    /// The first loader.
    Loader1,
    /// The second loader.
    Loader2,
    /// The first radio operator.
    Radioman1,
    /// The second radio operator.
    Radioman2,
}

impl VehicleModuleKind {

    /// That of the group with this name of the collision model of this part, if it is a module.
    pub fn of_group(part: VehiclePart, group_name: &str) -> Option<Self> {
        match (part, group_name) {
            (VehiclePart::OuterTracks, "leftTrack") => Some(Self::OuterLeftTrack),
            (VehiclePart::OuterTracks, "rightTrack") => Some(Self::OuterRightTrack),
            (_, "leftTrack") => Some(Self::LeftTrack),
            (_, "rightTrack") => Some(Self::RightTrack),
            (_, "gun") => Some(Self::Gun),
            (_, "surveyingDevice") => Some(Self::Optics),
            _ => None,
        }
    }

    /// That of this material, if it is inside of the vehicles.
    pub fn of_internal_material(material: &str) -> Option<Self> {
        Some(match material {
            "engine" => Self::Engine,
            "transmission" => Self::Transmission,
            "ammoBay" => Self::AmmoBay,
            "fuelTank" => Self::FuelTank,
            "radio" => Self::Radio,
            "turretRotator" => Self::TurretRotator,
            "commander" => Self::Commander,
            "driver" => Self::Driver,
            "gunner_1" => Self::Gunner1,
            "gunner_2" => Self::Gunner2,
            "loader_1" => Self::Loader1,
            "loader_2" => Self::Loader2,
            "radioman_1" => Self::Radioman1,
            "radioman_2" => Self::Radioman2,
            _ => return None,
        })
    }

    /// Its name, for a player to read.
    pub fn name(self) -> &'static str {
        match self {
            Self::LeftTrack => "left track",
            Self::RightTrack => "right track",
            Self::OuterLeftTrack => "outer left track",
            Self::OuterRightTrack => "outer right track",
            Self::Gun => "gun",
            Self::Optics => "optics",
            Self::Engine => "engine",
            Self::Transmission => "transmission",
            Self::AmmoBay => "ammo rack",
            Self::FuelTank => "fuel tank",
            Self::Radio => "radio",
            Self::TurretRotator => "turret ring",
            Self::Commander => "commander",
            Self::Driver => "driver",
            Self::Gunner1 => "gunner",
            Self::Gunner2 => "gunner 2",
            Self::Loader1 => "loader",
            Self::Loader2 => "loader 2",
            Self::Radioman1 => "radio operator",
            Self::Radioman2 => "radio operator 2",
        }
    }

    /// The module that takes its damage, as its material's `extra` has it: itself, but the engine for the
    /// transmission.
    pub fn damaged_kind(self) -> Self {
        if self == Self::Transmission { Self::Engine } else { self }
    }

    /// Whether it is a crew member.
    pub fn is_crew_member(self) -> bool {
        matches!(self,
            Self::Commander |
            Self::Driver |
            Self::Gunner1 |
            Self::Gunner2 |
            Self::Loader1 |
            Self::Loader2 |
            Self::Radioman1 |
            Self::Radioman2
        )
    }

    /// Whether it is a track, an outer one or not.
    pub fn is_track(self) -> bool {
        matches!(self, Self::LeftTrack | Self::RightTrack) || self.is_outer_track()
    }

    /// Whether it is an outer track.
    pub fn is_outer_track(self) -> bool {
        matches!(self, Self::OuterLeftTrack | Self::OuterRightTrack)
    }

    /// The module that protects it, if its vehicle has one, taking its damage until it is destroyed: the
    /// vehicles' `extrasProtection`.
    pub fn protected_by(self) -> Option<Self> {
        match self {
            Self::LeftTrack => Some(Self::OuterLeftTrack),
            Self::RightTrack => Some(Self::OuterRightTrack),
            _ => None,
        }
    }

}
