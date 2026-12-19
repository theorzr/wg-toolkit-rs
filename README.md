# WG Toolkit
Toolkit crate providing various implementations for codecs distributed by [Wargaming.net](https://wargaming.net/). 
These codecs are part of the Core engine *(previously known as BigWorld)* notably used by 
World of Tanks. This crate also provides an implementation of the network protocol.

## Library
[![Crates.io](https://img.shields.io/crates/v/wg-toolkit?label=wg-toolkit)](https://crates.io/crates/wg-toolkit)
[![docs.rs](https://img.shields.io/docsrs/wg-toolkit)](https://docs.rs/wg-toolkit)

- Packed XML codec
  - Deserialization
  - Serialization
- Tank model codec
  - Deserialization of visual tree
  - Deserialization of vertices/indices
- Compiled space codec *(WIP)*
  - Deserialization of some sections
    - BWTB (header table)
    - BWST (string table)
    - BWT2 (terrain2)
    - BWSG (static geometry)
    - BWCS (compiled space settings)
    - BWAL (asset list)
    - BSMO (static models, with their collision)
    - BSMI (static model instances)
- Resource virtual filesystem (read-only)
  - Package indexing
  - Reading file either from native filesystem or packages
  - Reading directory entries from native filesystem and packages
- Script definitions (entities, interfaces, components, aliases, type system)
  - Loading and parsing the game's own definition files (Packed XML) into a
    programmatic model, no per-game code generation required
  - Dynamic runtime values, including lazy-decoded Python pickle values
  - Dynamic entity/method/property dispatch computed from the loaded model
- Network protocol
  - Packets encoding and decoding *(partial flags support)*
  - Writing and reading elements to and from a bundle of packets
  - Off-channel and channel bundle input and output with reliable support
  - Applications (`app` module), abstracting over the socket server:
    - Login application (server-side)
    - Base application (server-side), with dynamic dispatch against a loaded
      script model
    - Cell application element ids and (partial) codecs, reverse-engineered
      from the live client *(no server implementation yet)*
    - Client application element definitions
    - Login proxy and generic debugging proxy applications, for intercepting,
      forwarding and inspecting traffic without being blocked by the Blowfish
      cipher

## CLI
[![Crates.io](https://img.shields.io/crates/v/wg-toolkit-cli?label=wg-toolkit-cli)](https://crates.io/crates/wg-toolkit-cli)

- Packed XML
  - Deserialization and display
  - Value editing (string, integer, boolean, float)
- Resource virtual filesystem
  - Read file content and copy it to stdout
  - Read directory content with possible configured recursion
  - Mount as a real filesystem via Dokan (Windows, `dokan` feature) or FUSE
    (Unix, `fuse` feature)

## World of Tanks
[![Crates.io](https://img.shields.io/crates/v/wg-toolkit-wot?label=wg-toolkit-wot)](https://crates.io/crates/wg-toolkit-wot)

Server emulator and proxy for World of Tanks, installed as the `wot` binary. The
script model (entities, interfaces, aliases) is loaded dynamically from the game's
own resources at startup.
- `gui`, also run by `wot` alone: a window to set everything up and run it
  - The game's directory, found where it is installed by default
  - The client mod's build and install into the game, and the Python 2.7 its build
    needs (with micromamba)
  - `server`, `dev` or `proxy`, with their main options, their log shown in the window
  - Settings kept between runs; built with the default `gui` feature
- `server`: a proof of concept server, running a login app and a base app
  - Hangar with configurable vehicles (`--give-vehicle`)
  - Battles against bots on a configurable map (`--map`)
- `proxy`: a proxy of the real server, running a login proxy and a base proxy that
  forward and decode the traffic to/from the real login and base apps, for
  debugging and protocol analysis
  - Optional recording of every decrypted base app packet (`--capture`)
- `tool`: work on files offline, `--help` describing each one's output format
  - `tool replay`: decode a recorded capture, logging exactly what the base proxy
    logged live, optionally checking that every decoded element encodes back to the
    captured bytes
  - `tool drive`: extract a vehicle's drive from a game battle replay (`.wotreplay`),
    for the physics' drive harness
  - `tool spawns`: extract each map's spawn slots from game battle replays, as
    `data/spawn_slots.csv` holds them
- `app login|base|proxy`: run each app on its own, base apps (or base proxies)
  linking to a login app which hands its clients over to them

### Quick start
With [Rust](https://rustup.rs/) and Python 3 installed, from the repository:

```sh
cargo run --release -p wg-toolkit-wot
```

The window opens: check the game's directory, click *Install Python 2.7* once (needs
[micromamba](https://mamba.readthedocs.io/)) then *Build and install* for the client
mod, and *Start* the server.

## Contributing guidelines
When contributing to the code base, some rules should be followed:
1. Each major feature should have its own directory module;
2. Each side-feature, used internally by core features should be located under `util` module in its own file module.
3. When working on a custom reader and/or writer, but only implement one of the two, please anticipate how your module would be built with both implemented;
4. Catch all errors and forward them toward the public interface;
5. Custom error types should all be defined using `thiserror::Error` derivation;
6. When working on a custom reader and/or writer that doesn't provide lazy read/write operations, please make simple public functions that directly output, like `from_reader(reader: impl Read)` or `to_writer(writer: impl Write)`.

## Credits
Thanks to SkepticalFox for [wot-space.bin-utils](https://bitbucket.org/SkepticalFox/wot-space.bin-utils/src/master/) python library, which directly inspired this crate.

Thanks to SkaceKamen for [wot-model-converter](https://github.com/SkaceKamen/wot-model-converter) python library, for its open-source work on processed model file format.
