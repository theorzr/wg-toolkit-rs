//! What a vehicle did in a battle and what was done to it, as its client's counters,
//! ribbons and damage log show it: the damage it dealt to enemies, blocked and took,
//! the enemies it destroyed, and who destroyed it, see [`VehicleEfficiency`].

use std::io;

use wgtk::app::entity::{ComponentKey, EntityId};
use wgtk::app::base;

use crate::game::item_defs::ShotDef;
use crate::game::schema;


/// Why a vehicle was damaged or destroyed, numbered as the clients know it, its
/// `ATTACK_REASON`'s index in `ATTACK_REASONS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackReason {
    /// A shell.
    Shot = 0,
    /// Drowning, under water too long.
    Drowning = 5,
    /// No reason: why a vehicle not destroyed was, and a damage's secondary reason,
    /// which shells don't have.
    None = 16,
}

/// What a vehicle did or took, of a `BATTLE_EVENT`, numbered as the clients know it,
/// `BATTLE_EVENT_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BattleEventKind {
    /// A shell its armour blocked, `TANKING`.
    Blocked = 5,
    /// Its shell's damage to an enemy.
    Damage = 7,
    /// An enemy it destroyed.
    Kill = 8,
    /// A shell's damage it took.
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
    events: Vec<schema::BattleEvent>,
    /// Whether its totals changed since its client was last shown them.
    changed: bool,
}

impl VehicleEfficiency {

    /// It dealt a shell's damage, `amount` after its spread, to an enemy, `target`: its
    /// client learns of the hit if `shown`, the damage counting all the same.
    pub fn dealt(&mut self, target: EntityId, amount: i64, def: &ShotDef, shown: bool) {
        if amount <= 0 {
            return;
        }
        self.damage += amount as u32;
        self.changed = true;
        if shown {
            self.events.push(battle_event(BattleEventKind::Damage, target, pack_damage(amount, def)));
        }
    }

    /// It destroyed an enemy, `target`.
    pub fn killed(&mut self, target: EntityId) {
        self.events.push(battle_event(BattleEventKind::Kill, target, 0));
    }

    /// It took a shell's damage, `amount` after its spread, from `attacker`.
    pub fn took(&mut self, attacker: EntityId, amount: i64, def: &ShotDef) {
        self.events.push(battle_event(BattleEventKind::ReceivedDamage, attacker, pack_damage(amount, def)));
    }

    /// Its armour blocked a shell of `attacker`, of this damage.
    pub fn blocked(&mut self, attacker: EntityId, amount: i64, def: &ShotDef) {
        if amount <= 0 {
            return;
        }
        self.blocked += amount as u32;
        self.changed = true;
        self.events.push(battle_event(BattleEventKind::Blocked, attacker, pack_damage(amount, def)));
    }

    /// It was destroyed by `killer`, for a `reason`.
    pub fn destroyed(&mut self, killer: EntityId, reason: AttackReason) {
        self.death = Some((killer, reason));
        self.changed = true;
    }

    /// Its client, if it has `own_vehicle`, is shown what it did and took since last
    /// time, in one `onBattleEvents`, then its totals if they changed, which set its
    /// counters: those the events add to, and those of the damage it wasn't shown.
    pub fn show(&mut self, app: &mut base::App, own_vehicle: Option<ComponentKey<schema::OwnVehicle>>) -> io::Result<()> {

        let events = std::mem::take(&mut self.events);
        let changed = std::mem::take(&mut self.changed);
        let Some(own_vehicle) = own_vehicle else { return Ok(()) };

        let mut own_vehicle = app.component(own_vehicle)?;
        if !events.is_empty() {
            own_vehicle.onBattleEvents(events)?;
        }
        if changed {
            own_vehicle.set_battleEventsSummary(self.summary())?;
        }
        Ok(())

    }

    /// Its totals, as its client's counters show them, and who destroyed it: no assist,
    /// nor extended reason.
    fn summary(&self) -> schema::BattleEventsSummary {
        let (killer, reason) = self.death.unwrap_or((EntityId(0), AttackReason::None));
        schema::BattleEventsSummary {
            damage: self.damage,
            trackAssist: 0,
            radioAssist: 0,
            stunAssist: 0,
            smokeAssist: 0,
            inspireAssist: 0,
            tankings: self.blocked,
            lastKillerID: killer,
            lastDeathReasonID: reason as u8,
            attackReasonExtID: -1,
        }
    }

}

/// A `BATTLE_EVENT` of a `kind`, with the other vehicle, and the details its kind packs,
/// once.
fn battle_event(kind: BattleEventKind, target: EntityId, details: u64) -> schema::BattleEvent {
    schema::BattleEvent { eventType: kind as u8, targetID: target, details, count: 1 }
}

/// A shell's damage, `amount`, as `BATTLE_EVENT_TYPE.packDamage` packs it: by a shot,
/// its shell of its kind in the damage log, no secondary reason, no extended one.
fn pack_damage(amount: i64, def: &ShotDef) -> u64 {
    let amount = amount.clamp(0, 0xFFFF) as u64;
    let reason = AttackReason::Shot as u64;
    let extended = -1i8 as u8 as u64;
    amount << 25 |
        reason << 17 |
        u64::from(def.log_kind() & 0x7F) << 9 |
        AttackReason::None as u64 |
        extended << 43
}


#[cfg(test)]
mod tests {

    use super::*;

    use crate::base::ballistics::fixtures::shot;
    use crate::game::item_defs::ShellKind;

    /// Packs as the client's `BATTLE_EVENT_TYPE.packDamage(350, 0, shellTypeID=1)`.
    #[test]
    fn packs_damage_as_the_client() {
        let def = shot(ShellKind::ArmorPiercing, 100.0, 200.0);
        assert_eq!(pack_damage(350, &def), (350 << 25) | (1 << 9) | 16 | (255 << 43));
    }

}
