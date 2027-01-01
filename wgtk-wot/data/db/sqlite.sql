-- The database's tables, beside those of the cluster itself, its accounts among them, as statements run in order,
-- each once: a new database runs them all, an older one those added since. A statement never
-- changes once released, its comments aside: another one, at the end, does what is needed,
-- `ALTER TABLE` say.

-- What each account's player owns that can be counted, added as it first logs in to a base app.
CREATE TABLE garages (
    -- The account it is of.
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    -- Its credits: a new account has a few, for its first vehicle, and none of the rest.
    credits INTEGER NOT NULL DEFAULT 10000 CHECK (credits >= 0),
    -- Its gold.
    gold INTEGER NOT NULL DEFAULT 0 CHECK (gold >= 0),
    -- Its bonds, which the game calls `crystal`.
    bonds INTEGER NOT NULL DEFAULT 0 CHECK (bonds >= 0),
    -- Its free experience.
    free_xp INTEGER NOT NULL DEFAULT 0 CHECK (free_xp >= 0)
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
    -- Its compact descriptor: its type, its modules and the optional devices mounted on it, which are in no other table.
    descr BLOB NOT NULL,
    -- How many places its crew has.
    crew_places INTEGER NOT NULL,
    -- The slot for optional devices that its player chose for it, by its number in the game's files: 2 mobility, 3 stealth,
    -- 4 firepower, 5 survivability. Null if none is.
    chosen_slot_id INTEGER,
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

-- The friends, one row for the two of them. Once one of them ends it, or refuses it, the row is of the other one alone,
-- who still has it as a friend: it goes when that one ends it too, and is accepted again if the first one comes back.
CREATE TABLE friendships (
    -- The account that asked, or the one that didn't end it.
    asking_account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The account that was asked, or the one that ended it, another one.
    asked_account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- What the one asked says: 0 nothing yet, 1 it accepted, 2 it refused or ended it, and isn't asked again.
    status INTEGER NOT NULL DEFAULT 0 CHECK (status IN (0, 1, 2)),
    PRIMARY KEY (asking_account_id, asked_account_id),
    CHECK (asked_account_id <> asking_account_id)
) WITHOUT ROWID;

-- Two accounts have a single friendship, whichever asked.
CREATE UNIQUE INDEX friendships_pair ON friendships (
    min(asking_account_id, asked_account_id),
    max(asking_account_id, asked_account_id)
);

-- An account looks for those that asked it.
CREATE INDEX friendships_asked ON friendships (asked_account_id);

-- The players each account ignores, who aren't told: it sees neither their messages nor their requests to be friends.
CREATE TABLE ignores (
    -- The account ignoring.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The account it ignores, another one.
    ignored_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    PRIMARY KEY (account_id, ignored_id),
    CHECK (ignored_id <> account_id)
) WITHOUT ROWID;

-- Deleting an account looks for those ignoring it.
CREATE INDEX ignores_ignored ON ignores (ignored_id);

-- The consumables of each account, held by a vehicle or in the depot.
CREATE TABLE consumables (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- Its integer compact descriptor: which consumable it is.
    descr INTEGER NOT NULL,
    -- How many of it, one at most in a vehicle, 0 for one that it used up and its player still wants there.
    count INTEGER NOT NULL CHECK (count >= 0),
    -- The inventory id of the vehicle holding it, null in the depot.
    vehicle_id INTEGER,
    -- Its place in its vehicle, from 0, null in the depot.
    place INTEGER,
    UNIQUE (account_id, vehicle_id, place),
    FOREIGN KEY (account_id, vehicle_id) REFERENCES vehicles (account_id, id),
    CHECK ((vehicle_id IS NULL) = (place IS NULL)),
    CHECK (vehicle_id IS NULL OR count <= 1)
);

-- The depot counts each consumable once.
CREATE UNIQUE INDEX depot_consumables ON consumables (account_id, descr) WHERE vehicle_id IS NULL;

-- The vehicles in a battle, until it is over, even if their player left it: they can't be changed nor fight another one.
CREATE TABLE battle_vehicles (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The vehicle's inventory id.
    vehicle_id INTEGER NOT NULL,
    -- The base hosting the battle. It may be dead, its battles being lost then.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE,
    -- The battle's entity there.
    entity_id INTEGER NOT NULL,
    PRIMARY KEY (account_id, vehicle_id),
    FOREIGN KEY (account_id, vehicle_id) REFERENCES vehicles (account_id, id)
) WITHOUT ROWID;

-- A battle that is over looks for its vehicles, and deleting a base for those of its battles.
CREATE INDEX battle_vehicles_battle ON battle_vehicles (base_id, entity_id);

-- The optional devices of each account in the depot only. Those mounted on a vehicle aren't here: the game has a place for
-- them in the vehicle's compact descriptor, see vehicles.descr.
CREATE TABLE devices (
    -- The account they are of.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- Its integer compact descriptor: which device it is.
    descr INTEGER NOT NULL,
    -- How many of it.
    count INTEGER NOT NULL CHECK (count > 0),
    PRIMARY KEY (account_id, descr)
) WITHOUT ROWID;
