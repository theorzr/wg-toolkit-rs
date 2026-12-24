//! The links between the apps of a cluster and its hub, which has the base apps host
//! clients and globals, speaking the protocol of the `protocol` module.
//!
//! A hub, a [`Hub`], listens, and every other app links with it, knowing no other:
//! login apps, to have the clients logging in hosted, base apps, to host them and to have
//! others host theirs, and observers, to look at it all. The hub alone decides where
//! everything goes, and knows where it is. It may be started again without stopping them,
//! see "The hub started again":
//!
//! ```text
//! login app ──┐          ┌── base app
//! login app ──┼──▶ hub ◀─┼── base app
//!  observer ──┘          └── base app
//! ```
//!
//! Once open, a link is two-way. Both sides are event-based, a [`HubListener`] of the
//! hub and a [`HubStream`] of each app, which links again whenever unlinked, over TCP,
//! apps of one machine through its loopback. On top of them are the [`Hub`] and an
//! app's side, an [`HubLink`].
//!
//! # Placing
//!
//! An app may tell the hub its players and its load in `Status`. The load is the
//! time its work took, compared to the time it should have taken at most: above 1, it is
//! late. A base app must tell them, which registers it.
//!
//! An app that told its status keeps telling it every second, even draining: the hub drops
//! one silent for too long, or no longer reading what it is sent, as it does one whose link
//! closes. If it was only frozen for a while, it links again.
//!
//! An app has a client hosted with `Place`: the hub asks its least loaded base app
//! first, and on a refusal, or no answer in time, the next one, and answers once one hosts
//! it or none is left. A login app places each client logging in, refusing it with
//! [`LoginError::NoBaseApp`] when none hosts it. The client then logs in to its base app
//! with the request's login key:
//!
//! ```text
//! ┌──────────┐           ┌───────────┐               ┌─────┐              ┌────────────┐
//! │ Client X │           │ Login app │               │ Hub │              │ Base app A │
//! └────┬─────┘           └─────┬─────┘               └──┬──┘              └──────┬─────┘
//!      │ login (UDP)           │                        │                        │
//!      ├──────────────────────▶│ Place {1, X}           │                        │
//!      │                       ├───────────────────────▶│ Host {7, X}            │
//!      │                       │                        ├───────────────────────▶│
//!      │                       │                        │ Hosted {7, A}          │
//!      │                       │ Placed {1, A}          │◀───────────────────────┤
//!      │ login ok (A, key)     │◀───────────────────────┤                        │
//!      │◀──────────────────────┤                        │                        │
//!      │ base app login (key, UDP)                      │                        │
//!      ├────────────────────────────────────────────────────────────────────────▶│
//! ```
//!
//! A base app places its own clients the same way, on the least loaded, itself included,
//! or on the one hosting the global it names, a battle's, whose clients fight there. The
//! client's state goes with it, the apps' own, which its new base app gets in its `Host`.
//! The placing base app then switches the client there, where it logs in with its session
//! key.
//!
//! # Draining
//!
//! A draining base app unregisters with `Drain` but keeps its link, still telling its
//! status on it. It refuses the clients it is still asked to host, and places its own on
//! other base apps, each when it sees fit. One placed nowhere is left to its base app,
//! which may kick it. Once it has no client nor global left, the base app exits.
//!
//! # Calls
//!
//! An app reaches a client of another base app with `Call`, by its account id, the one
//! its `Host` gives, which follows it from base app to base app. Its data is the apps'
//! own, which the link doesn't read: a client method call encoded apart from its entity,
//! an [`EncodedCall`], say. The hub routes it to the base app hosting that client, as it
//! last had one host it, and drops it if none does. A base app tells it no longer hosts a
//! client with `Gone`, which only forgets the route if it was the one hosting it, the
//! client gone elsewhere being routed there already. A link closing forgets its routes:
//!
//! ```text
//! ┌────────────┐               ┌─────┐               ┌────────────┐
//! │ Base app A │               │ Hub │               │ Base app B │
//! └──────┬─────┘               └──┬──┘               └──────┬─────┘
//!        │                        │ Hosted {8, B}           │
//!        │                        │◀────────────────────────┤
//!        │                        │ (routes account X to B) │
//!        │ Call {X, data}         │                         │
//!        ├───────────────────────▶│ Call {X, data}          │
//!        │                        ├────────────────────────▶│
//!        │                        │ Gone {X}                │
//!        │                        │◀────────────────────────┤
//! ```
//!
//! # Globals
//!
//! A global exists once for the whole cluster, such as the training rooms or a battle.
//! The hub hosts it on its least loaded base app, and forwards the `Call`s sent for it,
//! asking a base app to host it first if none does. A base app starts one with a state of
//! its own, a battle say, by `Place`:
//!
//! ```text
//! ┌────────────┐                 ┌─────┐                 ┌────────────┐
//! │ Base app A │                 │ Hub │                 │ Base app B │
//! └──────┬─────┘                 └──┬──┘                 └──────┬─────┘
//!        │ Call {"training", data}  │                           │
//!        ├─────────────────────────▶│ Host {3, "training", []}  │
//!        │                          ├──────────────────────────▶│
//!        │                          │ Hosted {3, B}             │
//!        │                          │◀──────────────────────────┤
//!        │                          │ Call {"training", data}   │
//!        │                          ├──────────────────────────▶│
//!        │ Place {4, "battle", state}                           │
//!        ├─────────────────────────▶│ Host {5, "battle", state} │
//!        │                          ├──────────────────────────▶│
//!        │                          │ Hosted {5, B}             │
//!        │ Placed {4, B}            │◀──────────────────────────┤
//!        │◀─────────────────────────┤                           │
//! ```
//!
//! The base app hosting a global moves it to another one the same way, when it drains say,
//! by a `Place` with the global's whole state. The hub holds the calls until the other one
//! hosts it, and the few already on their way to the first are sent back, going to the
//! same place. Its players don't move, as calls find it by its name. If no base app takes
//! it, the first keeps it, and gets the calls held:
//!
//! ```text
//! ┌────────────┐                     ┌─────┐                     ┌────────────┐
//! │ Base app A │                     │ Hub │                     │ Base app B │
//! └──────┬─────┘                     └──┬──┘                     └──────┬─────┘
//!        │ Place {6, "prebattle:7", state}                              │
//!        ├─────────────────────────────▶│ Host {9, "prebattle:7", state}│
//!        │                              ├──────────────────────────────▶│
//!        │ Call {"prebattle:7", data}   │                               │
//!        ├─────────────────────────────▶│ (held)                        │
//!        │                              │ Hosted {9, B}                 │
//!        │                              │◀──────────────────────────────┤
//!        │                              │ Call {"prebattle:7", data}    │
//!        │                              ├──────────────────────────────▶│
//!        │ Placed {6, B}                │                               │
//!        │◀─────────────────────────────┤                               │
//!        │ Gone {"prebattle:7"}         │                               │
//!        ├─────────────────────────────▶│                               │
//! ```
//!
//! # Moving to a global and back
//!
//! A client in a global usually stays on its own base app: only calls travel, by the
//! global's name one way and by the client's account id the other. A training room works
//! this way. A battle is different, its clients talking to it directly, so they move to
//! its base app until it is over. Here client X, by its account id in the messages, has its
//! garage on A, is in the room `prebattle:7` on B, and fights the room's battle,
//! `battle:3`, on C:
//!
//! ```text
//! ┌──────────┐      ┌────────────┐                     ┌─────┐                  ┌────────────┐    ┌────────────┐
//! │ Client X │      │ Base app A │                     │ Hub │                  │ Base app B │    │ Base app C │
//! └────┬─────┘      └──────┬─────┘                     └──┬──┘                  └──────┬─────┘    └──────┬─────┘
//!      │ in the room       │                              │                            │                 │
//!      ├─ ready ──────────▶│                              │                            │                 │
//!      │                   ├─ Call {"prebattle:7", …} ───▶│                            │                 │
//!      │                   │                              ├─ Call {"prebattle:7", …} ─▶│                 │
//!      │                   │                              │◀ Call {X, …} ──────────────┤                 │
//!      │                   │◀ Call {X, …} ────────────────┤                            │                 │
//!      │◀ room updated ────┤                              │                            │                 │
//!      │                   │                              │                            │                 │
//!      │                   │                              │                            │ starts a battle │
//!      │                   │                              │◀ Place {1, "battle:3"} ────┤                 │
//!      │                   │                              ├─ Host {5, "battle:3"} ──────────────────────▶│
//!      │                   │                              │◀ Hosted {5, C} ──────────────────────────────┤
//!      │                   │                              ├─ Placed {1, C} ───────────▶│                 │
//!      │                   │                              │◀ Call {X, fight} ──────────┤                 │
//!      │                   │◀ Call {X, fight} ────────────┤                            │                 │
//!      │                   │                              │                            │                 │
//!      │                   ├─ Place {2, X, "battle:3"} ──▶│                            │                 │
//!      │                   │                              ├─ Host {6, X} ───────────────────────────────▶│
//!      │                   │                              │◀ Hosted {6, C} ──────────────────────────────┤
//!      │                   │                              │ routes X to C              │                 │
//!      │                   │◀ Placed {2, C} ──────────────┤                            │                 │
//!      │◀ switch to C ─────┤                              │                            │                 │
//!      │                   ├─ Gone {X} ──────────────────▶│                            │                 │
//!      ├─ login (session key) ──────────────────────────────────────────────────────────────────────────▶│
//!      │                   │                              │                            │                 │
//!      │                   │                              │                            │                 │ battle over
//!      │                   │                              │◀ Place {3, X} ───────────────────────────────┤
//!      │                   │◀ Host {7, X} ────────────────┤                            │                 │
//!      │                   ├─ Hosted {7, A} ─────────────▶│                            │                 │
//!      │                   │                              │ routes X to A              │                 │
//!      │                   │                              ├─ Placed {3, A} ─────────────────────────────▶│
//!      │◀ switch to A ───────────────────────────────────────────────────────────────────────────────────┤
//!      │                   │                              │◀ Gone {X} ───────────────────────────────────┤
//!      ├─ login (key) ────▶│                              │                            │                 │
//! ```
//!
//! The room stays on B all along, unless B drains. It keeps calling the client by its account id, and the
//! hub sends these calls to C during the battle, where the apps may ignore them. Each time,
//! the base app the client leaves gives the next one the globals the client is in, within
//! the client's state, so it is still in the room when it comes back. It comes back to the
//! least loaded base app, A here but maybe another one.
//!
//! # Losses
//!
//! When a base app's link closes while it still hosts clients or globals, a crash say,
//! they are gone with it. The hub tells every other base app with a `Lost` for each, for
//! it to give up on them: a room its clients were in, or a client that was in one of its
//! rooms.
//!
//! The base app may still run, only frozen for a while. Once it links again with the same
//! hub, known by its process id, it gives up too what the others did: it closes its rooms,
//! and takes its clients out of those of the others. A hub started again has another
//! process id, and told nobody of any loss, so nothing is given up then.
//!
//! # The hub started again
//!
//! What is where is the base apps' to say, the hub only remembering it. So a hub started
//! again knows nothing at first: the apps link with it again, each base app telling what it
//! hosts, one `Here` each, then its status. For a moment, the hub holds the calls for the
//! globals it doesn't know yet, before having them hosted.
//!
//! # Observing
//!
//! An observer, such as `wgtk hub gui`, links with the hub but never registers: it sends
//! `Snapshot`, which the hub answers with `Snapshoted`, what it knows, a [`HubSnapshot`]:
//! its apps with their players and load, the globals and where they are, how many clients
//! it routes calls to, and how many are on their way to each app and from it. Each app says what it
//! is and where it is bound as it links, in its `Hello`. The snapshot travels as JSON,
//! being for humans to look at.
//!
//! [`LoginError::NoBaseApp`]: crate::app::login::element::LoginError::NoBaseApp
//! [`EncodedCall`]: crate::app::entity::EncodedCall

mod protocol;

mod framed;
mod stream;
mod listener;

mod snapshot;
mod hub;
mod app;

pub use snapshot::{HubAppSnapshot, HubAppState, HubGlobalSnapshot, HubSnapshot};
pub use protocol::{ClientState, GlobalState, HostedId, HostedState, Message, Role, VERSION};
pub use stream::{HubStream, HubStreamEvent, HUB_POLL};
pub use listener::{HubAppId, HubListener};
pub use app::{HubLink, HubLinkEvent};
pub use hub::{Hub, HubEvent};


#[cfg(test)]
mod tests {

    use std::time::{Duration, Instant};
    use std::thread;

    use super::*;

    /// What this gives once it gives something, asked again and again no longer than this.
    pub fn wait_some<T>(timeout: Duration, mut next: impl FnMut() -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(value) = next() {
                return Some(value);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Link this app with this hub listener, each kept from telling its events.
    pub fn link(listener: &mut HubListener, stream: &mut HubStream) {
        let linked = wait_some(Duration::from_secs(5), || {
            stream.look();
            listener.look();
            stream.is_linked().then_some(())
        });
        assert!(linked.is_some(), "not linked");
        listener.look();
    }

}
