//! The game objects a vehicle replicates to its clients: its guns' prefabs and its staged jet
//! boosters', see [`replicate_prefabs`].

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script::Field;
use wgtk::script_dict;

use crate::res::item_descr::IntCompactDescr;

use super::vehicle::Vehicle;
use super::Battle;


/// The most gun installations a vehicle has: its gun, and a secondary one.
pub const GUN_INSTALLATIONS: usize = 2;

/// The slots of a vehicle that its guns' prefabs go into, by gun installation: the
/// client's `getPartSlotNameByIndex`, its main gun's then its secondary one's.
const GUN_SLOTS: [&str; GUN_INSTALLATIONS] = ["gun", "gun1"];

/// How many network ids a vehicle's gun prefab takes: its gun slot's, its root's, and its
/// `normal` child's, the root's next one, as the client numbers a prefab's replicable
/// objects. Every gun prefab of the game holds these two only, its damaged and critical
/// states none, its secondary guns' too.
const GUN_PREFAB_IDS: u32 = 3;

/// The hull slot staged jet boosters' prefab goes into: `slotPrefabs/rocket_joint`.
const ROCKETS_SLOT: &str = "rocket_joint";

/// How many network ids staged jet boosters' prefab takes: its slot's, its root's, its
/// `normal` child's, which their component belongs to, then its `right_rocket` and
/// `left_rocket`, active while they burn, the root's next ones, as the client numbers a
/// prefab's replicable objects.
const ROCKETS_PREFAB_IDS: u32 = 5;

/// The first network id of staged jet boosters' prefabs, past every gun prefab's: our
/// choice.
const ROCKETS_FIRST_ID: u32 = 0x0100_0000;


/// How a client creates a replicated game object, numbered as it knows it,
/// `cgf_network.RecreateMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefabRecreateMethod {
    /// Created as the root of its prefab.
    Root = 1,
    /// Found among its parent's prefab's objects.
    Child = 2,
}

/// A vehicle's staged jet boosters' rockets in their replicated prefab, see
/// [`replicate_prefabs`]: active while the boosters burn, each then cycling through its
/// nozzles, which burn or fail as `StagedJetBoostersController` has it.
#[derive(Debug)]
pub struct ReplicatedRockets {
    /// The index of its right rocket in the component's `status`, its left one's next.
    index: usize,
    /// Whether the rockets are active as last sent.
    burning: bool,
}

impl ReplicatedRockets {

    /// Tell the clients of their `vehicle` whether the rockets burn, if that changed.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, burning: bool) {

        if burning == self.burning {
            return;
        }

        self.burning = burning;
        for index in [self.index, self.index + 1] {
            let active = NetworkReplicationPointComponent::STATUS.at(index).field(GameObjectStateInfo::ACTIVE);
            ctx.set(vehicle, active, burning);
        }

    }

}

/// Replicate the vehicle's guns' prefabs, of its type, to its clients, by gun
/// installation, those it has, which show its shots' flashes, recoil and sounds from
/// them, as the real server does: each gun's slot as a network object, a game object of
/// its prefab under it, and its `normal` child active, which holds them. The real
/// server's health observer switches each prefab to its normal state, which the
/// clients' prefab leaves to it. Their network ids, unique in the battle, follow from
/// the vehicle's index in `vehiclesInfo` and the gun installation, 0 being none.
/// Its staged jet boosters' prefab too, if it has one, in its [`ROCKETS_SLOT`], its
/// rockets inactive until they burn, see [`ReplicatedRockets`].
pub fn replicate_prefabs(
    ctx: &mut Ctx<Vehicle>,
    info_index: u32,
    type_descr: IntCompactDescr,
    gun_prefabs: [Option<&str>; GUN_INSTALLATIONS],
    rockets_prefab: Option<&str>,
) -> Option<ReplicatedRockets> {

    let mut objects = Vec::new();
    let mut slots = Vec::new();
    for (installation, prefab) in gun_prefabs.into_iter().enumerate() {

        let Some(prefab) = prefab else { continue };
        let slot_id = 1 + (info_index * GUN_INSTALLATIONS as u32 + installation as u32) * GUN_PREFAB_IDS;
        let root_id = slot_id + 1;

        objects.push(GameObjectStateInfo {
            prefabPath: prefab.to_string(),
            recreateMethod: PrefabRecreateMethod::Root as u8,
            networkID: root_id,
            parentID: slot_id,
            active: true,
        });
        objects.push(GameObjectStateInfo {
            prefabPath: String::new(),
            recreateMethod: PrefabRecreateMethod::Child as u8,
            networkID: root_id + 1,
            parentID: root_id,
            active: true,
        });
        slots.push(VehicleHierarchyInfo {
            slotName: GUN_SLOTS[installation].to_string(),
            networkID: slot_id,
        });

    }

    let mut rockets_index = None;
    if let Some(prefab) = rockets_prefab {

        let slot_id = rockets_first_id(info_index);
        let root_id = slot_id + 1;

        objects.push(GameObjectStateInfo {
            prefabPath: prefab.to_string(),
            recreateMethod: PrefabRecreateMethod::Root as u8,
            networkID: root_id,
            parentID: slot_id,
            active: true,
        });
        // Its `normal` child, then its right and left rockets.
        for (child_id, active) in [(root_id + 1, true), (root_id + 2, false), (root_id + 3, false)] {
            objects.push(GameObjectStateInfo {
                prefabPath: String::new(),
                recreateMethod: PrefabRecreateMethod::Child as u8,
                networkID: child_id,
                parentID: root_id,
                active,
            });
        }
        rockets_index = Some(objects.len() - 2);
        slots.push(VehicleHierarchyInfo {
            slotName: ROCKETS_SLOT.to_string(),
            networkID: slot_id,
        });

    }

    if slots.is_empty() {
        return None;
    }

    let vehicle = ctx.me();
    ctx.show_component::<NetworkReplicationPointComponent>(vehicle, Audience::AllClients);
    ctx.set(vehicle, NetworkReplicationPointComponent::STATUS, objects);
    ctx.set(vehicle, NetworkReplicationPointComponent::REMOVED, Vec::new());

    ctx.show_component::<NetworkVehicleHierarchy>(vehicle, Audience::AllClients);
    ctx.set(vehicle, NetworkVehicleHierarchy::VEH_TYPE_CD, type_descr.to_int() as u32);
    ctx.set(vehicle, NetworkVehicleHierarchy::HIERARCHY_INFO, slots);

    rockets_index.map(|index| ReplicatedRockets { index, burning: false })

}

/// The first network id of the vehicle's staged jet boosters' prefab, its slot's, of
/// its index in `vehiclesInfo`, see [`ROCKETS_PREFAB_IDS`].
pub fn rockets_first_id(info_index: u32) -> u32 {
    ROCKETS_FIRST_ID + info_index * ROCKETS_PREFAB_IDS
}

/// The CGF game objects an entity replicates to its clients, which create each from
/// its prefab, under its network id, see the client's `cgf_network`.
#[derive(Debug)]
pub enum NetworkReplicationPointComponent {}

impl Component<Vehicle> for NetworkReplicationPointComponent {

    const NAME: &'static str = "NetworkReplicationPointComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .property(Self::REMOVED);
    }

}

impl NetworkReplicationPointComponent {
    /// Those it replicates.
    pub const STATUS: Property<Self, Vec<GameObjectStateInfo>> = Property::new("status");
    /// The network ids of those removed since.
    pub const REMOVED: Property<Self, Vec<u32>> = Property::new("removed");
}

script_dict! {
    /// `GAME_OBJECT_STATE_INFO`: a replicated game object, of its prefab, created as its
    /// `cgf_network.RecreateMethod`, under its network id, a child of its parent's, or
    /// of none, and whether it is active.
    #[derive(Debug, Clone)]
    pub struct GameObjectStateInfo {
        /// Its prefab, empty for an object of its parent's.
        pub prefabPath: String,
        /// Its `cgf_network.RecreateMethod`.
        pub recreateMethod: u8,
        /// Its network id.
        pub networkID: u32,
        /// Its parent's network id, 0 for none.
        pub parentID: u32,
        /// Whether it is active.
        pub active: bool,
    }
}

impl GameObjectStateInfo {
    /// Its `active` field, set alone.
    const ACTIVE: Field<Self, bool> = Field::new("active");
}

/// Where a vehicle's replicated game objects go: each into one of its slots, as the
/// client's `createClientVehicleHierarchy` puts it there once its appearance is
/// ready.
#[derive(Debug)]
pub enum NetworkVehicleHierarchy {}

impl Component<Vehicle> for NetworkVehicleHierarchy {

    const NAME: &'static str = "NetworkVehicleHierarchy";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::VEH_TYPE_CD)
            .property(Self::HIERARCHY_INFO);
    }

}

impl NetworkVehicleHierarchy {
    /// Its type's integer compact descriptor.
    pub const VEH_TYPE_CD: Property<Self, u32> = Property::new("vehTypeCD");
    /// Where each of its game objects goes.
    pub const HIERARCHY_INFO: Property<Self, Vec<VehicleHierarchyInfo>> = Property::new("hierarchyInfo");
}

script_dict! {
    /// `VEHICLE_HIERARCHY_INFO`: the slot of a vehicle that a replicated game object, by
    /// its network id, goes into.
    #[derive(Debug, Clone)]
    pub struct VehicleHierarchyInfo {
        /// The vehicle's slot.
        pub slotName: String,
        /// The network id of the object that goes into it.
        pub networkID: u32,
    }
}
