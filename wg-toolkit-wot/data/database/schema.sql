-- The database's tables, a section for each of its versions, see `SCHEMA` in `database.rs`:
-- a new database runs them all, an older one those after its own version. A section never
-- changes once released: another one after it does what is needed, `ALTER TABLE` say.

-- Version 1

-- The players' accounts.
CREATE TABLE accounts (
    -- The client's `databaseID`, never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Unique whatever its case, so that no player passes for another.
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- The hash of the password, with its salt and how it was made, in PHC format.
    password_hash TEXT NOT NULL,
    -- What the player is on the server, `player` or `dev`, only ever changed by hand here:
    --     UPDATE accounts SET role = 'dev' WHERE name = 'Theo';
    -- It counts from the player's next login.
    role TEXT NOT NULL DEFAULT 'player'
);

-- The settings each player's client keeps on the server, its `intUserSettings`.
CREATE TABLE settings (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- Which setting it is, by the client's own numbers.
    key INTEGER NOT NULL,
    -- Its value, which only the client understands.
    value INTEGER NOT NULL,
    PRIMARY KEY (account_id, key)
) WITHOUT ROWID;
