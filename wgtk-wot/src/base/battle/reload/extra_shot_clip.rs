//! A magazine reloading while it holds its last shell, as the server runs it, see
//! [`GunExtraShotClip`]: once a shot leaves a single shell in it, or on demand, its whole
//! reload starts, and its gun still fires that last shell meanwhile, at once, as its
//! client allows; its reload then takes longer.
//!
//! ```text
//!   idle           its magazine fires as any other
//!   holding last   reloading whole, its last shell still fired on demand
//!   last fired     reloading whole, longer, its magazine empty
//! ```

use tracing::info;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};

use crate::res::item_def::ExtraShotClipDef;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


/// A magazine reloading while it holds its last shell, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/extraShotClip`: its own client fires that
/// shell during the reload, and takes the reload's time from it.
#[derive(Debug, Clone)]
pub struct GunExtraShotClip {
    /// How much longer its reload takes once its last shell is fired.
    def: ExtraShotClipDef,
    /// Where it is.
    state: ExtraShotClipState,
    /// Whether its state changed since its client was last told.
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

impl Component<Vehicle> for GunExtraShotClip {

    const NAME: &'static str = "ExtraShotClipComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::RELOAD_STATE);
    }

}

impl GunExtraShotClip {

    /// Its `ExtraShotClipStates` flags: `EXTRA_FULL_RELOAD` while it reloads
    /// holding its last shell, `FULL_RELOAD_WITH_EXTRA_TIME` too once that shell
    /// is fired.
    pub const RELOAD_STATE: Property<Self, u8> = Property::new("reloadState");

    /// A magazine of this definition, idle.
    pub fn new(def: ExtraShotClipDef) -> Self {
        Self {
            def,
            state: ExtraShotClipState::Idle,
            changed: false,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.changed = true;
        self.show(ctx, vehicle);
    }

    /// Tell the clients of its `vehicle` its state once it changed, if a client drives it:
    /// before its gun's reload, its client taking the reload's time and its last shell from it.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        if !std::mem::take(&mut self.changed) {
            return;
        }

        info!(entity_id = %vehicle.entity_id(), state = ?self.state, "Changed the extra shot clip's state");
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::RELOAD_STATE, self.state as u8);
        }

    }

    /// Its whole reload started holding its last shell, which fires on demand.
    pub fn hold_last(&mut self) {
        self.state = ExtraShotClipState::HoldingLast;
        self.changed = true;
    }

    /// Whether it holds its last shell during its whole reload, ready to fire it.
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
            self.changed = true;
        }
    }

}
