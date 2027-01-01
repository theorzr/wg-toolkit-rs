//! The optional devices mounted on a vehicle in a battle, see [`Devices`].

use tracing::info;

use wgtk::app::entity::EntityRef;
use wgtk::app::base::Ctx;
use wgtk::script_dict;

use crate::res::device::{DeviceEffects, StillEffect};

use super::modifier::VehicleModifiers;
use super::own_vehicle::OwnVehicle;
use super::step::VehicleStep;
use super::vehicle::Vehicle;
use super::Battle;


/// The optional devices mounted on a vehicle, which change it for the whole battle. Two of them only work while it stands
/// still, its hull at least: a stereoscope and a camouflage net, whose icons its client shows lit then.
///
/// ```text
///   off ──its vehicle stands still for its delay──▶ on
///   on  ──its vehicle moves──▶ off
/// ```
#[derive(Debug)]
pub struct Devices {
    /// What they all do together.
    effects: DeviceEffects,
    /// The game time its vehicle stands still since, none while it moves.
    still_since: Option<f64>,
    /// The ids of those working while it stands still that do now.
    on_ids: Vec<u16>,
}

impl Devices {

    /// Those doing this together.
    pub fn new(effects: DeviceEffects) -> Self {
        Self {
            effects,
            still_since: None,
            on_ids: Vec::new(),
        }
    }

    /// What they all do together.
    pub fn effects(&self) -> &DeviceEffects {
        &self.effects
    }

    /// The client driving their `vehicle` has it: it is told which of those working while it stands still do.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if self.still_effects().next().is_some() {
            ctx.set(vehicle, OwnVehicle::VEHICLE_OPTIONAL_DEVICE_STATUS_LIST, self.statuses());
        }
    }

    /// Step them, their vehicle `moving` or not: those working while it stands still are switched on or off.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, moving: bool) {

        if !self.stand_still(!moving && step.alive, step.now) {
            return;
        }

        info!(entity_id = %step.vehicle.entity_id(), on = ?self.on_ids, "Switched a vehicle's optional devices");
        step.modifiers_changed = true;
        if ctx.is_component_shown::<OwnVehicle>(step.vehicle) {
            ctx.set(step.vehicle, OwnVehicle::VEHICLE_OPTIONAL_DEVICE_STATUS_LIST, self.statuses());
        }

    }

    /// Their vehicle stands `still` or not at game time `now`. Whether that switches some on or off.
    fn stand_still(&mut self, still: bool, now: f64) -> bool {

        self.still_since = if still { self.still_since.or(Some(now)) } else { None };

        let still_time = self.still_since.map_or(-1.0, |since| now - since);
        let on_ids = self.still_effects()
            .filter(|effect| still_time >= f64::from(effect.delay))
            .map(|effect| effect.device_id)
            .collect::<Vec<_>>();

        let switched = on_ids != self.on_ids;
        self.on_ids = on_ids;
        switched

    }

    /// Their vehicle is heavier, moves, aims and reloads as they have it. The top speeds that they add are to be so before
    /// anything multiplies them.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        let effects = &self.effects;
        let mobility_def = &mut modifiers.mobility_def;
        let own_weight = mobility_def.weight;
        mobility_def.weight += effects.weight;
        mobility_def.engine_power *= effects.engine_power_factor;
        mobility_def.speed_forward += effects.speed_forward_increase;
        mobility_def.speed_backward += effects.speed_backward_increase;
        for speed in &mut mobility_def.rotation_speed {
            *speed *= effects.rotation_speed_factor * own_weight / (own_weight + effects.weight);
        }
        for friction in &mut mobility_def.rolling_friction {
            *friction *= effects.rolling_friction_factor;
        }

        let aiming_def = &mut modifiers.aiming_def;
        aiming_def.turret_rotation_speed *= effects.turret_speed_factor;
        aiming_def.aiming_time *= effects.aiming_time_factor;
        aiming_def.added_dispersion_factor *= effects.added_dispersion_factor;

        modifiers.disperse(effects.dispersion_factor);
        modifiers.reload_factor *= effects.reload_factor;

    }

    /// What their vehicle's view range is multiplied by now.
    pub fn view_range_factor(&self) -> f32 {
        self.value_on(self.effects.still_view_range_factor.as_ref())
            .unwrap_or(self.effects.view_range_factor)
    }

    /// The camouflage that their vehicle has more now, from 0 to 1.
    pub fn camouflage_increase(&self) -> f32 {
        self.value_on(self.effects.still_camouflage_increase.as_ref())
            .unwrap_or(0.0)
            .max(self.effects.camouflage_increase)
    }

    /// What the length of a stun is multiplied by, the crew `stunned` already or not.
    pub fn stun_duration_factor(&self, stunned: bool) -> f32 {
        let repeated_factor = if stunned { self.effects.repeated_stun_duration_factor } else { 1.0 };
        self.effects.stun_duration_factor * repeated_factor
    }

    /// The value of this one working while their vehicle stands still, if there is one and it does now.
    fn value_on(&self, still_effect: Option<&StillEffect>) -> Option<f32> {
        still_effect
            .filter(|effect| self.on_ids.contains(&effect.device_id))
            .map(|effect| effect.value)
    }

    /// Those working while their vehicle stands still.
    fn still_effects(&self) -> impl Iterator<Item = &StillEffect> {
        self.effects.still_view_range_factor.iter()
            .chain(&self.effects.still_camouflage_increase)
    }

    /// Whether each of those working while their vehicle stands still does now, as its client is told it.
    fn statuses(&self) -> Vec<OptionalDeviceStatus> {
        self.still_effects()
            .map(|effect| OptionalDeviceStatus {
                deviceID: effect.device_id as u8,
                isOn: self.on_ids.contains(&effect.device_id).into(),
            })
            .collect()
    }

}

script_dict! {
    /// `VEHICLE_OPTIONAL_DEVICE_STATUS`: an optional device switched on or off.
    #[derive(Debug, Clone)]
    pub struct OptionalDeviceStatus {
        /// Its id.
        pub deviceID: u8,
        /// 1 once it is on, else 0.
        pub isOn: u8,
    }
}


#[cfg(test)]
mod tests {

    use crate::base::battle::physics::fixture::{chieftain_aiming, chieftain_mobility};

    use super::*;

    /// A stereoscope and a net work once their vehicle stood still for 3 s, until it moves, and the net gives no more than
    /// what hides it already.
    #[test]
    fn still_devices() {

        let mut devices = Devices::new(DeviceEffects {
            view_range_factor: 1.1,
            still_view_range_factor: Some(StillEffect { device_id: 69, delay: 3.0, value: 1.25 }),
            camouflage_increase: 0.03,
            still_camouflage_increase: Some(StillEffect { device_id: 74, delay: 3.0, value: 0.05 }),
            ..DeviceEffects::NONE
        });

        assert!(!devices.stand_still(true, 10.0) && !devices.stand_still(true, 12.9));
        assert_eq!((devices.view_range_factor(), devices.camouflage_increase()), (1.1, 0.03));
        assert!(devices.stand_still(true, 13.0) && !devices.stand_still(true, 20.0));
        assert_eq!((devices.view_range_factor(), devices.camouflage_increase()), (1.25, 0.05));
        assert!(devices.statuses().iter().all(|status| status.isOn == 1));

        assert!(devices.stand_still(false, 21.0) && !devices.stand_still(true, 22.0));
        assert_eq!((devices.view_range_factor(), devices.camouflage_increase()), (1.1, 0.03));
        assert_eq!(devices.statuses().iter().map(|status| (status.deviceID, status.isOn)).collect::<Vec<_>>(), [(69, 0), (74, 0)]);

    }

    /// A turbocharger adds to the top speeds and strengthens the engine, a rammer loads faster, and the weight of both slows
    /// the hull's turning. What the client knows by itself isn't in what it is told.
    #[test]
    fn modifies_its_vehicle() {

        let own = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        let devices = Devices::new(DeviceEffects {
            weight: own.mobility_def.weight,
            engine_power_factor: 1.075,
            speed_forward_increase: 4.0 / 3.6,
            reload_factor: 0.9,
            added_dispersion_factor: 0.8,
            ..DeviceEffects::NONE
        });
        let mut modified = own.clone();
        devices.modify(&mut modified);

        assert_eq!(modified.mobility_def.weight, own.mobility_def.weight * 2.0);
        assert_eq!(modified.mobility_def.engine_power, own.mobility_def.engine_power * 1.075);
        assert_eq!(modified.mobility_def.speed_forward, own.mobility_def.speed_forward + 4.0 / 3.6);
        assert_eq!(modified.mobility_def.rotation_speed[0], own.mobility_def.rotation_speed[0] / 2.0);
        assert_eq!((modified.reload_factor, modified.client_dispersion_factor), (0.9, 1.0));
        assert_eq!(modified.aiming_def.added_dispersion_factor, 0.8);
        assert_eq!(modified.aiming_def.dispersion_movement, own.aiming_def.dispersion_movement);

    }

    /// A crew stunned again is for a shorter time with a spall liner.
    #[test]
    fn repeated_stuns() {
        let devices = Devices::new(DeviceEffects {
            stun_duration_factor: 0.9,
            repeated_stun_duration_factor: 0.5,
            ..DeviceEffects::NONE
        });
        assert_eq!((devices.stun_duration_factor(false), devices.stun_duration_factor(true)), (0.9, 0.45));
    }

}
