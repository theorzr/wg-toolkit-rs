# WG Toolkit

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

Libraries and programs to read the files of World of Tanks, and to speak its network protocol. The game runs on the Core
engine, previously known as BigWorld.

## Crates

Each has its own README, listing its features.

| Crate | What it is |
|---|---|
| [`wgtk`](wgtk/README.md) | The library: file formats, network protocol, and the apps of a server |
| [`wgtk-cli`](wgtk-cli/README.md) | Small command line tools reading the game's files |
| [`wgtk-login`](wgtk-login/README.md) | The login app of a server, whatever its game |
| [`wgtk-wot`](wgtk-wot/README.md) | The base app of a World of Tanks server, and the client mod that goes with it |
| [`wgtk-db`](wgtk-db/README.md) | A window to look at a server's database and manage its accounts |
| [`wgtk-proxy`](wgtk-proxy/README.md) | A proxy showing what a client and its server exchange |

To run a server, start with [`wgtk-wot`](wgtk-wot/README.md).

## Environment variables

They save giving the same options to each program. An option given on the command line comes first. The
database has no default: each program needs one or the other.

| Variable | Option | What it is | Read by |
|---|---|---|---|
| `WGTK_DB` | `--db`, the file of `wgtk-db sqlite` | The database that the apps of a server share | `wgtk-login`, `wgtk-wot base`, `wgtk-db` |
| `WGTK_GAME_DIR` | `--game-dir` | The game's directory | `wgtk-wot`, `wgtk-proxy` |
| `WGTK_PROXY_NAMES` | `--names` | The file of the names that a game gives its requests | `wgtk-proxy` |
| `WGTK_LOG` | | What is logged to the console, `debug` or `info,wgtk::net=trace` say, `info` by default | `wgtk-login`, `wgtk-wot base`, `wgtk-proxy`, `wgtk-run` |

## Personal data

Whoever runs a server for others keeps personal data of its players, and in the European Union the GDPR applies to them.
The README of [`wgtk-wot`](wgtk-wot/README.md#personal-data) tells what is kept, and what we recommend. The project itself
collects nothing: no program here sends anything to us.

## Credits

Thanks to SkepticalFox for [wot-space.bin-utils](https://bitbucket.org/SkepticalFox/wot-space.bin-utils/src/master/)
python library, which directly inspired this project.

Thanks to SkaceKamen for [wot-model-converter](https://github.com/SkaceKamen/wot-model-converter) python library, for its
open-source work on processed model file format.

## License

[MIT](LICENSE)
