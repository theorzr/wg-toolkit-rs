//! A magazine reloading while it holds its last shell, as the server runs it, see
//! [`GunExtraShotClip`]: once a shot leaves a single shell in it, or on demand, its whole
//! reload starts, and its gun still fires that last shell meanwhile, once its
//! magazine's interval is over; its reload then takes longer.
//!
//! ```text
//!   idle           its magazine fires as any other
//!   holding last   reloading whole, its last shell still fired on demand
//!   last fired     reloading whole, longer, its magazine empty
//! ```

use crate::game::item_defs::ExtraShotClipDef;

use super::gun::GunReload;


/// A magazine reloading while it holds its last shell, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunExtraShotClip {
    /// How much longer its reload takes once its last shell is fired.
    def: ExtraShotClipDef,
    /// Where it is.
    state: ExtraShotClipState,
    /// The magazine's interval after the shot before its last shell, while it holds it
    /// and the interval goes on: its last shell fires only once it is over.
    last_shell_wait: Option<GunReload>,
    /// Whether its state changed since its client was last told, see
    /// [`Self::take_changed`].
    changed: bool,
}

/// `ExtraShotClipStates` flags: where a magazine reloading while it holds its last
/// shell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExtraShotClipState {
    /// Not reloading so: `NONE`.
    Idle = 0,
    /// Reloading whole while holding its last shell: `EXTRA_FULL_RELOAD`.
    HoldingLast = 1,
    /// Reloading whole, longer, its last shell fired during it: `EXTRA_FULL_RELOAD`
    /// and `FULL_RELOAD_WITH_EXTRA_TIME`.
    LastFired = 3,
}

impl GunExtraShotClip {

    /// A magazine of this definition, idle.
    pub fn new(def: ExtraShotClipDef) -> Self {
        Self {
            def,
            state: ExtraShotClipState::Idle,
            last_shell_wait: None,
            changed: false,
        }
    }

    /// Its whole reload started holding its last shell, which fires once this interval
    /// going on is over, if any.
    pub fn hold_last(&mut self, last_shell_wait: Option<GunReload>) {
        self.state = ExtraShotClipState::HoldingLast;
        self.last_shell_wait = last_shell_wait;
        self.changed = true;
    }

    /// Whether it fires its last shell by game time `now`: holding it, its interval
    /// over.
    pub fn fires_last(&self, now: f64) -> bool {
        self.state == ExtraShotClipState::HoldingLast && self.last_shell_wait.is_none_or(|wait| wait.over(now))
    }

    /// Whether it holds its last shell during its whole reload.
    pub fn holds_last(&self) -> bool {
        self.state == ExtraShotClipState::HoldingLast
    }

    /// How much longer its reload takes once its last shell is fired, in seconds.
    pub fn extra_reload_time(&self) -> f32 {
        self.def.extra_reload_time
    }

    /// Its last shell fired during its whole reload.
    pub fn last_fired(&mut self) {
        self.state = ExtraShotClipState::LastFired;
        self.last_shell_wait = None;
        self.changed = true;
    }

    /// Whether its whole reload goes on, holding its last shell or not.
    pub fn reloading(&self) -> bool {
        self.state != ExtraShotClipState::Idle
    }

    /// Its whole reload over, or its magazine reloaded otherwise: idle.
    pub fn reset(&mut self) {
        if self.state != ExtraShotClipState::Idle {
            self.state = ExtraShotClipState::Idle;
            self.last_shell_wait = None;
            self.changed = true;
        }
    }

    /// Where it is.
    pub fn state(&self) -> ExtraShotClipState {
        self.state
    }

    /// Whether its state changed since last asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}
