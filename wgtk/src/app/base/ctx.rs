//! What the functions of an entity do everything through, see [`Ctx`].

use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::collections::HashSet;
use std::any::TypeId;
use std::ops::Range;
use std::sync::Arc;
use std::io;

use tracing::warn;
use glam::Vec3;

use crate::app::entity::{Audience, Base, ClusterMethod, EntityId, EntityRef, Method, Property, Side};
use crate::app::db::AccountId;
use crate::script::ScriptType;
use crate::net::codec::Codec;

use super::{encode_cluster_data, App, Disconnection, EntityInit, EntityKey, Hook, Interest, PlayerInit, SpaceKey, Task};
use super::registration::{Component, Entity, EntityData, HasComponent, Outcome};
use super::guard::{ComponentGuard, EntityGuard, ModelGuard};
use super::cluster::ClientDestination;


/// The context that each function of an entity, `Me`, is given, lent for the call: the app, seen from that entity. All that it
/// does to itself, to other entities and to its clients goes through it.
///
/// ```ignore
/// fn hit(&mut self, ctx: &mut Ctx<Self>, vehicle: EntityRef<Vehicle>, health: i16) {
///     ctx.set(vehicle, Vehicle::HEALTH, health);
///     ctx.call(vehicle, Vehicle::SHOW_DAMAGE_FROM_SHOT, (…));
///     ctx.call(self.account, Account::HIT, (ctx.me(),));
///     ctx.after(END_DELAY, Self::end);
/// }
/// ```
///
/// - A reference to an entity is all it takes, wherever that one is.
/// - Nothing fails: what can't be done is logged, telling the entity that asked.
/// - No other function is called before this one returns, but by [`Self::with`]: a call to an entity comes later, those from
///   one to another arriving in order.
/// - The entities of this base are reached with [`Self::entity`], and their components with [`Self::component`], but those being
///   run, or that something has already. So one that has others gives them what they need of it, rather than let them ask for it.
/// - Only an entity, or the one that created it, changes its properties, its position, or destroys it.
///
/// A function that entities of several types share is generic over them: it takes a `&mut Ctx<impl Entity>`, or a
/// `&mut Ctx<impl Entity<State = BaseState>>` if it needs their state.
pub struct Ctx<'a, Me: Entity> {
    /// The app.
    app: &'a mut App<Me::State>,
    /// The state that its entities share.
    state: &'a Me::State,
    /// The entity.
    me: EntityRef<Me>,
}

/// What it does for itself.
impl<'a, Me: Entity> Ctx<'a, Me> {

    /// Run this with the context of the entity of this id here, of the type `Me`.
    pub(super) fn run<R>(app: &mut App<Me::State>, me: EntityId, run: impl FnOnce(&mut Ctx<'_, Me>) -> R) -> R {
        let state = Arc::clone(&app.state);
        let me = EntityRef::new(app.cluster_base, me);
        run(&mut Ctx { app, state: &state, me })
    }

    /// The entity, as others are to be given it.
    pub fn me(&self) -> EntityRef<Me> {
        self.me
    }

    /// What all the entities of the app share: it is given to [`App::start`].
    pub fn state(&self) -> &'a Me::State {
        self.state
    }

    /// Have this function called once this delay has passed, unless the entity is gone by then.
    pub fn after<R: Outcome<()>>(&mut self, delay: Duration, then: impl FnOnce(&mut Me, &mut Ctx<'_, Me>) -> R + 'static) {
        self.app.add_timer(self.me.entity_id(), delay, move |entity, ctx| then(entity, ctx).into_result());
    }

    /// Do a job that may block or take long on a worker thread, such as writing in the database or reading the game's files,
    /// then call this function with its result, unless the entity is gone by then.
    ///
    /// The jobs of an entity are done in the order they were asked, and so are all those about an account, whichever entity it
    /// plays. The others are done at the same time, and don't wait for each other. If a job panics, the entity is destroyed.
    pub fn run_apart<Done: Send + 'static, R: Outcome<()>>(
        &mut self,
        job: impl FnOnce(&Me::State) -> Done + Send + 'static,
        then: impl FnOnce(&mut Me, &mut Ctx<'_, Me>, Done) -> R + Send + 'static,
    ) {
        self.app.add_job(self.me.entity_id(), job, move |entity, ctx, result| then(entity, ctx, result).into_result());
    }

    /// Be told once this entity is gone, here or on any other base, see [`Registration::on_gone`]: at once if it already is.
    ///
    /// [`Registration::on_gone`]: super::Registration::on_gone
    pub fn watch<E: Entity>(&mut self, entity: EntityRef<E>) {
        let watched = self.app.watch_entity(self.me.entity_id(), entity.any(), E::NAME);
        self.log(entity, "watch", watched);
    }

    /// No longer be told once this entity is gone.
    pub fn unwatch<E: Entity>(&mut self, entity: EntityRef<E>) {
        self.app.unwatch_entity(self.me.entity_id(), entity.any());
    }

}

/// What it does to entities, itself included.
impl<Me: Entity> Ctx<'_, Me> {

    // -- Calls --

    /// Call this method of an entity, wherever it is: one of its clients, or one of ours that any entity calls. It is dropped
    /// if that entity is gone, or has no client.
    pub fn call<E: Entity, C: Component<E>, Callee, A>(&mut self, entity: EntityRef<E>, method: Method<C, Base, Callee, A>, args: A) {

        let called =
            if method.side() == Side::Client {
                self.app.call_client(entity, method, args)
            } else {
                method.encode(&args).and_then(|args| self.app.cluster_call_entity(entity, method.name(), args))
            };

        if let Err(e) = called {
            warn!(me = %self.me, %entity, "Failed to call {}::{}: {e}", E::NAME, method.name());
        }

    }

    /// Run this at once on another entity of this base, with a context of its own, giving what it returns. None if it can't be
    /// reached, see [`Self::entity`].
    pub fn with<E: Entity<State = Me::State>, R>(&mut self, entity: EntityRef<E>, run: impl FnOnce(&mut E, &mut Ctx<'_, E>) -> R) -> Option<R> {
        let mut model = self.entity(entity)?;
        Some(Ctx::run(self.app, entity.entity_id(), |ctx| run(&mut model, ctx)))
    }

    // -- What the app holds --

    /// Another entity of this base, for as long as the guard is kept. None if it isn't here, or if something has it already:
    /// it is this one, or it ran this one, or a guard on it is still kept.
    pub fn entity<E: Entity>(&self, entity: EntityRef<E>) -> Option<EntityGuard<E>> {
        self.app.entity_id_here(entity)
            .and_then(|id| self.app.entity_model(id))
            .inspect_err(|e| warn!(me = %self.me, %entity, "Failed to reach a {}: {e}", E::NAME))
            .ok()
            .map(EntityGuard::new)
    }

    /// Several entities of this base at once, in this order, see [`Self::entity`]. None if one of them can't be reached.
    pub fn entities<E: Entity>(&self, entities: &[EntityRef<E>]) -> Option<Vec<EntityGuard<E>>> {
        entities.iter()
            .map(|&entity| self.entity(entity))
            .collect()
    }

    /// The component of this type of an entity of this base, this one too, for as long as the guard is kept. None if it has
    /// none, see [`Self::add_component`], or if something has it already: it is the one being run, or a guard on it is still kept.
    pub fn component<C: 'static>(&self, entity: EntityRef<impl HasComponent<C>>) -> Option<ComponentGuard<C>> {
        self.app.entity_id_here(entity)
            .and_then(|id| self.app.component_model(id))
            .inspect_err(|e| {
                if e.kind() != io::ErrorKind::NotFound {
                    warn!(me = %self.me, %entity, "Failed to reach a component of an entity: {e}");
                }
            })
            .ok()
            .map(ComponentGuard::new)
    }

    /// This entity if it is `Model`, else its component of this type, to call a function of it.
    pub(super) fn my_model<Model: 'static>(&self) -> io::Result<ModelGuard<Model>> {
        let id = self.me.entity_id();
        if TypeId::of::<Model>() == TypeId::of::<Me>() {
            self.app.entity_model(id)
        } else {
            self.app.component_model(id)
        }
    }

    // -- What they are --

    /// The only entity of this type in the cluster, see [`Registration::global`]: if there is none, it is to be on the least
    /// loaded base, made as it is first called or watched. It is a reference to none if every base drains.
    ///
    /// It stays the same until that entity is gone, with its base say: one that has to know watches it, then asks for it again.
    ///
    /// [`Registration::global`]: super::Registration::global
    pub fn global<E: Entity>(&self) -> EntityRef<E> {
        self.app.cluster_global_entity()
            .inspect_err(|e| warn!(me = %self.me, "Failed to find the {}: {e}", E::NAME))
            .unwrap_or(EntityRef::NONE)
    }

    /// The entity of this account, `E` being the type of these, if a player is logged in to it, on any base. While its client
    /// plays another entity, this one is gone, and what it is called with is dropped.
    pub fn account<E: Entity>(&self, account_id: AccountId) -> Option<EntityRef<E>> {
        self.app.cluster_account_entity(account_id)
            .inspect_err(|e| warn!(me = %self.me, %account_id, "Failed to find the entity of an account: {e}"))
            .unwrap_or(None)
    }

    /// Create an entity here, that this one is the creator of: it is destroyed with it at the latest.
    pub fn create<E: Entity<State = Me::State>>(&mut self, entity: E) -> EntityRef<E> {
        self.create_with(|_| entity)
    }

    /// Same as [`Self::create`], the entity being made by this function, given its own context: for one that is to know its
    /// reference, [`Self::me`], or that sets its properties as it is made.
    pub fn create_with<E: Entity<State = Me::State>>(&mut self, make: impl FnOnce(&mut Ctx<'_, E>) -> E) -> EntityRef<E> {
        let created = self.app.create_entity(self.me.entity_id(), make);
        self.created(created)
    }

    /// Create an entity from its data on the least loaded base, maybe this one, which lives on its own, whatever happens to
    /// this one. It can be called at once, though it is only made once loaded, see [`EntityData`]. The reference is to none if
    /// every base drains, see [`EntityRef::is_none`].
    pub fn create_anywhere<E: EntityData<State = Me::State, Data: Codec<()>>>(&mut self, data: E::Data) -> EntityRef<E> {
        let created = encode_cluster_data(&data)
            .and_then(|data| self.app.cluster_create_entity(data));
        self.created(created)
    }

    /// The reference to an entity created, or to none, already gone, if that failed.
    fn created<E: Entity>(&self, created: io::Result<EntityRef<E>>) -> EntityRef<E> {
        created
            .inspect_err(|e| warn!(me = %self.me, "Failed to create a {}: {e}", E::NAME))
            .unwrap_or(EntityRef::NONE)
    }

    /// Destroy an entity, with those it created. Its client is disconnected once sent what it was told, unless it is moving to
    /// another entity, and those watching it are told.
    pub fn destroy<E>(&mut self, entity: EntityRef<E>) {
        if let Some(id) = self.own(entity, "destroy") {
            self.app.destroy_entity(id);
        }
    }

    // -- Their properties and components --

    /// Set a property of an entity, or of a component of it, or a value inside one: `Arena::vehicles.at(3).field(Info::alive)`.
    ///
    /// Until a client has the entity, it is only kept: the entity is given to it with all its properties.
    pub fn set<E: Entity, C: Component<E>, V>(&mut self, entity: EntityRef<E>, property: Property<C, V>, value: V) {
        if let Some(id) = self.own(entity, property.name()) {
            let set = self.app.set_property(id, property, value);
            self.log(entity, property.name(), set);
        }
    }

    /// Append an item to an array property.
    pub fn push<E: Entity, C: Component<E>, I: ScriptType>(&mut self, entity: EntityRef<E>, property: Property<C, Vec<I>>, item: I) {
        if let Some(id) = self.own(entity, property.name()) {
            let pushed = self.app.splice_property(id, property, None, vec![item]);
            self.log(entity, property.name(), pushed);
        }
    }

    /// Replace this range of the items of an array property with these.
    pub fn splice<E: Entity, C: Component<E>, I: ScriptType>(
        &mut self,
        entity: EntityRef<E>,
        property: Property<C, Vec<I>>,
        range: Range<usize>,
        items: Vec<I>,
    ) {
        if let Some(id) = self.own(entity, property.name()) {
            let spliced = self.app.splice_property(id, property, Some((range.start, range.end)), items);
            self.log(entity, property.name(), spliced);
        }
    }

    /// Give an entity a component, held by the app from there on, see [`Self::component`]. No client knows of it until it is
    /// shown, see [`Self::show_component`]. It has one of each type at most.
    pub fn add_component<E: Entity, C: Component<E>>(&mut self, entity: EntityRef<E>, component: C) {
        if let Some(id) = self.own(entity, "add a component to") {
            let added = self.app.add_component(id, component);
            self.log(entity, "add a component to", added);
        }
    }

    /// Show these clients a component of an entity, with no property set yet: they get it at the end of the tick. One shown
    /// already stays as it is. The app may hold one, see [`Self::add_component`], or not, for one that is only for the clients.
    pub fn show_component<C: 'static>(&mut self, entity: EntityRef<impl HasComponent<C>>, audience: Audience) {
        if let Some(id) = self.own(entity, "show a component of") {
            let shown = self.app.show_component::<C>(id, audience);
            self.log(entity, "show a component of", shown);
        }
    }

    /// Whether a component of an entity here is shown to its clients: its properties can be set, and its methods called.
    pub fn is_component_shown<C: 'static>(&self, entity: EntityRef<impl HasComponent<C>>) -> bool {
        self.app.entity_id_here(entity).and_then(|id| self.app.is_component_shown::<C>(id)).unwrap_or(false)
    }

    /// Remove a component of an entity, for the app and for its clients.
    pub fn remove_component<C: 'static>(&mut self, entity: EntityRef<impl HasComponent<C>>) {
        if let Some(id) = self.own(entity, "remove a component of") {
            let removed = self.app.remove_component::<C>(id);
            self.log(entity, "remove a component of", removed);
        }
    }

    /// The id of an entity that this one may change, being it or having created it, so on this base: logged if not.
    fn own<E>(&self, entity: EntityRef<E>, what: &str) -> Option<EntityId> {
        let own = self.app.entity_id_here(entity).ok()
            .filter(|&id| self.app.is_created_by(id, self.me.entity_id()));

        if own.is_none() {
            warn!(me = %self.me, %entity, "Failed to {what} an entity: it isn't this one's, or it is gone");
        }
        own
    }

    /// Log that this failed for an entity.
    fn log<E>(&self, entity: EntityRef<E>, what: &str, result: io::Result<()>) {
        if let Err(e) = result {
            warn!(me = %self.me, %entity, "Failed to {what} an entity: {e}");
        }
    }

}

/// What it does with the clients of entities.
impl<Me: Entity> Ctx<'_, Me> {

    /// Have the client of an entity here play another one, on any base: that one is told by [`Registration::on_client_ready`]
    /// once it is there, all it knew before being gone. It stays, the entity being told by [`Registration::on_client_kept`], if
    /// the other one is gone, or has a client.
    ///
    /// Its account goes with it: once the client is told to go, the entity it leaves is destroyed.
    ///
    /// [`Registration::on_client_ready`]: super::Registration::on_client_ready
    /// [`Registration::on_client_kept`]: super::Registration::on_client_kept
    pub fn move_client<E, To: Entity>(&mut self, from: EntityRef<E>, to: EntityRef<To>) {

        let Some(id) = self.own(from, "move the client of") else { return };
        let moved = self.app.move_client(id, to.base(), ClientDestination::Entity { entity: to.entity_id() });
        self.client_moved(from, id, moved);

    }

    /// Have the client of an entity here log in to its account again, on the least loaded base. The entity of the account is
    /// made there from what is read of it, and is first called with this method. The entity it leaves is destroyed, or the client
    /// stays if that fails, as with [`Self::move_client`].
    pub fn log_in_again<E, To: Entity, A>(&mut self, from: EntityRef<E>, method: ClusterMethod<To, A>, args: A) {

        let Some(id) = self.own(from, "log in again the client of") else { return };
        let moved = method.encode(&args).and_then(|args| {
            let base = self.app.cluster_least_loaded_base()?.unwrap_or(self.me.base());
            self.app.move_client(id, base, ClientDestination::Account { method: method.name().to_string(), args })
        });

        self.client_moved(from, id, moved);

    }

    /// The client of an entity here was asked to go elsewhere: it stays if that failed.
    fn client_moved<E>(&mut self, from: EntityRef<E>, id: EntityId, moved: io::Result<()>) {
        if let Err(e) = moved {
            warn!(me = %self.me, entity = %from, "Failed to move the client of an entity: {e}");
            self.app.tasks.push_back(Task::Hook { entity: id, hook: Hook::ClientKept });
        }
    }

    /// Whether an entity here has a client, logged in.
    pub fn has_client<E>(&self, entity: EntityRef<E>) -> bool {
        self.app.entity_id_here(entity).and_then(|id| self.app.hosted_entity(id)).is_ok_and(|hosted| hosted.client.is_some())
    }

    /// Whether an entity here is played by a client, logged in or still on its way to it, see [`Self::move_client`].
    pub fn is_played<E>(&self, entity: EntityRef<E>) -> bool {
        self.has_client(entity) || self.app.entity_id_here(entity).is_ok_and(|id| self.app.is_client_awaited(id))
    }

    /// Disconnect the client of an entity here, once sent what it was told: the entity is told that it is gone.
    pub fn disconnect<E>(&mut self, entity: EntityRef<E>) {
        if let Some(id) = self.own(entity, "disconnect the client of") {
            if let Some(client) = self.app.hosted_entity(id).ok().and_then(|hosted| hosted.client) {
                self.app.client_disconnected(client, Disconnection::Server);
            }
        }
    }

    /// Push a resource to the client of an entity here, with this description, in fragments: `data` is given as it is, after
    /// all the client was told before.
    pub fn push_resource<E>(&mut self, entity: EntityRef<E>, id: u16, description: Vec<u8>, data: &[u8]) {
        let pushed = match self.app.entity_id_here(entity).and_then(|id| self.app.hosted_entity(id)).map(|hosted| hosted.client) {
            Ok(Some(client)) => self.app.push_resource(client, id, description, data),
            Ok(None) => Err(io::Error::new(io::ErrorKind::NotConnected, "it has no client")),
            Err(e) => Err(e),
        };

        self.log(entity, "push a resource to the client of", pushed);
    }

    /// How long the client of an entity here takes to acknowledge what it is sent, smoothed: the way to it and back, and until
    /// it next sends something. None until it acknowledged something.
    pub fn round_trip<E>(&self, entity: EntityRef<E>) -> Option<Duration> {
        let client = self.app.entity_id_here(entity).and_then(|id| self.app.hosted_entity(id)).ok()?.client?;
        self.app.protocol.round_trip(client.addr, None)
    }

    /// How many clients are on this base.
    pub fn client_count(&self) -> usize {
        self.app.client_keys.len()
    }

    /// The address its clients reach this base at, as it is bound.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.app.addr()
    }

    /// The game time, in seconds, as the clients count it: the ticks ended since the app started, and what has passed of the one
    /// in progress. If the ticks are late, it slows down with them.
    pub fn game_time(&self) -> f64 {
        self.app.clock.game_time(Instant::now())
    }

}

/// What it does with spaces, and with entities in them.
impl<Me: Entity> Ctx<'_, Me> {

    /// Create a space, destroyed with this entity at the latest.
    pub fn create_space(&mut self) -> SpaceKey {
        self.app.create_space(self.me.entity_id())
    }

    /// Destroy a space, which its entities leave.
    pub fn destroy_space(&mut self, space: SpaceKey) {
        self.app.destroy_space(space);
    }

    /// Give a space one of its properties, still raw, see [`SpaceProperty`]: clients get it once in the space, in the order
    /// given.
    ///
    /// [`SpaceProperty`]: crate::app::client::element::SpaceProperty
    pub fn set_space_property(&mut self, space: SpaceKey, data: Vec<u8>) {
        if let Err(e) = self.app.set_space_property(space, data) {
            warn!(me = %self.me, %space, "Failed to set a property of a space: {e}");
        }
    }

    /// Map a geometry (a map, `spaces/08_ruinberg` say) into a space, at the identity transform: clients get it once in the
    /// space, after what was given before.
    pub fn add_space_geometry_mapping(&mut self, space: SpaceKey, entry_id: SocketAddrV4, path: &str) {
        if let Err(e) = self.app.add_space_geometry_mapping(space, entry_id, path) {
            warn!(me = %self.me, %space, "Failed to map a geometry into a space: {e}");
        }
    }

    /// Get an entity into a space, out of any other: the clients that see it there get it at the end of the tick, with its
    /// properties and components.
    pub fn enter_space<E>(&mut self, entity: EntityRef<E>, space: SpaceKey, init: EntityInit) {
        if let Some(id) = self.own(entity, "get into a space") {
            let entered = self.app.entity_key(id)
                .and_then(|key| self.app.enter_space(key, space, init));
            self.log(entity, "get into a space", entered);
        }
    }

    /// Get an entity having a client into a space, that this client then sees through it: it gets its cell part, made from its
    /// properties, the space's data and the server's control of it right away, then what is in the space from the end of the
    /// tick on.
    pub fn enter_space_as_player<E>(&mut self, entity: EntityRef<E>, space: SpaceKey, init: PlayerInit) {
        if let Some(id) = self.own(entity, "get into a space") {
            let entered = self.app.entity_key(id)
                .and_then(|key| self.app.enter_space_as_player(key, space, init));
            self.log(entity, "get into a space", entered);
        }
    }

    /// Take an entity out of its space, if in one: it is gone for the clients knowing it, and its own client no longer knows
    /// that space.
    pub fn leave_space<E>(&mut self, entity: EntityRef<E>) {
        if let Some(id) = self.own(entity, "take out of its space") {
            if let Ok(key) = self.app.entity_key(id) {
                self.app.leave_space(key);
            }
        }
    }

    /// Where an entity in a space is, and its direction (roll, pitch and yaw).
    pub fn position<E>(&self, entity: EntityRef<E>) -> Option<(Vec3, Vec3)> {
        let key = self.app.entity_id_here(entity).and_then(|id| self.app.entity_key(id)).ok()?;
        let cell = self.app.entity_state(key).ok()?.cell.as_ref()?;
        Some((cell.position, cell.direction))
    }

    /// Move an entity in a space, with its direction (roll, pitch and yaw): the clients knowing it get where it is at the end
    /// of the tick.
    pub fn set_position<E>(&mut self, entity: EntityRef<E>, position: Vec3, direction: Vec3) {
        if let Some(id) = self.own(entity, "move") {
            let moved = self.app.cell_mut(id).map(|(_, cell)| {
                cell.position = position;
                cell.direction = direction;
                cell.moved = true;
            });
            self.log(entity, "move", moved);
        }
    }

    /// Move the entity that a client plays at once, onto the vehicle of this entity id or off any,
    /// with its direction (roll, pitch and yaw): its client gets a forced position, relative to the vehicle, which it
    /// acknowledges, and from then on its own position relative to it: the vehicle's origin, else where it is.
    pub fn teleport<E>(&mut self, entity: EntityRef<E>, vehicle: Option<EntityId>, position: Vec3, direction: Vec3) {
        if let Some(id) = self.own(entity, "teleport") {
            let teleported = self.app.teleport_entity(id, vehicle, position, direction);
            self.log(entity, "teleport", teleported);
        }
    }

    /// Set what of the space of an entity its client knows, from the next tick on: [`Interest::WholeSpace`] until then.
    pub fn set_interest<E>(&mut self, entity: EntityRef<E>, interest: Interest) {
        let set = self.app.entity_id_here(entity)
            .and_then(|id| self.app.witness_mut(id))
            .map(|witness| witness.interest = interest);

        self.log(entity, "set the interest of", set);
    }

    /// Show an entity of its space to the client of another one, whose interest is [`Interest::Manual`]: it gets it with the
    /// next tick, until hidden.
    pub fn show<E>(&mut self, entity: EntityRef<E>, shown: EntityRef<impl Entity>) {
        let done = self.shown_to(entity, shown)
            .map(|(shown, key)| { shown.insert(key); });
        self.log(entity, "show another one to", done);
    }

    /// Hide an entity shown to the client of another one, see [`Self::show`]: it is gone for it with the next tick.
    pub fn hide<E>(&mut self, entity: EntityRef<E>, hidden: EntityRef<impl Entity>) {
        let done = self.shown_to(entity, hidden)
            .map(|(shown, key)| { shown.remove(&key); });
        self.log(entity, "hide another one from", done);
    }

    /// What is shown to the client of an entity here, with what the clients know of this other one.
    fn shown_to<E>(&mut self, entity: EntityRef<E>, other: EntityRef<impl Entity>) -> io::Result<(&mut HashSet<EntityKey>, EntityKey)> {
        let key = self.app.entity_key(self.app.entity_id_here(other)?)?;
        let witness = self.app.witness_mut(self.app.entity_id_here(entity)?)?;
        Ok((&mut witness.shown, key))
    }

}
