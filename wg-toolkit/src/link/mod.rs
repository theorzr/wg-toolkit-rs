//! The links between the apps of a cluster and its hub, which has the base apps host
//! clients and globals, speaking the protocol of the `protocol` module.
//!
//! A hub, a [`LinkHub`], listens, and every other app links with it, knowing no other:
//! login apps, to have the clients logging in hosted, base apps, to host them and to have
//! others host theirs, and observers, to look at it all. The hub alone decides where
//! everything goes, and knows where it is. A cluster may have several, see "Hubs":
//!
//! ```text
//! login app ──┐          ┌── base app
//! login app ──┼──▶ hub ◀─┼── base app
//!  observer ──┘          └── base app
//! ```
//!
//! Once open, a link is two-way. Both sides are event-based, a [`LinkListener`] of the
//! hub and a [`LinkStream`] of each app, which links again whenever unlinked, over TCP,
//! apps of one machine through its loopback. On top of them are the [`LinkHub`] and an
//! app's side, an [`AppLinkStream`].
//!
//! # Placing
//!
//! An app may tell the hub its players and its load in `Status`. The load is the
//! time its work took, compared to the time it should have taken at most: above 1, it is
//! late. A base app must tell them, which registers it.
//!
//! An app has a client hosted with `ClientPlace`: the hub asks its least loaded base app
//! first, and on a refusal, or no answer in time, the next one, and answers once one hosts
//! it or none is left. A login app places each client logging in, refusing it with
//! [`LoginError::NoBaseApp`] when none hosts it. The client then logs in to its base app
//! with the request's login key:
//!
//! ```text
//! ┌────────┐             ┌───────────┐               ┌─────┐               ┌──────────┐
//! │ Client │             │ Login app │               │ Hub │               │ Base app │
//! └────┬───┘             └─────┬─────┘               └──┬──┘               └─────┬────┘
//!      │ login (UDP)           │                        │                        │
//!      ├──────────────────────▶│ ClientPlace {1, …}     │                        │
//!      │                       ├───────────────────────▶│ ClientHost {7, …}      │
//!      │                       │                        ├───────────────────────▶│
//!      │                       │                        │ ClientHosted {7, addr} │
//!      │                       │ ClientPlaced {1, addr} │◀───────────────────────┤
//!      │ login ok (addr, key)  │◀───────────────────────┤                        │
//!      │◀──────────────────────┤                        │                        │
//!      │ base app login (key, UDP)                      │                        │
//!      ├────────────────────────────────────────────────────────────────────────▶│
//! ```
//!
//! A base app places its own clients the same way, on the least loaded, itself included,
//! or on the one hosting the global it names, a battle's, whose clients fight there. The
//! client's state goes with it, the apps' own, which its new base app gets in its
//! `ClientHost`. The placing base app then switches the client there, where it logs in
//! with its session key.
//!
//! # Draining
//!
//! A draining base app unregisters with `Bye` but keeps its link, refuses the clients it
//! is still asked to host, and places its own on other base apps, each when it sees fit.
//! One placed nowhere is left to its base app, which may kick it. Once it has no client
//! left, the base app exits.
//!
//! # Calls
//!
//! An app reaches a client of another base app with `ClientCall`, by its account id,
//! the one its `ClientHost` gives, which follows it from base app to base app. Its data
//! is the apps' own, which the link doesn't read: a client method call encoded apart
//! from its entity, an [`EncodedCall`], say. The hub routes it to the base app hosting
//! that client, as it last had one host it, and drops it if none does. A base app tells
//! it no longer hosts a client with `ClientGone`, which only forgets the route if it was
//! the one hosting it, the client gone elsewhere being routed there already. A link
//! closing forgets its routes:
//!
//! ```text
//! ┌────────────┐               ┌─────┐               ┌────────────┐
//! │ Base app A │               │ Hub │               │ Base app B │
//! └──────┬─────┘               └──┬──┘               └──────┬─────┘
//!        │                        │ ClientHosted {8, B}     │
//!        │                        │◀────────────────────────┤
//!        │                        │ (routes account 42 to B)│
//!        │ ClientCall {42, data}  │                         │
//!        ├───────────────────────▶│ ClientCall {42, data}   │
//!        │                        ├────────────────────────▶│
//!        │                        │ ClientGone {42}         │
//!        │                        │◀────────────────────────┤
//! ```
//!
//! # Globals
//!
//! A global exists once for the whole cluster, such as the training rooms or a battle.
//! The hub hosts it on its least loaded base app, and forwards the `GlobalCall`s sent for
//! it, asking a base app to host it first if none does. A base app starts one with a
//! state of its own, a battle say, by `GlobalPlace`. A draining base app keeps its
//! globals until it drops them with `GlobalDropped`:
//!
//! ```text
//! ┌────────────┐                 ┌─────┐                 ┌────────────┐
//! │ Base app A │                 │ Hub │                 │ Base app B │
//! └──────┬─────┘                 └──┬──┘                 └──────┬─────┘
//!        │ GlobalCall {"training", data}                        │
//!        ├─────────────────────────▶│ GlobalHost {3, "training", []}
//!        │                          ├──────────────────────────▶│
//!        │                          │ GlobalHosted {3, true}    │
//!        │                          │◀──────────────────────────┤
//!        │                          │ GlobalCall {"training", data}
//!        │                          ├──────────────────────────▶│
//!        │ GlobalPlace {4, "battle", state}                     │
//!        ├─────────────────────────▶│ GlobalHost {5, "battle", state}
//!        │                          ├──────────────────────────▶│
//!        │                          │ GlobalHosted {5, true}    │
//!        │ GlobalPlaced {4, true}   │◀──────────────────────────┤
//!        │◀─────────────────────────┤                           │
//! ```
//!
//! # Hubs
//!
//! What is where is the base apps' to say, a hub only remembering it. So a cluster may have
//! several hubs, which don't know each other: every app links with them all, and each
//! base app tells every hub its status, and what it hosts with `ClientHere` and
//! `GlobalHere`, to those that didn't ask it to. A hub linking again, started again say, is
//! told everything the app hosts. An app asks one hub, the first it was given, until it
//! fails, then the next.
//!
//! A hub just started doesn't know yet what the base apps host: for a moment it holds the
//! calls for the globals it doesn't know, before having them hosted.
//!
//! Two hubs asked at once to have the same global hosted, by apps not using the same one,
//! may do so on two base apps. Each hub then keeps to the one it knew first.
//!
//! # Observing
//!
//! An observer, such as `wgtk link gui`, links with the hub but never registers: it sends
//! `Snapshot`, which the hub answers with `Snapshoted`, what it knows, a
//! [`HubSnapshot`]: its apps with their players and load, the globals and where they are,
//! and how many clients it routes calls to. Each app says
//! what it is and where it is bound as it links, in its `Hello`. The snapshot travels as
//! JSON, being for humans to look at.
//!
//! [`LoginError::NoBaseApp`]: crate::app::login::element::LoginError::NoBaseApp
//! [`EncodedCall`]: crate::app::entity::EncodedCall

mod protocol;

mod stream;
mod listener;

mod snapshot;
mod hub;
mod app;

pub use snapshot::{HubAppSnapshot, HubAppState, HubGlobalSnapshot, HubSnapshot};
pub use protocol::{ClientState, Message, Role, VERSION};
pub use stream::{LinkEvent, LinkStream, LINK_POLL};
pub use listener::{LinkId, LinkListener};
pub use app::{AppLinkEvent, AppLinkStream, HubRequestId};
pub use hub::{LinkHub, LinkHubEvent};
