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

/// How long after a fire last damaged its vehicle its whole damage is reported, in seconds: longer than it takes to damage
/// it again. As in the game's replays.
const FIRE_REPORT_DELAY: f64 = 1.0;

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
enum DamageCause<'a> {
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
    /// The damage of the fires it started or burns of, not reported yet.
    fire_reports: Vec<FireReport>,
    /// Whether its totals changed since its client was last shown them.
    changed: bool,
}

/// The damage of a fire, which its client is told of once for the whole of it, see [`VehicleEfficiency::report_fires`].
#[derive(Debug)]
struct FireReport {
    /// Whether it dealt it or took it.
    kind: BattleEventKind,
    /// The other vehicle: the one that burns, or the one that started the fire.
    other_id: EntityId,
    /// The damage until now, in health points.
    amount: i64,
    /// How many times it damaged its vehicle until now.
    ticks: u16,
    /// The game time it last did at.
    last_tick_time: f64,
}

impl VehicleEfficiency {

    /// A shell, of this definition, dealt this damage, `amount` after its spread, to an enemy, `target_id`: its
    /// client learns of it if `shown`, the damage counting all the same.
    pub fn dealt(&mut self, target_id: EntityId, amount: i64, def: &ShotDef, shown: bool) {
        if amount <= 0 {
            return;
        }
        self.damage += amount as u32;
        self.changed = true;
        if shown {
            let details = pack_damage(amount, DamageCause::Shell(def));
            self.events.push(battle_event(BattleEventKind::Damage, target_id, details, 1));
        }
    }

    /// A fire it started dealt this damage to an enemy, `target_id`, at game time `now`: its client learns of it if `shown`,
    /// with the rest of the fire, the damage counting all the same.
    pub fn dealt_by_fire(&mut self, target_id: EntityId, amount: i64, shown: bool, now: f64) {
        if shown {
            self.add_fire_damage(BattleEventKind::Damage, target_id, amount, now);
        } else {
            self.damage += amount as u32;
            self.changed = true;
        }
    }

    /// It destroyed an enemy, `target_id`.
    pub fn killed(&mut self, target_id: EntityId) {
        self.events.push(battle_event(BattleEventKind::Kill, target_id, 0, 1));
    }

    /// It took this damage, `amount` after its spread, from a shell of `attacker_id`, of this definition.
    pub fn took(&mut self, attacker_id: EntityId, amount: i64, def: &ShotDef) {
        let details = pack_damage(amount, DamageCause::Shell(def));
        self.events.push(battle_event(BattleEventKind::ReceivedDamage, attacker_id, details, 1));
    }

    /// It took this damage from a fire that `attacker_id` started, at game time `now`: its client learns of it with the rest
    /// of the fire.
    pub fn took_from_fire(&mut self, attacker_id: EntityId, amount: i64, now: f64) {
        self.add_fire_damage(BattleEventKind::ReceivedDamage, attacker_id, amount, now);
    }

    /// Add this damage of a fire, at game time `now`, to what is to be reported of it.
    fn add_fire_damage(&mut self, kind: BattleEventKind, other_id: EntityId, amount: i64, now: f64) {

        let report = self.fire_reports.iter_mut()
            .find(|report| report.kind == kind && report.other_id == other_id);

        if let Some(report) = report {
            report.amount += amount;
            report.ticks += 1;
            report.last_tick_time = now;
        } else {
            self.fire_reports.push(FireReport {
                kind,
                other_id,
                amount,
                ticks: 1,
                last_tick_time: now,
            });
        }

    }

    /// Its armour blocked a shell of `attacker`, of this damage.
    pub fn blocked(&mut self, attacker_id: EntityId, amount: i64, def: &ShotDef) {
        if amount <= 0 {
            return;
        }
        self.blocked += amount as u32;
        self.changed = true;
        let details = pack_damage(amount, DamageCause::Shell(def));
        self.events.push(battle_event(BattleEventKind::Blocked, attacker_id, details, 1));
    }

    /// It was destroyed by `killer_id`, for a `reason`.
    pub fn destroyed(&mut self, killer_id: EntityId, reason: AttackReason) {
        self.death = Some((killer_id, reason));
        self.changed = true;
    }

    /// The client of its `vehicle`, if one drives it, is shown at game time `now` what it did and took since last
    /// time, a fire once it is over, in one `onBattleEvents`, then its totals if they changed, which set its
    /// counters: those the events add to, and those of the damage it wasn't shown.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        self.report_fires(now);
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

    /// The fires over by game time `now`, which didn't damage their vehicle for [`FIRE_REPORT_DELAY`], are reported, each as a
    /// single event of all its damage. What it dealt by them only counts then, as the clients add it to their counters
    /// themselves.
    fn report_fires(&mut self, now: f64) {
        for report in self.fire_reports.extract_if(.., |report| now >= report.last_tick_time + FIRE_REPORT_DELAY) {
            if report.kind == BattleEventKind::Damage {
                self.damage += report.amount as u32;
                self.changed = true;
            }
            let details = pack_damage(report.amount, DamageCause::Fire);
            self.events.push(battle_event(report.kind, report.other_id, details, report.ticks));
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
/// for `count` of it.
fn battle_event(kind: BattleEventKind, target_id: EntityId, details: u64, count: u16) -> BattleEvent {
    BattleEvent {
        eventType: kind as u8,
        targetID: target_id,
        details,
        count,
    }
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

    /// A fire is reported once, a second after its last damage, as in the replays of the 2.4 game: 66 then 63 as 129, twice.
    /// The damage to an enemy out of sight counts with no report.
    #[test]
    fn reports_a_fire_once() {

        let mut efficiency = VehicleEfficiency::default();
        efficiency.dealt_by_fire(EntityId(1), 66, true, 100.5);
        efficiency.took_from_fire(EntityId(2), 40, 100.5);
        efficiency.dealt_by_fire(EntityId(3), 10, false, 100.5);
        efficiency.report_fires(100.9);
        efficiency.dealt_by_fire(EntityId(1), 63, true, 101.0);
        assert!(efficiency.events.is_empty() && efficiency.damage == 10);

        efficiency.report_fires(101.9);
        efficiency.report_fires(102.0);
        efficiency.report_fires(103.0);
        let events = efficiency.events.iter()
            .map(|event| (event.eventType, event.targetID, event.details >> 25 & 0xFFFF, event.count))
            .collect::<Vec<_>>();
        assert_eq!(events, [(10, EntityId(2), 40, 1), (7, EntityId(1), 129, 2)]);
        assert_eq!(efficiency.damage, 139);

    }

}
