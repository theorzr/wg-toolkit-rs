//! A vehicle's laser target designator, see [`TargetDesignator`].
//!
//! ```text
//! state      ends at                                          then
//! (none)     the battle fighting                              Cooldown, its deploy time
//! Cooldown   its deploy or cooldown time over                 Ready
//! Ready      its client switches it on                        Active
//! Active     its vehicle fires                                Cooldown, its cooldown time
//! ```
//!
//! The shot fired while it is active marks the enemy it hits, see the battle's `hit`:
//! one its team spots then is marked and kept spotted, and takes more damage from shells,
//! see [`TargetDesignatorMark`]; a hidden one is shown to its team where it was hit, see
//! the `team_info` module.

use wgtk::app::entity::EntityId;

use crate::game::item_defs::TargetDesignatorDef;
use crate::game::schema;


/// Where a vehicle's laser target designator is, numbered as the clients know them,
/// `TARGET_DESIGNATOR_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetDesignatorState {
    /// Ready to be switched on.
    Ready = 0,
    /// Switched on: its vehicle's next shot marks the enemy it hits.
    Active = 1,
    /// Deploying as the battle starts, or cooling down after its shot.
    Cooldown = 2,
}

/// A vehicle's laser target designator, see the module's documentation.
#[derive(Debug, Clone)]
pub struct TargetDesignator {
    /// What it is.
    pub def: TargetDesignatorDef,
    /// Where it is, none before the battle fights.
    state: Option<TargetDesignatorState>,
    /// The game time its state started at.
    since: f64,
    /// The game time its state ends at, if it does.
    until: Option<f64>,
}

/// A vehicle's mark by a laser target designator's shot, which hit it spotted: its
/// enemies keep spotting it, and it takes more damage from shells, until it ends.
#[derive(Debug, Clone, Copy)]
pub struct TargetDesignatorMark {
    /// The vehicle whose shot marked it.
    pub creator: EntityId,
    /// The game time it was marked at.
    pub since: f64,
    /// The game time its mark ends at.
    pub until: f64,
    /// What the damage of the shells it takes is multiplied by meanwhile.
    pub damage_income_factor: f32,
}

impl TargetDesignator {

    /// A designator of this definition, not deployed before the battle fights.
    pub fn new(def: TargetDesignatorDef) -> Self {
        Self {
            def,
            state: None,
            since: 0.0,
            until: None,
        }
    }

    /// Step it at game time `now`, while the battle is `fighting` or not: it deploys as
    /// it starts, then is ready once cooled down. Whether it changed state.
    pub fn step(&mut self, now: f64, fighting: bool) -> bool {

        if self.state.is_none() {
            if !fighting {
                return false;
            }
            self.enter(TargetDesignatorState::Cooldown, now, Some(f64::from(self.def.deploy_time)));
            return true;
        }

        let Some(until) = self.until.filter(|&until| now >= until) else {
            return false;
        };

        // Only a cooldown ends on its own: ready as it ends, however late the step.
        self.enter(TargetDesignatorState::Ready, until, None);
        true

    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends.
    fn enter(&mut self, state: TargetDesignatorState, now: f64, time: Option<f64>) {
        self.state = Some(state);
        self.since = now;
        self.until = time.map(|time| now + time);
    }

    /// Switch it on at game time `now`, if it is ready: its vehicle's next shot marks.
    /// Whether it did.
    pub fn switch_on(&mut self, now: f64) -> bool {

        if self.state != Some(TargetDesignatorState::Ready) {
            return false;
        }

        self.enter(TargetDesignatorState::Active, now, None);
        true

    }

    /// Its vehicle fired at game time `now`: if it was on, the shot marks, and it cools
    /// down. Whether the shot marks.
    pub fn fired(&mut self, now: f64) -> bool {

        if self.state != Some(TargetDesignatorState::Active) {
            return false;
        }

        self.enter(TargetDesignatorState::Cooldown, now, Some(f64::from(self.def.cooldown_time)));
        true

    }

    /// Where it is as the clients see it, none before the battle fights: its state, and
    /// the game times it started and ends at.
    pub fn ability_state(&self) -> Option<schema::TargetDesignatorState> {
        let state = self.state?;
        Some(schema::TargetDesignatorState {
            state: state as u8,
            startTime: self.since as f32,
            endTime: self.until.unwrap_or(0.0) as f32,
        })
    }

    /// The mark its shot leaves at game time `now` on an enemy spotted as it hits, by
    /// its vehicle `creator`, see [`TargetDesignatorMark`].
    pub fn spotted_mark(&self, creator: EntityId, now: f64) -> TargetDesignatorMark {
        TargetDesignatorMark {
            creator,
            since: now,
            until: now + f64::from(self.def.spotted_mark_time),
            damage_income_factor: self.def.damage_income_factor,
        }
    }

}

impl TargetDesignatorMark {

    /// Its mark as the clients see it.
    pub fn spotted_marker(&self) -> schema::TargetDesignatorSpottedMarker {
        schema::TargetDesignatorSpottedMarker {
            creatorID: self.creator,
            startTime: self.since as f32,
            endTime: self.until as f32,
        }
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A Borkenkäfer's designator.
    fn designator() -> TargetDesignator {
        TargetDesignator::new(TargetDesignatorDef {
            deploy_time: 60.0,
            cooldown_time: 25.0,
            spotted_mark_time: 10.0,
            unspotted_mark_time: 7.0,
            damage_income_factor: 1.1,
        })
    }

    #[test]
    fn it_deploys_marks_its_next_shot_and_cools_down() {

        let mut designator = designator();
        assert!(!designator.step(1.0, false));
        assert!(designator.ability_state().is_none());
        assert!(designator.step(10.0, true));
        assert_eq!(designator.ability_state().unwrap().endTime, 70.0);
        assert!(!designator.switch_on(20.0));
        assert!(!designator.fired(21.0));

        assert!(designator.step(70.5, true));
        assert_eq!(designator.ability_state().unwrap().state, TargetDesignatorState::Ready as u8);
        assert!(designator.switch_on(80.0));
        assert!(!designator.step(200.0, true));
        assert!(designator.fired(200.0));
        assert!(!designator.fired(201.0));
        assert_eq!(designator.ability_state().unwrap().endTime, 225.0);

    }

}
