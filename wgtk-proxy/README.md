# wgtk-proxy

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

A proxy between a client and its real server: it forwards what they exchange, decodes it and logs it, for debugging and
protocol analysis.

It knows no game by itself. The entities are read from the game's own definitions at startup, and a file can name its
requests (`--names`). That of World of Tanks is [`names.csv`](../wgtk-wot/data/proxy/names.csv).

## Features

- `wgtk-proxy run`: run the proxy
  - Forward the clients to the real login app, then to their real base app
  - Decode and log every element exchanged, with its entity, method and arguments
  - Follow each request to its answer, with the time it took (`--names`)
  - Record every decrypted base app packet (`--capture`)
- `wgtk-proxy replay`: decode a recorded capture
  - Log exactly what the proxy logged live
  - Check that every decoded element encodes back to the captured bytes (`--round-trip`)

```sh
wgtk-proxy --game-dir <game> --names names.csv run --real-login-app <address> --capture session.wgcap
wgtk-proxy --game-dir <game> --names names.csv replay session.wgcap
```

Playing through a proxy may be against the terms of the server you connect to. Check them first, and only use it with
accounts of your own.

## Personal data

The logs, the trace files and the captures hold all that the session exchanged: the account's details, and the names and
messages of the other players met. Keep them private, don't publish them as they are, and delete those you no longer need.
The proxy sends nothing anywhere but to the real server and the client.
