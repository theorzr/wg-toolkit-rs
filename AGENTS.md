# Code style

The formatting and code conventions of this workspace (`wg-toolkit`, the library, and
`wg-toolkit-wot`, the CLI and World of Tanks server). Follow them in every change, tests
included. Code that predates a rule is fixed when touched, or when asked.

## Layout

### Imports

Groups separated by a blank line, in this order:

1. `std`
2. external crates (`glam`, `tracing`, `blowfish`…)
3. `wgtk` (from `wg-toolkit-wot`)
4. `crate::`
5. `super::` and sibling modules

Within a group, sort by line length, longest first, like a staircase. Multi-line `{…}`
imports come first in their group. Never append a new `use` at the end of a group:
re-sort it. Module declarations (`mod x;`) go before the imports.

```rust
use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3A, Vec3};

use crate::base::ballistics::impact::{self, Indication};
use crate::base::physics::{VehicleId, World};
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
where it comes from ("Our choice", or the client source it is from).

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
  mechanic's part. Each mechanic's part is its own `if let Some(x) = &mut self.x { … }`
  block, and mechanics replacing each other an `if … else if … else` chain, so that a
  mechanic added later still runs after them. Give such a function what the mechanics
  need to decide for themselves (the `Shot` that pierced, not a pre-checked call).
  Refusing the whole call (the gun can't fire now) may still return early, as a guard
  at the top; a function of one mechanic's own (`Gun::surge`, `step_scanner`) may
  return early as it likes.

```rust
// Not this:
pub fn pierced(&mut self, now: f64) {
    let Some(chargeable_burst) = &mut self.chargeable_burst else { return };
    if !chargeable_burst.pierced(burst_size) {
        return;
    }
    …
}

// This:
pub fn pierced(&mut self, shot: &Shot, now: f64) {
    let burst_charged = self.chargeable_burst
        .as_mut()
        .filter(|_| shot.charges_burst)
        .is_some_and(|chargeable_burst| chargeable_burst.pierced(burst_size));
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
- Inside a private module, declare items plain `pub`. Use `pub(crate)` only for items of
  public modules that must stay inside the crate.
- Keep the fields of the types holding the app's state private, `BaseServer`, `Battle`,
  `Map`…, read through getters named after them: `map.def()`, `spawn_slot.position()`.
  Plain data, such as what a codec reads and writes, may have public fields. What is kept per team, per kind…, is asked by that enum rather
  than indexed from outside: `map.spawn_slots(team)`, not `map.spawn_slots[team.index()]`.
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
- Type names must be clear on their own, wherever they're imported: prefix a name that
  could mean something else in this codebase with its domain. `FoliageCrossing`, not
  `Crossing`; `DriveOrder`, not `Order`; `BotTarget`, not `Target`.
- Module names are singular: `map`, not `maps`, as are the names of the types their
  files own (`Map`, `MapRegistry`).
- Addresses are named after what they point to, without an `_addr` suffix: `--bind`,
  `base_app`, `real_login_app`. Names from APIs we don't own (`peer_addr`,
  `local_addr`) stay.
- A field or argument holding a definition (a `…Def`) ends in `_def`, `_defs` for a
  collection of them: `magazine_def: MagazineDef`, `shot_defs: Vec<ShotDef>`. The same
  goes for descriptors (a `…Descr`, or their bytes) with `_descr` and `_descrs`:
  `vehicle_descr: VehicleDescr`. A field named `def` alone is its owner's own
  definition, as in `DualGun::def`. So a definition is never mistaken for the live
  thing it defines: `shot_def: ShotDef` beside `shot: Shot`.

### Schema types

The game's schema types, its entities, components and dicts (`res::schema`), are
always written `schema::Name`, never imported by name: `use crate::res::schema;`, then
`schema::GunMarker`, `schema::OwnVehicle`. What the clients see is then obvious where it
is used, and never mistaken for our own model's type of a close name.

```rust
// Not this:
use crate::res::schema::{GunMarker, OwnVehicle};

// This:
use crate::res::schema;
```

What base apps tell each other is at the end of the same module, apart from the `cluster`
section of `Account`. The `…State` structs there are apart from the types a base app works
with, which turn into them and back: `state()` and `from_state()`.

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
schema components and dicts. Don't share one comment between two fields.

The arguments of a schema's methods have none, those of its `cluster` section included: the
method's own comment says what its arguments don't tell by their name and type.

```rust
/// A player enters the queue, to fight in the vehicle of this inventory id.
fn enqueue(account_id: AccountId, vehicle_id: i64, vehicle_class: VehicleClass);
```

Doc comments (`///`, `//!`) describe what the code is and does now. They never mention
tests, experiments, measurements, or how the code used to be. Keep that evidence in
commit messages, test comments or notes. Stating which protocol or client behaviour the
code follows ("as the captured server does") is fine.

### Logs

In `wg-toolkit-wot`:

- The subject goes in tracing fields, not the text: `%client`, `entity_id`, `shot`…
- The message is a past-tense sentence of what happened: "Created the avatar".
- Failures are `Failed to <verb> <object>: {e}`, refusals `Refused <what>: <why>`, and
  ignored input `Ignored <what>: <value>`.
- Startup lines are `<Verb> on|to: <value>`, as in "Running on: 0.0.0.0:20017".
- Values follow a colon at the end of the message.

The proxy's per-element protocol trace (`<- Nrl update: …`) keeps its own arrow format,
which `wot tool replay` reproduces.

## Refactors to come

Older code that breaks the rules above, to be swept through the whole workspace in a
refactor of its own, when asked. Code touched meanwhile is fixed as usual.

None for now.
