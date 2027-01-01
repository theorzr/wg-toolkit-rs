# wgtk

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

The library that the other crates are built on: codecs for the file formats of the Core engine, previously known as
BigWorld, which World of Tanks runs on, its network protocol, and the apps of a server.

## Features

- Packed XML codec
  - Deserialization
  - Serialization
- Tank model codec
  - Deserialization of visual tree
  - Deserialization of vertices/indices
- Havok tagfile codec, for the collision models
  - Deserialization of types, objects and meshes
- Compiled space codec *(WIP)*
  - Deserialization of some sections
    - BWTB (header table)
    - BWST (string table)
    - BWT2 (terrain2)
    - BWSG (static geometry)
    - BWCS (compiled space settings)
    - BWAL (asset list)
    - BWWA (water)
    - BSMO (static models, with their collision)
    - BSMI (static model instances)
    - SpTr and WGDE (trees and destructibles)
- Resource virtual filesystem (read-only)
  - Package indexing
  - Reading file either from native filesystem or packages
  - Reading directory entries from native filesystem and packages
- Battle replays
  - Deserialization of their description and records
- Python pickles
  - Deserialization and serialization, without running any code
- Script definitions (entities, interfaces, components, aliases, type system)
  - Loading and parsing the game's own definition files (Packed XML) into a programmatic model, no per-game code
    generation required
  - Dynamic runtime values, including lazy-decoded Python pickle values
  - Dynamic entity/method/property dispatch computed from the loaded model
- Network protocol
  - Packets encoding and decoding *(partial flags support)*
  - Writing and reading elements to and from a bundle of packets
  - Off-channel and channel bundle input and output with reliable support
- Applications (`app` module), abstracting over the socket server
  - Login application (server-side)
  - Base application (server-side), with dynamic dispatch against a loaded script model, several making a cluster
  - Database that the applications of a cluster share, in memory or in an SQLite file
  - Cell application element ids and (partial) codecs *(no server implementation yet)*
  - Client application element definitions
  - Login proxy and generic debugging proxy applications, for intercepting, forwarding and inspecting traffic

## Cargo features

- `sqlite`: the database of a cluster in an SQLite file, not enabled by default

## Personal data

The library sends nothing anywhere by itself. The database of a cluster holds its players' names, hashed passwords, emails
if given, permissions and when they were last seen. It can export and delete all that it has of an account. A game's own
tables are included as long as they follow the rules told in the documentation of `SqliteDatabase`.
