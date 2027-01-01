//! What a vehicle did in a battle and what was done to it, as its client's counters,
//! ribbons and damage log show it: the damage it dealt to enemies, blocked and took,
//! the enemies it destroyed, and who destroyed it, see [`VehicleEfficiency`].

use wgtk::app::entity::{EntityId, EntityRef};
use wgtk::app::base::Ctx;
use wgtk::script_dict;

use crate::res::item_def::ShotDef;

use super::own_vehicle::OwnVehicle;
use super::vehicle::Vehicle;
use super::Battle;


/// `NONE_SHELL_TYPE`: the kind of shell, in the damage log, of a damage that isn't a shell's.
const NO_SHELL_KIND: u8 = 127;

/// Why a vehicle was damaged or destroyed, numbered as the clients know it, its
/// `ATTACK_REASON`'s index in `ATTACK_REASONS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackReason {
    /// A shell.
    Shot = 0,
    /// A fire that a shell started.
    Fire = 1,
    /// Drowning, under water too long.
    Drowning = 5,
    /// No reason: why a vehicle not destroyed was, and a damage's secondary reason,
    /// which shells don't have.
    None = 16,
}

/// What dealt a damage, as its client's damage log tells it.
#[derive(Debug, Clone, Copy)]
pub enum DamageCause<'a> {
    /// A shell, of this definition.
    Shell(&'a ShotDef),
    /// A fire that a shell started.
    Fire,
}

/// What a vehicle did or took, of a `BATTLE_EVENT`, numbered as the clients know it,
/// `BATTLE_EVENT_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BattleEventKind {
    /// A shell its armour blocked, `TANKING`.
    Blocked = 5,
    /// Its shell's damage to an enemy, or that of a fire it started.
    Damage = 7,
    /// An enemy it destroyed.
    Kill = 8,
    /// A shell's or a fire's damage it took.
    ReceivedDamage = 10,
}


/// What a vehicle did and took in a battle, see the module's documentation, and what its
/// client is yet to be shown of it, see [`Self::show`].
#[derive(Debug, Default)]
pub struct VehicleEfficiency {
    /// The damage it dealt to enemies, in health points.
    damage: u32,
    /// The damage of the shells its armour blocked, which hit it without damaging it, in
    /// health points.
    blocked: u32,
    /// Who destroyed it and why, once destroyed.
    death: Option<(EntityId, AttackReason)>,
    /// What it did and took since its client was last shown.
    events: Vec<BattleEvent>,
    /// Whether its totals changed since its client was last shown them.
    changed: bool,
}

impl VehicleEfficiency {

    /// It dealt this damage, `amount` after its spread, to an enemy, `target_id`: its
    /// client learns of it if `shown`, the damage counting all the same.
    pub fn dealt(&mut self, target_id: EntityId, amount: i64, cause: DamageCause, shown: bool) {
        if amount <= 0 {
            return;
        }
        self.damage += amount as u32;
        self.changed = true;
        if shown {
            self.events.push(battle_event(BattleEventKind::Damage, target_id, pack_damage(amount, cause)));
        }
    }

    /// It destroyed an enemy, `target_id`.
    pub fn killed(&mut self, target_id: EntityId) {
        self.events.push(battle_event(BattleEventKind::Kill, target_id, 0));
    }

    /// It took this damage, `amount` after its spread, from `attacker_id`.
    pub fn took(&mut self, attacker_id: EntityId, amount: i64, cause: DamageCause) {
        self.events.push(battle_event(BattleEventKind::ReceivedDamage, attacker_id, pack_damage(amount, cause)));
    }

    /// Its armour blocked a shell of `attacker`, of this damage.
    pub fn blocked(&mut self, attacker_id: EntityId, amount: i64, def: &ShotDef) {
        if amount <= 0 {
            return;
        }
        self.blocked += amount as u32;
        self.changed = true;
        self.events.push(battle_event(BattleEventKind::Blocked, attacker_id, pack_damage(amount, DamageCause::Shell(def))));
    }

    /// It was destroyed by `killer_id`, for a `reason`.
    pub fn destroyed(&mut self, killer_id: EntityId, reason: AttackReason) {
        self.death = Some((killer_id, reason));
        self.changed = true;
    }

    /// The client of its `vehicle`, if one drives it, is shown what it did and took since last
    /// time, in one `onBattleEvents`, then its totals if they changed, which set its
    /// counters: those the events add to, and those of the damage it wasn't shown.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        let events = std::mem::take(&mut self.events);
        let changed = std::mem::take(&mut self.changed);
        if !ctx.is_component_shown::<OwnVehicle>(vehicle) {
            return;
        }

        if !events.is_empty() {
            ctx.call(vehicle, OwnVehicle::ON_BATTLE_EVENTS, (events,));
        }
        if changed {
            ctx.set(vehicle, OwnVehicle::BATTLE_EVENTS_SUMMARY, self.summary());
        }

    }

    /// Its totals, as its client's counters show them, and who destroyed it: no assist,
    /// nor extended reason.
    fn summary(&self) -> BattleEventsSummary {
        let (killer_id, reason) = self.death.unwrap_or((EntityId(0), AttackReason::None));
        BattleEventsSummary {
            damage: self.damage,
            trackAssist: 0,
            radioAssist: 0,
            stunAssist: 0,
            smokeAssist: 0,
            inspireAssist: 0,
            tankings: self.blocked,
            lastKillerID: killer_id,
            lastDeathReasonID: reason as u8,
            attackReasonExtID: -1,
        }
    }

}

/// A `BATTLE_EVENT` of a `kind`, with the other vehicle, and the details its kind packs,
/// once.
fn battle_event(kind: BattleEventKind, target_id: EntityId, details: u64) -> BattleEvent {
    BattleEvent { eventType: kind as u8, targetID: target_id, details, count: 1 }
}

/// A damage, `amount`, as `BATTLE_EVENT_TYPE.packDamage` packs it: by a shot, its shell of
/// its kind in the damage log, or by a fire, of none, no secondary reason, no extended one.
fn pack_damage(amount: i64, cause: DamageCause) -> u64 {

    let amount = amount.clamp(0, 0xFFFF) as u64;
    let extended = -1i8 as u8 as u64;
    let (reason, shell_kind) = match cause {
        DamageCause::Shell(def) => (AttackReason::Shot, def.log_kind()),
        DamageCause::Fire => (AttackReason::Fire, NO_SHELL_KIND),
    };

    amount << 25 |
        (reason as u64) << 17 |
        u64::from(shell_kind & 0x7F) << 9 |
        AttackReason::None as u64 |
        extended << 43

}

script_dict! {
    /// `BATTLE_EVENT`: what its own vehicle did to another vehicle, or took from it, for
    /// its client's ribbons and damage log: a `BATTLE_EVENT_TYPE`, the other vehicle,
    /// what the type packs in its details, a damage as `BATTLE_EVENT_TYPE.packDamage`
    /// does, and how many.
    #[derive(Debug, Clone)]
    pub struct BattleEvent {
        /// Its `BATTLE_EVENT_TYPE`.
        pub eventType: u8,
        /// The other vehicle.
        pub targetID: EntityId,
        /// What its type packs in it.
        pub details: u64,
        /// How many of it.
        pub count: u16,
    }
}

script_dict! {
    /// `BATTLE_EVENTS_SUMMARY`: the totals of its own vehicle, in health points, which its
    /// client's counters show, and who destroyed it and why, an `ATTACK_REASONS` index,
    /// which its postmortem panel tells.
    #[derive(Debug, Clone)]
    pub struct BattleEventsSummary {
        /// The damage it dealt.
        pub damage: u32,
        /// The damage others dealt to those it tracked.
        pub trackAssist: u32,
        /// The damage others dealt to those it spotted.
        pub radioAssist: u32,
        /// The damage others dealt to those it stunned.
        pub stunAssist: u32,
        /// The damage others dealt with its smoke.
        pub smokeAssist: u32,
        /// The damage others dealt inspired by it.
        pub inspireAssist: u32,
        /// The damage its armour blocked.
        pub tankings: u32,
        /// Who destroyed it, 0 for none.
        pub lastKillerID: EntityId,
        /// Why it was destroyed, an `ATTACK_REASONS` index.
        pub lastDeathReasonID: u8,
        /// Why it was destroyed, in more detail, -1 for none.
        pub attackReasonExtID: i8,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    use crate::base::battle::ballistics::fixture::shot;
    use crate::res::item_def::ShellKind;

    /// Packs as the client's `BATTLE_EVENT_TYPE.packDamage(350, 0, shellTypeID=1)`, and `packDamage(77, 1)` for a fire.
    #[test]
    fn packs_damage_as_the_client() {
        let def = shot(ShellKind::ArmorPiercing, 100.0, 200.0);
        assert_eq!(pack_damage(350, DamageCause::Shell(&def)), (350 << 25) | (1 << 9) | 16 | (255 << 43));
        assert_eq!(pack_damage(77, DamageCause::Fire), (77 << 25) | (1 << 17) | (127 << 9) | 16 | (255 << 43));
    }

}
