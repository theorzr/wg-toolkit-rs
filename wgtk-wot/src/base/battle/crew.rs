//! A vehicle's crew in a battle, see [`VehicleCrew`].

use crate::res::crew::{CrewMemberDef, CrewRole};
use crate::res::module::VehicleModuleKind;

use super::ballistics::impact::ModuleHit;
use super::modifier::VehicleModifiers;


/// The level of a crew member fully trained, `MAX_SKILL_LEVEL`, which our crews all fight as.
const TRAINED_LEVEL: f32 = 100.0;

/// The share of its commander's level that the rest of a crew has more, from `COMMANDER_ADDITION_RATIO`.
const COMMANDER_ADDITION: f32 = 0.1;

/// What a crew does of its vehicle's own at no level, then what a whole training adds to it, as `VehicleDescrCrew` has them.
const CREW_EFFICIENCY: [f32; 2] = [0.57, 0.43];

/// The crew of a vehicle, which shells injure, each member by chance. One injured does nothing until a first aid kit heals
/// it, and is never worse: it is back after the battle. With nobody left, its vehicle is destroyed.
///
/// ```text
///   injured          its vehicle
///   commander        sees less far, all the others are a little worse, and its sixth sense is lost
///   gunner           aims slower, disperses more, and turns its turret and its gun slower
///   driver           turns slower, and the ground holds it back more
///   loader           reloads slower
///   radio operator   has a radio that reaches less far
/// ```
///
/// Several members of a role share it, and one may have several.
#[derive(Debug)]
pub struct VehicleCrew {
    /// Its members, in crew order.
    members: Vec<CrewMember>,
    /// What their chance to be injured is multiplied by.
    hit_chance_factor: f32,
    /// The levels that each has more.
    level_increase: f32,
}

/// A member of a [`VehicleCrew`].
#[derive(Debug)]
struct CrewMember {
    /// Which one it is, and what it does.
    def: CrewMemberDef,
    /// Whether it is injured.
    injured: bool,
}

impl VehicleCrew {

    /// One of these members, unhurt.
    pub fn new(member_defs: &[CrewMemberDef]) -> Self {
        Self {
            members: member_defs.iter()
                .map(|def| CrewMember { def: def.clone(), injured: false })
                .collect(),
            hit_chance_factor: 1.0,
            level_increase: 0.0,
        }
    }

    /// They are injured this many times as often.
    pub fn with_hit_chance(mut self, factor: f32) -> Self {
        self.hit_chance_factor = factor;
        self
    }

    /// Each has this many levels more.
    pub fn with_level_increase(mut self, level_increase: f32) -> Self {
        self.level_increase = level_increase;
        self
    }

    /// The chance of a shell that met one of them to injure it, from 0 to 1: none if its vehicle has no such member.
    pub fn hit_chance(&self, module_hit: &ModuleHit) -> Option<f32> {
        let def = &self.members.iter().find(|member| member.def.kind == module_hit.kind)?.def;
        let chance = if module_hit.by_explosion { def.explosion_hit_chance } else { def.hit_chance };
        Some(chance * self.hit_chance_factor)
    }

    /// This one is injured, unless it is the last one unhurt and is to be spared. Whether it was unhurt.
    pub fn injure(&mut self, kind: VehicleModuleKind, spares_last: bool) -> bool {

        let unhurt_count = self.members.iter().filter(|member| !member.injured).count();
        if spares_last && unhurt_count <= 1 {
            return false;
        }

        let unhurt = self.members.iter_mut().find(|member| member.def.kind == kind && !member.injured);
        match unhurt {
            Some(member) => {
                member.injured = true;
                true
            }
            None => {
                false
            }
        }

    }

    /// Heal one of those injured: which one, none if they are all unhurt.
    pub fn heal_next(&mut self) -> Option<VehicleModuleKind> {
        let member = self.members.iter_mut().find(|member| member.injured)?;
        member.injured = false;
        Some(member.def.kind)
    }

    /// Whether this one is injured, none if it isn't one of them.
    pub fn is_injured(&self, kind: VehicleModuleKind) -> Option<bool> {
        self.members.iter()
            .find(|member| member.def.kind == kind)
            .map(|member| member.injured)
    }

    /// Whether one of them at least is unhurt, without whom their vehicle is destroyed.
    pub fn is_active(&self) -> bool {
        self.members.is_empty() || self.members.iter().any(|member| !member.injured)
    }

    /// Whether the commander is unhurt.
    pub fn has_commander(&self) -> bool {
        self.members.iter().any(|member| member.is_commander() && !member.injured)
    }

    /// Their vehicle moves, aims and reloads as they are able to.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        let driver_factor = self.role_factor(CrewRole::Driver);
        for speed in &mut modifiers.mobility_def.rotation_speed {
            *speed *= driver_factor;
        }
        for friction in &mut modifiers.mobility_def.rolling_friction {
            *friction /= driver_factor;
        }

        let gunner_factor = self.role_factor(CrewRole::Gunner);
        modifiers.aiming_def.turret_rotation_speed *= gunner_factor;
        modifiers.aiming_def.gun_rotation_speed *= gunner_factor;
        modifiers.aiming_def.aiming_time /= gunner_factor;
        modifiers.disperse(1.0 / gunner_factor);

        modifiers.reload_factor /= self.role_factor(CrewRole::Loader);

    }

    /// What their vehicle's view range is multiplied by.
    pub fn view_range_factor(&self) -> f32 {
        self.role_factor(CrewRole::Commander)
    }

    /// What their vehicle's radio's range is multiplied by.
    pub fn radio_range_factor(&self) -> f32 {
        self.role_factor(CrewRole::Radioman)
    }

    /// How well this role is done, against the same crew unhurt, with no level more, 1 if none of them has it.
    fn role_factor(&self, role: CrewRole) -> f32 {

        let with_role = self.members.iter().filter(|member| member.def.roles.contains(&role));
        let count = with_role.clone().count() as f32;
        if count == 0.0 {
            return 1.0;
        }

        let own_level = with_role.clone()
            .map(|member| member.level(TRAINED_LEVEL, true))
            .sum::<f32>() / count;

        let level = with_role
            .filter(|member| !member.injured)
            .map(|member| member.level(TRAINED_LEVEL + self.level_increase, self.has_commander()))
            .sum::<f32>() / count;

        crew_efficiency(level) / crew_efficiency(own_level)

    }

}

impl CrewMember {

    /// Whether it is the commander.
    fn is_commander(&self) -> bool {
        self.def.roles.contains(&CrewRole::Commander)
    }

    /// The level it does its roles at, from its own, `has_commander` to make it better: it has nobody to, being the commander.
    fn level(&self, own_level: f32, has_commander: bool) -> f32 {
        if has_commander && !self.is_commander() { own_level * (1.0 + COMMANDER_ADDITION) } else { own_level }
    }

}

/// What a crew of this level does of its vehicle's own, 1 once fully trained.
fn crew_efficiency(level: f32) -> f32 {
    let [untrained, training] = CREW_EFFICIENCY;
    untrained + training * level / TRAINED_LEVEL
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::base::battle::physics::fixture::{chieftain_aiming, chieftain_mobility};

    use super::*;

    /// A crew of these members, with these roles.
    fn crew(members: &[(VehicleModuleKind, &[CrewRole])]) -> VehicleCrew {
        VehicleCrew::new(&members.iter()
            .map(|&(kind, roles)| CrewMemberDef {
                kind,
                roles: roles.to_vec(),
                hit_chance: 0.33,
                explosion_hit_chance: 0.15,
            })
            .collect::<Vec<_>>())
    }

    /// The Chieftain's crew, its loader using the radio.
    fn chieftain_crew() -> VehicleCrew {
        crew(&[
            (VehicleModuleKind::Commander, &[CrewRole::Commander]),
            (VehicleModuleKind::Gunner1, &[CrewRole::Gunner]),
            (VehicleModuleKind::Driver, &[CrewRole::Driver]),
            (VehicleModuleKind::Loader1, &[CrewRole::Loader, CrewRole::Radioman]),
        ])
    }

    /// How well this crew sees, drives, aims and loads.
    fn factors(crew: &VehicleCrew) -> [f32; 4] {
        [CrewRole::Commander, CrewRole::Driver, CrewRole::Gunner, CrewRole::Loader].map(|role| crew.role_factor(role))
    }

    #[track_caller]
    fn assert_factors(crew: &VehicleCrew, expected: [f32; 4]) {
        let factors = factors(crew);
        assert!(factors.iter().zip(expected).all(|(factor, expected)| (factor - expected).abs() < 1e-4), "{factors:?}, not {expected:?}");
    }

    /// Each injured is missed in its role, the commander by all, until healed.
    #[test]
    fn injured_then_healed() {

        let mut crew = chieftain_crew();
        assert_factors(&crew, [1.0; 4]);

        assert!(crew.injure(VehicleModuleKind::Gunner1, false) && !crew.injure(VehicleModuleKind::Gunner1, false));
        assert!(!crew.injure(VehicleModuleKind::Loader2, false));
        assert_factors(&crew, [1.0, 1.0, 0.57 / 1.043, 1.0]);

        assert!(crew.injure(VehicleModuleKind::Commander, false));
        assert!(!crew.has_commander());
        assert_factors(&crew, [0.57, 1.0 / 1.043, 0.57 / 1.043, 1.0 / 1.043]);

        assert_eq!(crew.heal_next(), Some(VehicleModuleKind::Commander));
        assert_eq!(crew.heal_next(), Some(VehicleModuleKind::Gunner1));
        assert_eq!(crew.heal_next(), None);
        assert_factors(&crew, [1.0; 4]);

    }

    /// Two loaders are half missed by one, and a commander who aims is missed for both.
    #[test]
    fn shared_roles() {

        let mut crew = crew(&[
            (VehicleModuleKind::Commander, &[CrewRole::Commander, CrewRole::Gunner]),
            (VehicleModuleKind::Driver, &[CrewRole::Driver]),
            (VehicleModuleKind::Loader1, &[CrewRole::Loader]),
            (VehicleModuleKind::Loader2, &[CrewRole::Loader]),
        ]);

        crew.injure(VehicleModuleKind::Loader2, false);
        assert_factors(&crew, [1.0, 1.0, 1.0, (0.57 + 0.43 * 0.55) / 1.043]);
        crew.injure(VehicleModuleKind::Commander, false);
        assert_factors(&crew, [0.57, 1.0 / 1.043, 0.57, (0.57 + 0.43 * 0.5) / 1.043]);

    }

    /// A vehicle has its crew as long as one is unhurt, who is spared if it is to be.
    #[test]
    fn last_one() {

        let mut crew = chieftain_crew();
        for kind in [VehicleModuleKind::Commander, VehicleModuleKind::Driver, VehicleModuleKind::Loader1] {
            assert!(crew.injure(kind, true));
        }

        assert!(!crew.injure(VehicleModuleKind::Gunner1, true) && crew.is_active());
        assert!(crew.injure(VehicleModuleKind::Gunner1, false) && !crew.is_active());

    }

    /// Shells and explosions have their own chances to injure one, less with a large first aid kit.
    #[test]
    fn hit_chances() {
        let crew = chieftain_crew().with_hit_chance(0.5);
        for (kind, by_explosion, chance) in [
            (VehicleModuleKind::Driver, false, Some(0.165)),
            (VehicleModuleKind::Driver, true, Some(0.075)),
            (VehicleModuleKind::Radioman1, false, None),
        ] {
            let module_hit = ModuleHit { kind, damage: 1.0, point: Vec3::ZERO, by_explosion };
            assert_eq!(crew.hit_chance(&module_hit), chance);
        }
    }

    /// Ten levels more make all that the crew does about 4.5 % better, and its commander's view 4.3 %.
    #[test]
    fn level_increase() {

        let own = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        let crew = chieftain_crew().with_level_increase(10.0);
        let mut modified = own.clone();
        crew.modify(&mut modified);

        let crew_factor = 1.0903 / 1.043;
        for (factor, expected) in [
            (modified.mobility_def.rotation_speed[0] / own.mobility_def.rotation_speed[0], crew_factor),
            (modified.mobility_def.rolling_friction[1] / own.mobility_def.rolling_friction[1], 1.0 / crew_factor),
            (modified.aiming_def.turret_rotation_speed / own.aiming_def.turret_rotation_speed, crew_factor),
            (modified.aiming_def.gun_rotation_speed / own.aiming_def.gun_rotation_speed, crew_factor),
            (modified.aiming_def.aiming_time / own.aiming_def.aiming_time, 1.0 / crew_factor),
            (modified.aiming_def.dispersion_angle / own.aiming_def.dispersion_angle, 1.0 / crew_factor),
            (modified.client_dispersion_factor, 1.0 / crew_factor),
            (modified.reload_factor, 1.0 / crew_factor),
            (crew.view_range_factor(), 1.043),
        ] {
            assert!((factor - expected).abs() < 1e-4, "{factor} instead of {expected}");
        }

    }

}
