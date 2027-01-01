# wgtk-wot

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

The base app of a World of Tanks server, a proof of concept: the players' garages and their battles. The entities and
the vehicles are read from your copy of the game at startup.

## Features

- `wgtk-wot base`: the base app
  - Garage
    - Credits, gold, bonds and free experience, a new account having a few credits, and the tech tree's vehicles to buy
    - The client's settings, kept with the account from any computer
    - Friends, each accepting the other, and ignored players
    - A "Server" chat whose commands (`/help`) change the player's password and email, answer those asking to be friends,
      and tell what is kept of the player
  - Battles
    - Random battles between players, on maps drawn at random or chosen (`--map`)
    - Training rooms, with bots
    - Physics of the vehicles, tracked or wheeled
    - Ballistics, armour, ricochets, damage to the modules *(WIP)*, crew injuries, and fires
    - Consumables: repair kits, first aid kits, extinguishers, fuels and crew bonuses, replaced in the garage once the battle is over, the vehicle being locked until then *(WIP)*
    - Equipment: bought, mounted and demounted in the garage, with its effects in battle, and the choice of a slot's category, but not its upgrades *(WIP)*
    - Spotting, through foliage too, shared by radio
    - Mechanics of their own that some vehicles have, autoloaders, dual guns or siege modes say *(WIP)*
    - A place kept for the players who lost their connection
  - Several base apps sharing the players, each replaced by a new build without stopping the server
  - Permissions given to each account, for the commands that cheat or debug
- `wgtk-wot drive`: compare our physics with how a vehicle moved in a battle replay (`.wotreplay`)
- `wgtk-wot spawns`: extract each map's spawn slots from battle replays, as `data/map/spawn_slots.csv` holds them
- [A client mod](mod/wgtk), optional, adding the servers to the login screen and showing what the client doesn't by itself

## Running a server

A server is a login app, [`wgtk-login`](../wgtk-login/README.md), and one or more base apps. They know of each other by
the database they share, `--db`, an SQLite file. `wgtk-run`, of [`wgtk-cli`](../wgtk-cli/README.md), runs them together,
and again from each new build:

```sh
export WGTK_GAME_DIR=<game>
export WGTK_DB=wgtk.sqlite
wgtk-run wgtk-login 'wgtk-wot base --bind 127.0.0.1:20017-20020'
```

[`wgtk-db`](../wgtk-db/README.md) shows that database in a window, where the accounts can be changed, exported and
deleted:

```sh
wgtk-db sqlite
```

The client has to know the server: use the mod, or see `wgtk-wot --help`.

## Personal data

Whoever runs a server for others keeps personal data of them: names, hashed passwords, emails if given, when they were
last connected, what they have in the game and their friends in the database, and names and IP addresses in the logs. In
the European Union the GDPR applies. What we recommend:

- Give the login app a key, `--priv-key-path`: without it, passwords travel readable, which it warns of as it starts.
- Keep the logs for a limited time, 6 months say, and readable by you alone: the apps write them to their output and never
  delete any. `logrotate` does it for files (`monthly`, `rotate 6`), and `MaxRetentionSec=6month` in `journald.conf` for a
  systemd service.
- Do the same with the trace files that each app writes where it is started, `*-trace.jsonl`, replaced at each start.
- Keep the backups of the database private too, and for a limited time. The apps make the database itself readable by
  their user only, on Unix.
- Tell the players whom to ask about their data, with `--privacy-contact` on the base apps: the command `/privacy` of the
  garage's chat shows it, with what is kept of them.
- Answer them with [`wgtk-db`](../wgtk-db/README.md): "Export" writes all that the database has of an account to a file,
  but for the hash of its password and its codes, and "Delete" deletes it. Delete as well the accounts that nobody plays
  anymore, which the window finds by when they were last seen.
