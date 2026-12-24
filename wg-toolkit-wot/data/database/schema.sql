-- The database's tables, beside those of the cluster itself, as statements run in order,
-- each once: a new database runs them all, an older one those added since. A statement never
-- changes once released, its comments aside: another one, at the end, does what is needed,
-- `ALTER TABLE` say.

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
    role TEXT NOT NULL DEFAULT 'player',
    -- Its money: a new account has plenty, to buy its first vehicles.
    credits INTEGER NOT NULL DEFAULT 100000000 CHECK (credits >= 0),
    gold INTEGER NOT NULL DEFAULT 1000000 CHECK (gold >= 0)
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

-- The vehicles of each account.
CREATE TABLE vehicles (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The vehicle's inventory id, from 1 for each account.
    id INTEGER NOT NULL,
    -- Its compact descriptor: its type and modules.
    descr BLOB NOT NULL,
    -- How many places its crew has.
    crew_places INTEGER NOT NULL,
    PRIMARY KEY (account_id, id)
) WITHOUT ROWID;

-- The shells of each account, held by a vehicle or in the depot.
CREATE TABLE shells (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- Its integer compact descriptor: which shell it is.
    descr INTEGER NOT NULL,
    -- How many of it, 0 for one its vehicle has none left of.
    count INTEGER NOT NULL CHECK (count >= 0),
    -- The inventory id of the vehicle holding them, null in the depot.
    vehicle_id INTEGER,
    -- Which of its vehicle's shells it is, from 0, null in the depot.
    place INTEGER,
    UNIQUE (account_id, vehicle_id, place),
    FOREIGN KEY (account_id, vehicle_id) REFERENCES vehicles (account_id, id),
    CHECK ((vehicle_id IS NULL) = (place IS NULL))
);

-- The depot counts each shell once.
CREATE UNIQUE INDEX depot_shells ON shells (account_id, descr) WHERE vehicle_id IS NULL;

-- The tankmen of each account, in a vehicle's crew or in the barracks.
CREATE TABLE tankmen (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The tankman's inventory id, from 1 for each account.
    id INTEGER NOT NULL,
    -- Its compact descriptor: who it is, its role and its skills.
    descr BLOB NOT NULL,
    -- The inventory id of its vehicle, null in the barracks.
    vehicle_id INTEGER,
    -- Its place in the vehicle's crew, from 0, null in the barracks.
    place INTEGER,
    PRIMARY KEY (account_id, id),
    UNIQUE (account_id, vehicle_id, place),
    FOREIGN KEY (account_id, vehicle_id) REFERENCES vehicles (account_id, id),
    CHECK ((vehicle_id IS NULL) = (place IS NULL))
) WITHOUT ROWID;
