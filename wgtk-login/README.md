# wgtk-login

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

The login app of a server: it logs the clients in, then hands them over to one of its base apps. It knows nothing of the
game they run, only the database they share.

## Features

- Accounts with a password, created at a name's first login
  - Login by name or by email
  - Passwords hashed with Argon2, of a minimum length (`--password-len-min`)
- Logins encrypted with a key of yours (`--priv-key-path`)
- Clients handed over to the least loaded base app
  - A player who lost its connection comes back to its battle

```sh
wgtk-login --bind 0.0.0.0:20016 --priv-key-path login.privkey --db wgtk.sqlite
```

Run it beside one or more base apps, those of [`wgtk-wot`](../wgtk-wot/README.md) say, all given the same `--db`.

## Personal data

It writes the players' names, hashed passwords and emails, if given, in the database, and names and IP addresses in its
logs.

- **Give it a key.** Without one, passwords travel readable, which it warns of as it starts.
- Keep its logs for a limited time, and readable by you alone.

The README of [`wgtk-wot`](../wgtk-wot/README.md#personal-data) has all that we recommend to whoever runs a server.
