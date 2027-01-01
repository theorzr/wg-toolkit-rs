# wgtk-db

> **This is an unofficial project.** It is neither made, endorsed nor supported by Wargaming.net. World of Tanks,
> Wargaming.net and BigWorld are trademarks of their respective owners. No file of the game is distributed with it: you
> need your own copy of the game to use it.

A window showing the database that the apps of a server share, to follow how it goes and to manage its accounts.

## Features

- Base apps of the server, with graphs of their loads
- Entities that the whole server shares
- Accounts
  - Search by name, by email, or by how long ago they were last seen
  - Change their name, email and permissions
  - Reset a password to a random one
  - Export all that is kept of an account, or delete it

```sh
wgtk-db sqlite wgtk.sqlite
```

It reads the database every second, and the apps may run meanwhile. There is no password to open it: whoever can read
the file can change its accounts.

## Personal data

The window shows the players' names, emails and when they were last seen. It is also what you answer them with:

- "Export" writes all that the database has of an account to a file, but for the hash of its password and its codes. Send
  it to that player only, then delete it.
- "Delete" deletes the account and all that is kept of it.
- Delete the accounts nobody plays anymore as well, which it finds by when they were last seen.
