# wgtk-cli

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

Small command line tools, each a program of its own, mostly to read the game's files. They can be piped together: they
read their standard input when given no file, and print for other programs unless on a terminal, or as told by `--human`.

## Features

- `wgtk-pxml`: packed XML, the format of most of the game's definitions
  - Deserialization and display
  - Value editing (string, integer, boolean, float)
  - Conversion to plain XML
- `wgtk-res`: the game's resources, packaged or not, as a single filesystem
  - Read file content and copy it to stdout
  - Read directory content with possible configured recursion
  - Copy files and directories
  - Mount as a real filesystem via Dokan (Windows, `dokan` feature) or FUSE (Unix, `fuse` feature)
- `wgtk-space`: compiled spaces, `space.bin`
  - List their sections, strings and static models
  - Walk the vectors of a section
- `wgtk-havok`: Havok tagfiles, the collision models
  - List their types, and print their objects
  - Print them as a collision model
- `wgtk-run`: programs run together, the apps of a server say
  - Start each again from its new builds, the old one stopping once the new one is there
  - Run several of the same

```sh
wgtk-res <game>/res read scripts/arena_defs/_list_.xml | wgtk-pxml
wgtk-run wgtk-login 'wgtk-wot base --bind 127.0.0.1:20017-20020'
```

## Personal data

These tools keep nothing and send nothing. `wgtk-run` shows the logs of the apps it runs, which have names and IP
addresses of players: see the README of [`wgtk-wot`](../wgtk-wot/README.md#personal-data).
