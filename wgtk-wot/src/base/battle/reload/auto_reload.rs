//! A magazine loading one shell at a time, as the server runs it, see
//! [`GunAutoReload`]: from the gun's first shot on, it loads a shell after another until
//! full, each longer the fewer it holds, a shot starting the one loading again, as long
//! as the shells it holds then have it. Its gun fires while it holds one, its magazine's
//! interval apart.
//!
//! ```text
//!   full         nothing loading
//!   a shot       one fewer, its next shell loading from the start
//!   loaded       one more, the next one loading at once, until full
//!   empty        its gun loads as long as its first shell does
//! ```

use crate::base::battle::gun::GunReload;
use crate::res::item_def::AutoReloadDef;


/// A magazine loading one shell at a time, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunAutoReload {
    /// How long each shell takes to load.
    def: AutoReloadDef,
    /// The shell loading, none once full.
    loading: Option<GunReload>,
    /// Whether a shell got loaded since its client was last told, see
    /// [`Self::take_loaded`].
    loaded: bool,
}

impl GunAutoReload {

    /// A full magazine of this definition, loading nothing.
    pub fn new(def: AutoReloadDef) -> Self {
        Self { def, loading: None, loaded: false }
    }

    /// How long a shell takes to load into the magazine holding this many, in seconds,
    /// of its own, see [`AutoReloadDef::reload_time`].
    pub fn reload_time(&self, held: u32) -> f32 {
        self.def.reload_time(held)
    }

    /// The shell loading, none once full.
    pub fn loading(&self) -> Option<GunReload> {
        self.loading
    }

    /// Load a shell, this one, or none once full.
    pub fn load(&mut self, loading: Option<GunReload>) {
        self.loading = loading;
    }

    /// The shell loading, taken once loaded by game time `now`, its client to be told.
    pub fn take_due(&mut self, now: f64) -> Option<GunReload> {
        let loaded = self.loading.take_if(|loading| loading.over(now))?;
        self.loaded = true;
        Some(loaded)
    }

    /// End the shell loading by game time `now`, if any.
    pub fn hurry(&mut self, now: f64) {
        if let Some(loading) = &mut self.loading {
            loading.end = loading.end.min(now);
        }
    }

    /// Whether a shell got loaded since last asked, which its client is to be told.
    pub fn take_loaded(&mut self) -> bool {
        std::mem::take(&mut self.loaded)
    }

}
