# Code style

The formatting and code conventions of this workspace: `wgtk`, the library, `wgtk-cli`, its command
line tools, `wgtk-login`, `wgtk-wot` and `wgtk-db`, the login app, the base app and the database
window of a server, and `wgtk-proxy`. Follow them in every change, tests included. Code that predates
a rule is fixed when touched, or when asked.

Only `wgtk-wot` knows World of Tanks: `wgtk-login`, `wgtk-db` and `wgtk-proxy` work with any game, what the
proxy names of one being given to it in a file, `data/proxy/names.csv` in `wgtk-wot`. What several programs
share is in `wgtk::program`, behind the `__program` feature, internal to this workspace. Each crate lists its features in its own README, kept up to date, the main one
only pointing to them.

## Layout

### Imports

Groups separated by a blank line, in this order:

1. `std`
2. external crates (`glam`, `tracing`, `blowfish`…)
3. `wgtk` (from the other crates)
4. `crate::`
5. `super::` and sibling modules

Within a group, sort by line length, longest first, like a staircase. Multi-line `{…}`
imports come first in their group. Never append a new `use` at the end of a group:
re-sort it. Module declarations (`mod x;`) go before the imports.

```rust
use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3A, Vec3};

use crate::base::battle::ballistics::impact::{self, Indication};
use crate::base::battle::physics::{VehicleId, World};
use crate::base::TICK;

use super::situation::BotEnemy;
use super::CLOSE_RANGE;
```

- Import the types you use, `glam` ones included: `Vec3`, not `glam::Vec3`. The same goes
  for types in signatures: `use crate::pxml::{self, Element};`, then `&Element`.
- Never import a name only for the docs, with `#[cfg(doc)]`: give the link its path, at the
  end of the doc comment, ``[`AccountMail`]: super::courier::AccountMail``.
- Don't import names that are ambiguous outside their module, like a free function
  `read_xml`: import the module and call `item_def::read_xml`.

### Constants

A module's constants go at its top, after the imports and before its types, even when
only one function uses them. Each has a doc comment saying what it is, its unit, and
where it comes from ("Our choice", "From the game", or how it was measured).

Constants used only for debug drawing are prefixed `DEBUG_`, and functions only for it
`debug_`, except in the `debug` module itself.

### Order of functions

Callers first: a function comes before the functions it calls. Entry points (functions
nothing else in the impl calls) keep their order. Each one is followed, depth first, by
what it calls, in the order it first calls them. A new method goes after its first
caller.

Split long impls into sections with plain ASCII comments, and sort within each section:

```rust
// -- Its shells --
```

A banner between the parts of a file (`// ===== //`, its title, `// ===== //`) has a single
blank line before it, not two.

Never use box-drawing characters for section comments. They're fine in diagrams inside
doc comments' `text` blocks.

### Paragraphs in functions

When a function body has several steps, separate them with blank lines, and put a blank
line right after the opening `{` and right before the closing `}`. Short one-step bodies
stay tight. A loop's body of several steps is spaced the same way.

```rust
pub fn stand(&mut self, point: Vec3, radius: f32) -> Option<Vec3> {

    self.refresh_nav();
    let nav = self.nav.as_mut()?;

    nav.stand(point, radius, &self.space, &blocking(&self.space, &self.rubble))

}
```

A debug drawing call among a step's code is a paragraph of its own, with a blank line
before and after it, so that it stands apart from what the step computes.

```rust
touches.push(Touch::new(arm, normal, contact.side, normal, push * step, hold));

debug_spring(top, hit.point, past > 0.0);

if let Some(other) = hit.on {
    …
}
```

### Struct initializers

A short, simple struct initializer (`Foo { … }`, `Self { … }`, enum struct variants) stays
on one line: at most 3 fields and about 60 characters. The `net` module is the reference.

```rust
return Event::IoError(IoErrorEvent { error, addr: peer });
```

A longer one, or one of more fields, goes on several lines, one field per line with a
trailing comma:

```rust
app.component(marker)?.set_gunMarker(Some(GunMarker {
    gunPosition: position,
    shotVector: velocity,
    dispersion: dispersion.angle,
}))?;
```

A long line around a short initializer is no reason to split the initializer: spread the
call around it instead.

### Long lines

When a `let`, array, tuple, call or signature would be long on one line, spread it over
several lines, one element per line with a trailing comma. Don't pack two long values into
one tuple `let`: write one `let` per value, unless one name feeds the next (a swap, say).

```rust
// Not this:
let (own, others) = ([self.axes.x_axis, self.axes.y_axis], [other.axes.x_axis, other.axes.y_axis]);

// This:
let own = [
    self.axes.x_axis,
    self.axes.y_axis,
];
let others = [
    other.axes.x_axis,
    other.axes.y_axis,
];
```

### Match arms with several patterns

When a match arm has several patterns joined with `|`, put each pattern on its own line,
with the `|` at the end of the line:

```rust
match class {
    VehicleClass::TankDestroyer |
    VehicleClass::Artillery => Self::far_off(),
    _ => Self::default(),
}
```

### Bodies of match arms

The arms of a match all have the same kind of body: each on one line, or, as soon as one of
them needs a block, all of them in blocks. Only an arm doing nothing, `=> {}`, goes with
both.

```rust
// Not this:
match setting {
    VehicleSettingCode::NextShells => gun.select_next(value),
    VehicleSettingCode::CurrentShells => {
        let reloads = gun.change_loaded(now, value);
        info!(%avatar, reloads, "Changed the loaded shell: {value}");
    }
}

// This:
match setting {
    VehicleSettingCode::NextShells => {
        gun.select_next(value);
    }
    VehicleSettingCode::CurrentShells => {
        let reloads = gun.change_loaded(now, value);
        info!(%avatar, reloads, "Changed the loaded shell: {value}");
    }
}
```

### `let` spread over several lines

A `let` whose value is spread over several lines, a `match`, an `if … else` chain or a
method chain one call per line, is followed by a blank line, setting it apart from the
statement after it. An `if … else if … else` chain breaks the line after the `=`, and is
indented one level under the `let`; a `match` or a method chain starts on the `let`'s
line. A short `if a { x } else { y }` stays on one line, and needs no blank line after
it.

```rust
let yielding = match touch.surface {
    SpaceSurface::Static(triangle) => matches!(triangle.kind, StaticBodyKind::Ramp),
    SpaceSurface::Terrain => true,
};

let deepest = touched.iter()
    .enumerate()
    .max_by(|(_, a), (_, b)| a.depth.total_cmp(&b.depth))
    .map(|(index, _)| index);

let sinks = matches!(contact.shape, HullContactShape::Box { .. }) && yielding;
let hold =
    if sinks && depth <= BOX_SINK_MOST {
        Hold::Sink {
            depth,
            facing_up: facing_up.max(0.0),
            room: BOX_SINK_MOST - depth,
        }
    } else if sinks {
        Hold::Out { depth: depth - BOX_SINK_MOST }
    } else {
        Hold::Out { depth: depth - give }
    };

touches.push(Touch::new(…));
```

## Code

### Control flow

- Never `match` on a bool: write `if condition { a } else { b }`, on one line when short.
  A match on an `Option` or an enum is fine.
- A match arm's `if` guard stays short and readable at a glance: `None if loaded =>`,
  `Some(before) if before.shapes == shapes =>`. A longer condition, a closure or a call
  chain, goes in the arm's body, or in a function the arm calls, which may return early
  at its top.
- No helper closures bound to a name (`let point = |v| …;`): write a private `fn` with a
  doc comment, or inline the code. Closures belong where one is needed, as an iterator
  adapter's argument (`map`, `filter`, `find_map`, `map_err`…). A filter closure that only
  one query uses is written inline at the call, not as a named `fn` returning `impl Fn`.
- Don't build a temporary collection only to hand it over or go through it once: give
  the function a closure (or an iterator) asking what it needs. Collect only what must
  be sorted, or kept past a borrow, such as the keys to remove from the map being
  iterated.

```rust
// Not this:
let gathering = self.gatherings.values()
    .map(|gathering| (gathering.map, gathering.gameplay))
    .collect::<Vec<_>>();
self.maps.unload_unused_spaces(&gathering);

// This:
self.maps.unload_unused_spaces(|map, gameplay| {
    self.gatherings.values()
        .any(|gathering| gathering.map == map && gathering.gameplay == gameplay)
});
```
- A function shared by several mechanics, an event or a step of their owner
  (`Gun::pierced`, `Gun::settle`, `Gun::start_loading`…), never ends early for one of
  them: no `let Some(x) = &mut self.x else { return };`, no `return` after one
  mechanic's part. Mechanics that a gun never has together are the variants of an enum,
  `GunMechanic`, and their parts the arms of a `match`, or one `if let` when a single one has
  a part. Each of the others has its own `if let Some(x) = &mut self.x { … }` block, so that
  a mechanic added later still runs after them. Give such a function what the mechanics
  need to decide for themselves (the `Shot` that pierced, not a pre-checked call).
  Refusing the whole call (the gun can't fire now) may still return early, as a guard
  at the top; a function of one mechanic's own (`Gun::surge`, `InfraredScanner::step`) may
  return early as it likes.

```rust
// Not this:
pub fn pierced(&mut self, components: &mut GunComponents, now: f64) {
    let GunMechanic::ChargeableBurst(chargeable_burst) = &mut components.mechanic else { return };
    if !chargeable_burst.pierced(burst_size) {
        return;
    }
    …
}

// This:
pub fn pierced(&mut self, components: &mut GunComponents, shot: &Shot, now: f64) {

    let burst_charged = match &mut components.mechanic {
        GunMechanic::ChargeableBurst(chargeable_burst) if shot.charges_burst => {
            chargeable_burst.pierced(self.magazine_def.burst_size)
        }
        _ => {
            false
        }
    };

    if burst_charged {
        …
    }

}
```

### Destructuring

Don't destructure a struct into bindings: no `let Foo { a, b } = x;`, no
`let Self { app, battles, .. } = self;`, nor such patterns in a function's arguments or a
`for`. Name the value and use its fields: `map.def`, `map.space`. Two fields of `self`
need no pattern to be borrowed at once: `&mut self.app` and `&mut self.battles` are
disjoint borrows.

Destructuring a tuple is fine, its fields having no names: `let (shot, landed) = …;`,
`.filter(|(index, map)| …)`. So is matching an enum or an `Option`
(`if let Some(space) = &map.space`, `let Some(x) = … else`, `match`).

```rust
// Not this:
let Map { def, space, .. } = &mut self.maps[map];

// This:
let registered = &mut self.maps[map];
if let Some(space) = &registered.space { … }
```

### Angles

Write degree constants as `25.0f32.to_radians()`, and convert for display with
`.to_degrees()`. They work in `const` items. Never `x * PI / 180.0`.

### Types and modules

- Each file owns a type and its behaviour. Never put an `impl` of a type in another
  module's files. Give a module's types methods rather than free functions over them.
- What a battle's vehicles have of their own, a dual gun, rocket boosters, a scanner, is in the
  module of what it changes, under `battle`: `firing`, `reload`, `accuracy`, `damage`, `mobility`
  or `detection`. The battle's `physics`, how its vehicles move, and `ballistics`, what shells do once
  fired, use none of its other modules, not even in their docs' links, but `ballistics` uses
  `physics`. Their tests may.
- When designing a trait, decide first whether what implements it is accessed exclusively
  or shared, and have its methods say so: `&mut self` for what one owner uses at a time;
  `&self` for what is meant to be shared, in an `Arc`, as `Database`. No method giving
  another handle on the same thing (`share()`, `clone_box()`).
- An API is good to use in plain Rust first, without a macro. A macro only comes on top of it, if
  wanted, to save writing what could be written by hand.
- Prefer a generic type to an erased one, `App<S>` to an app of `dyn Any` state, and one type to
  a shell around a core.
- Inside a private module, declare items plain `pub`. Use `pub(crate)` only for items of
  public modules that must stay inside the crate.
- Keep the fields of the types holding the app's state private, `BaseState`, `Battle`,
  `Map`…, read through getters named after them: `map.def()`, `spawn_slot.position()`.
  Plain data, such as what a codec reads and writes, may have public fields. What is kept
  per team, per kind…, is asked by that enum rather than indexed from outside:
  `map.spawn_slots(team)`, not `map.spawn_slots[team.index()]`.
- No `std::env::var` switches in the emulator's own code, such as the physics. To compare
  variants, write a temporary test, or edit the constant, and remove it afterwards.

### Naming

- Be explicit: a name says what it holds or does, without its reader having to look at
  its body or type. A function returning a value is named after that value, not after
  the event that produces it: `damage_factor() -> f32`, not `fired() -> f32`; a
  variable says what its number is: `damage_factor`, not `factor`. A function only
  notifying an event, returning nothing, is named after it: `fired()`. A function
  doing both is split in two, the getter then the notification. `take_` is only for
  taking something out of its owner, as `Option::take` does. Prefer a longer clear
  name to a short ambiguous one.
- A method says what it acts on when its type doesn't tell: `Battle::remove_participant`, not
  `Battle::remove`; `Shells::fly` needs no more. One returning a bool reads as a question:
  `is_spotted`, `sees_vehicle`.
- An index or an id says what of: `participant_index`, `vehicle_index`, `target_id`, never `index`,
  `id` or `from`, but in a closure or a loop of a line or two, or as a type's own `id` field. A
  field or variable holding an index ends in `_index`, one holding a bare id in `_id`, so that
  neither is mistaken for the thing itself: `watched_index`, not `watched`.
- Type names must be clear on their own, wherever they're imported: prefix a name that
  could mean something else in this codebase with its domain. `FoliageCrossing`, not
  `Crossing`; `DriveOrder`, not `Order`; `BotTarget`, not `Target`.
- A generic type has the same name everywhere in the app layer: `E` an entity, `C` a component,
  `Model` what may be either, `S` the app's state, `V` a value, `I` an array's item, `A` a method's
  arguments, `R` what a function returns. Beside another one of the same kind, it has a word:
  `Ctx<Me>`, whose functions are given others, `E`; `To`, `Caller`, `Callee`.
- Module names are singular: `map`, not `maps`, as are the names of the types their
  files own (`Map`, `MapRegistry`). `physics` and `ballistics` aren't plurals, and `statics`
  stays, `static` being a keyword.
- Addresses are named after what they point to, without an `_addr` suffix: `--bind`,
  `base_app`, `real_login_app`. Names from APIs we don't own (`peer_addr`,
  `local_addr`) stay.
- A field or argument holding a definition (a `…Def`) ends in `_def`, `_defs` for a
  collection of them: `magazine_def: MagazineDef`, `shot_defs: Vec<ShotDef>`. The same
  goes for descriptors (a `…Descr`, or their bytes) with `_descr` and `_descrs`:
  `vehicle_descr: VehicleDescr`. A field named `def` alone is its owner's own
  definition, as in `DualGun::def`. So a definition is never mistaken for the live
  thing it defines: `shot_def: ShotDef` beside `shot: Shot`.

### Entities

There is no schema module: an entity is defined where its model is. The struct is the entity,
with its methods and properties as constants on it, and says in `register` all that the app
needs to know of it: `RandomQueue` in `random_queue`, `TeamInfo` in `battle::team_info`. Its
components and dicts are in the module of the mechanic they show, too:
`SightPointerComponent` in `battle::detection::scanner`.

- The constants of methods, properties and dict fields are in upper case, as any constant: the
  game's are named after it, `ON_ENQUEUED` for `onEnqueued`, `HEALTH` for `health`; ours, called
  between bases, after what happens: `JOIN`, `BATTLE_CREATED`, the same in lower case on the wire.
- The function called for a method of ours has its name: `.on(Self::JOIN, Self::join)`. That for one
  of the game's says what it does: `.on(Self::VEHICLE_MOVE_WITH, Self::drive)`.
- The constants and functions of an entity, or of a component, are in one `impl` block, the
  constants first. The battle's chat commands alone are apart, in `battle::chat`.
- A component is a struct as well, which the app holds as it does entities. Its constants are of
  `Self`, as an entity's, and its `impl Component<Vehicle>`, right before its `impl`, gives its name
  in the game's files and its `register`. The entity lists those that it may have, in its own
  `register`: `.component::<InfraredScanner>()`. A component that is only for the clients, with
  nothing to be held, is an empty enum: `OwnVehicle`.
- `ctx.add_component` gives the app a component to hold, `ctx.show_component` shows one to the
  clients. `ctx.entity` and `ctx.component` reach what the app holds, one user at a time: who has an
  entity gives its components what they need of it, and they never ask for it themselves.
- A function of a component is registered with `on`, given itself, or with `on_entity`, given its
  entity too: `fn(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>, …)`.
- A mechanic of a battle's vehicles is one type, in its own module, holding all there is to know of
  it. It is its component itself, `InfraredScanner`. When the client has several for it, it is the
  main one, the others being empty enums: `GunHeat`, with `OverheatGunComponent` beside it. It has:
  `appear`, showing its components once its client has the vehicle; `step`,
  given the `VehicleStep`, which shows the clients what changed; and `modify`, for how it changes
  the vehicle's `VehicleModifiers`. The battle, `Vehicle` and `Gun` only call it: none of them
  sets a property of a mechanic's component.
- The app holds a mechanic, a component added as the vehicle is made. What its client asks is a
  function of its own, registered with `on_entity`, acting through `Vehicle::command_component`:
  `InfraredScanner::switch_on`. So is one acting on its gun's shots, `GunPropellant` or
  `GunDualAccuracy`, called in `Vehicle::fire` or `Vehicle::fired`, and its secondary gun: `Gun` knows
  nothing of them.
- Those that decide when the gun fires or how it loads, `GunExtraShotClip`, are held by the app too, and
  lent to the gun for a call, `Vehicle::with_gun`, as its `GunComponents`: a gun has one at most, a
  variant of `GunMechanic`. A test lends it one with no app. What is no component to the clients is none
  here either: `DualGun` and `GunAutoReload` are fields of `Gun`, and `Siege` one of `Vehicle`, which
  `PillboxSiegeComponent` passes its client's keys to.
- A component is never kept while something may ask for it: its guard is dropped before the vehicle's
  `modifiers` are asked again.
- An entity keeps the references of others, never themselves: `Battle` has the `EntityRef` of its
  vehicles, and takes them with `ctx.entities` for as long as it needs them, handing them to its
  functions. A `Vehicle` run by its client gives itself to its battle.
- What an entity is created with, on any base, is its `Data` of the `EntityData` trait, a type
  named `…Data`, `BattleData`, apart from the entity. `load` reads what it needs from it, off the
  app's thread, into its `Loaded`, `LoadedBattle`, and `from_data` makes the entity from that at
  once: it is whole as soon as it exists. One that is made again elsewhere has a `data()` giving
  it back.
- The entity of the accounts, `Account`, the only one of an app that is `from_login`, is an
  `AccountEntity`: `set_account_properties` sets the properties its client is given it with, a virtual
  one included, so that neither `from_data` nor any other function sets them first.
- An entity never moves. As its base drains, `on_drain`, it stays until it ends, destroys
  itself, or creates itself again elsewhere, telling those using it its new reference.
- The context is always an argument, `ctx: &mut Ctx<Self>`, never kept. Code shared by several
  types takes `&mut Ctx<impl Entity<State = BaseState>>`. A function given the context isn't
  also given the entity it is for: that is `ctx.me()`.
- A type of ours of a close name to one of the game's is told apart by its own name:
  `GunMarker` is what the client is sent, `GunAim` is what the physics turns.

```rust
impl RandomQueue {

    /// The player of this account enters the queue, in this vehicle.
    pub const ENTER: ClusterMethod<Self, (EntityRef<Account>, Player, CrewedVehicle, VehicleClass)> = Method::cluster("enter");

    fn enter(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, player: Player, vehicle: CrewedVehicle, class: VehicleClass) {
        …
    }

}
```

### Codec types

A type written by `struct_codec!` or `enum_codec!` has its own call of the macro, never several
types in one call, as in the `element` modules of `wgtk::app`.

### Enums over integers

A value from a closed set, a team, a state, a kind, is an enum in our own model, with
its client integer as its discriminant. It turns into that integer only where it meets
the wire, `team as u8` in an element's field, and back with a `from_wire` there.

```rust
// Not this:
pub team: u8,

// This:
pub team: Team,
```

A set of bit flags is a `bitflags!` type the same way, each flag documented, and its
`.bits()` only at the wire: `VehicleHitFlags`, `MovementFlags`. Counts, limits, timings
and lone values always sent the same stay plain constants.

### Ids

An id with a wrapper type travels as it: `EntityId`, `VehicleId`… in fields, arguments
and return values, never a bare `u32`. Unwrap it (`.0`) only where it meets the wire, in
an element's field say.

```rust
// Not this:
fn splash(&mut self, …) -> io::Result<Vec<(u32, i64)>>

// This:
fn splash(&mut self, …) -> io::Result<Vec<(EntityId, i64)>>
```

### Definitions

Definition types, the `…Def`s read from the game's files and what they hold, derive
`Clone` but never `Copy`: copying one is always a visible `.clone()`.

### Doc comments

Every field has its own doc comment: struct fields, enum variants, and the fields of
components and dicts. Don't share one comment between two fields.

The arguments of an entity's methods have none: the comment on the method's constant says what
they don't tell by their type, ending with their names if the game's are needed to tell them
apart. The constant itself is always on one line, however long:

```rust
/// A shell got to its end, by its id, where its tracer stops.
pub const STOP_TRACER: ClientMethod<Self, (i32, Vec3)> = Method::client("stopTracer");
/// How a command went, by its request id: a result id, and its error text.
/// Its arguments: `request_id`, `result_id`, `error`.
pub const ON_CMD_RESPONSE: ClientMethod<Self, (i16, i16, String)> = Method::client("onCmdResponse");
```

Doc comments (`///`, `//!`) describe what the code is and does now. They never mention
tests, experiments, measurements, or how the code used to be. Keep that evidence in
commit messages, test comments or notes. Stating which protocol or client behaviour the
code follows ("as the captured server does") is fine.

Describe the game's formats, protocol and rules in our own words. Never copy a comment or code from
the game or its engine, nor cite a path of the engine's sources, a line of any, or an address in
the client. Do give the names that the game itself has for what ours matches, `ClientInterface`, or
`MOVEMENT_FLAGS` in `Avatar.pyc`, its scripts being named as it ships them: they are what to search
for once an update changes it.

### Logs

In the apps, `wgtk-login`, `wgtk-wot` and `wgtk-proxy`:

- The subject goes in tracing fields, not the text: `%client`, `entity_id`, `shot`…
- The message is a past-tense sentence of what happened: "Created the avatar".
- Failures are `Failed to <verb> <object>: {e}`, refusals `Refused <what>: <why>`, and
  ignored input `Ignored <what>: <value>`.
- Startup lines are `<Verb> on|to: <value>`, as in "Running on: 0.0.0.0:20017".
- Values follow a colon at the end of the message.

The proxy's per-element protocol trace (`<- Nrl update: …`) keeps its own arrow format,
which `wgtk-proxy replay` reproduces.

## Refactors to come

Older code that breaks the rules above, to be swept through the whole workspace in a
refactor of its own, when asked. Code touched meanwhile is fixed as usual.

- "Bodies of match arms": matches mixing blocks and one-line bodies.
