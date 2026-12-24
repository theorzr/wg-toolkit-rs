-- The tables of a new database, see `database.rs`, whose `SCHEMA_VERSION` is their version.

-- The players' accounts.
CREATE TABLE accounts (
    -- The client's `databaseID`, never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Unique whatever its case, so that no player passes for another.
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- The hash of the password, with its salt and how it was made, in PHC format.
    password_hash TEXT NOT NULL,
    -- What the player is on the server: `player` or `dev`.
    role TEXT NOT NULL
);
