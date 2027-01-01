//! What is inside of the vehicles, their modules and their crews, each a box: the game's client doesn't
//! have it, its collision models being stripped of it. See [`InternalModule`].

use glam::Vec3;

use super::module::VehicleModuleKind;
use super::collision::VehiclePart;


/// Where each vehicle's modules and crew are: rows of `vehicle,part,module`, the box's least x, y and z then
/// its greatest, in metres, and `source`. The vehicle is by its nation and its name, `uk:GB84_Chieftain_Mk6`,
/// the part is `hull`, a turret's name, or `gun` for what pitches with the gun of an oscillating turret, and
/// the box is in that part's frame. A module of several volumes, split racks say, has a row for each. The
/// source is `measured` or `client` for a box that a model of the game gives, else the box is guessed.
const INTERNAL_MODULES: &str = include_str!("../../data/vehicle/internals.csv");

/// A module or a crew member inside of a vehicle, as the box it takes up, or one of them if it has several.
#[derive(Debug, Clone, PartialEq)]
pub struct InternalModule {
    /// What it is.
    pub kind: VehicleModuleKind,
    /// The part it is in and moves with: the hull, the turret, or the gun in an oscillating turret.
    pub part: VehiclePart,
    /// Its box in its part's frame, minimum then maximum.
    pub bounds: [Vec3; 2],
    /// Whether its box is guessed, no model of the game giving it.
    pub guessed: bool,
}

impl InternalModule {

    /// Those of a vehicle, by its nation and its name, with this turret, see [`INTERNAL_MODULES`]: none for a
    /// vehicle that isn't there.
    pub fn of_vehicle(nation: &str, vehicle_name: &str, turret_name: &str) -> Vec<Self> {
        INTERNAL_MODULES.lines()
            .filter_map(|line| {
                line.strip_prefix(nation)?
                    .strip_prefix(':')?
                    .strip_prefix(vehicle_name)?
                    .strip_prefix(',')
            })
            .filter_map(|row| Self::read(row, turret_name))
            .collect()
    }

    /// Read it from its row, without its vehicle: none if it is in another turret than this one.
    fn read(row: &str, turret_name: &str) -> Option<Self> {

        let mut columns = row.split(',');
        let part = match columns.next()? {
            "hull" => VehiclePart::Hull,
            "gun" => VehiclePart::Gun,
            name if name == turret_name => VehiclePart::Turret,
            _ => return None,
        };
        let kind = VehicleModuleKind::of_internal_material(columns.next()?)?;

        let mut corners = [0.0; 6];
        for coordinate in &mut corners {
            *coordinate = columns.next()?.parse().ok()?;
        }
        let guessed = !matches!(columns.next()?, "measured" | "client");

        Some(Self {
            kind,
            part,
            bounds: [Vec3::from_slice(&corners[..3]), Vec3::from_slice(&corners[3..])],
            guessed,
        })

    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// The parts of these modules' ammunition racks, each once.
    fn rack_parts(modules: &[InternalModule]) -> Vec<VehiclePart> {
        let mut rack_parts = modules.iter()
            .filter(|module| module.kind == VehicleModuleKind::AmmoBay)
            .map(|module| module.part)
            .collect::<Vec<_>>();
        rack_parts.dedup();
        rack_parts
    }

    /// The Chieftain Mk. 6 has racks in its hull and its turret, and the AMX 50 B, of an oscillating turret,
    /// in its hull and with its gun. Only the Chieftain's turret ring is guessed. A turret has its own modules only, and so does a vehicle whose name
    /// starts as another's.
    #[test]
    fn modules_of_vehicle() {

        let chieftain = InternalModule::of_vehicle("uk", "GB84_Chieftain_Mk6", "Turret_1_GB84_Chieftain_Mk6");
        assert_eq!(rack_parts(&chieftain), [VehiclePart::Hull, VehiclePart::Turret]);
        assert!(chieftain.iter().all(|module| module.guessed == (module.kind == VehicleModuleKind::TurretRotator)));

        let amx = InternalModule::of_vehicle("france", "F10_AMX_50B", "Turret_1_F10_AMX_50B");
        assert_eq!(rack_parts(&amx), [VehiclePart::Hull, VehiclePart::Gun]);

        let other_turret = InternalModule::of_vehicle("uk", "GB84_Chieftain_Mk6", "Turret_2");
        assert!(other_turret.iter().all(|module| module.part == VehiclePart::Hull));
        assert!(InternalModule::of_vehicle("uk", "GB84_Chieftain", "").is_empty());

    }

    /// Every row of the table is read, its box not inside out.
    #[test]
    fn every_row() {
        for line in INTERNAL_MODULES.lines().skip(1) {
            let row = line.split_once(',').unwrap().1;
            let turret_name = row.split(',').next().unwrap();
            let module = InternalModule::read(row, turret_name).unwrap_or_else(|| panic!("{line}"));
            assert!(module.bounds[0].cmplt(module.bounds[1]).all(), "{line}");
        }
    }

}
