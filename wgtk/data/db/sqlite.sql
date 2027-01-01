-- The tables of `SqliteDatabase`, as statements run in order, each once: see its `open`.
-- A statement never changes once released: another one, at the end, alters what it made.
-- Nothing here is ever removed or renamed, as a game's own queries may read it.

-- -- Bases --

-- The bases of the cluster. One whose lease ended stays here, as it may join again, and is only
-- deleted when it leaves.
CREATE TABLE bases (
    -- Never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- The addresses its clients are told, by their network, as `network/prefix=ip:port`,
    -- separated by spaces, one of them for every client: `0.0.0.0/0`.
    publish_addrs TEXT NOT NULL,
    -- Where the other bases reach it, on their private network, as `ip:port`.
    peer_addr TEXT NOT NULL,
    -- The version of what it tells the others, all alive being of the same.
    version INTEGER NOT NULL,
    -- How busy it is, above 1 when it is late.
    load REAL NOT NULL DEFAULT 0,
    -- Its number of players.
    players INTEGER NOT NULL DEFAULT 0,
    -- Whether it takes nothing new, 0 or 1.
    draining INTEGER NOT NULL DEFAULT 0,
    -- How many times it joined, again each time its lease ended.
    joins INTEGER NOT NULL,
    -- The id of the next entity that is created on it from anywhere, or is the only one of its type.
    next_entity_id INTEGER NOT NULL,
    -- Until when it is alive, unless it renews it, in milliseconds since 1970: past it, all
    -- it hosts is lost.
    alive_until INTEGER NOT NULL
);

-- How busy the bases were, one row each time one renews its lease, for a day. Those of a base
-- stay once it left. Its key is its order: by time first, the last ones are read, and the oldest
-- deleted, without looking at the others.
CREATE TABLE base_loads (
    -- When, in milliseconds since 1970.
    at INTEGER NOT NULL,
    -- The base, maybe no longer in `bases`.
    base_id INTEGER NOT NULL,
    -- How busy it was, above 1 when it was late.
    load REAL NOT NULL,
    -- Its number of players.
    players INTEGER NOT NULL,
    PRIMARY KEY (at, base_id)
) WITHOUT ROWID;

-- -- Entities --

-- The entities found by their type, being the only ones of it, each on a base. The others are
-- only known by those told of them, and are not here.
CREATE TABLE entities (
    -- Its type, as `RandomQueue`.
    type TEXT PRIMARY KEY,
    -- The base hosting it, if still alive.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE,
    -- Its id there.
    entity_id INTEGER NOT NULL
);

-- Deleting a base looks for its entities.
CREATE INDEX entities_base ON entities (base_id);

-- -- Accounts --

-- The accounts the clients log in to.
CREATE TABLE accounts (
    -- Never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Unique whatever its case, so that no player passes for another.
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- The hash of the password, with its salt and how it was made, in PHC format.
    password_hash TEXT NOT NULL,
    -- Its email, null without one, unique whatever its case, to log in with it.
    email TEXT UNIQUE COLLATE NOCASE,
    -- Whether its player confirmed that this email is theirs, 0 or 1.
    email_confirmed INTEGER NOT NULL DEFAULT 0,
    -- When its player was last connected, in milliseconds since 1970: as they logged in, then as they left. Null
    -- if they never got to a base. It is for finding the accounts nobody plays anymore.
    last_seen_at INTEGER
);

-- What each account may do besides playing, a row for each of its permissions, none for most.
CREATE TABLE account_permissions (
    -- The account, which has it from its next login.
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    -- The permission, words separated by dots, whose names are the game's: `battle.debug`. `battle.*` gives
    -- all those starting with `battle.`, and `*` all of them:
    --     INSERT INTO account_permissions SELECT id, '*' FROM accounts WHERE name = 'Theo';
    permission TEXT NOT NULL,
    PRIMARY KEY (account_id, permission)
) WITHOUT ROWID;

-- The emails to be confirmed, one at most for each account.
CREATE TABLE email_confirmations (
    -- The account that gets the email once confirmed.
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    -- The email, which the account may not have until then.
    email TEXT NOT NULL,
    -- The code sent to it, which its player gives back.
    code TEXT NOT NULL,
    -- When the code is no longer accepted, in milliseconds since 1970.
    expires_at INTEGER NOT NULL
);

-- The clients on their way from the login app to a base.
CREATE TABLE logins (
    -- The key the client logs in to its base with.
    login_key INTEGER PRIMARY KEY,
    -- The IP it is to come from.
    client_ip TEXT NOT NULL,
    -- The key its channel with its base is encrypted with.
    blowfish_key BLOB NOT NULL,
    -- What the program needs to know of it, as it encodes it.
    data BLOB NOT NULL,
    -- When it is no longer awaited, in milliseconds since 1970.
    expires_at INTEGER NOT NULL
);

-- Where each account is being played: one row for each connected client, and for each disconnected
-- one whose entity is waiting for it to come back.
CREATE TABLE clients (
    -- The account that the client logged in to.
    account_id INTEGER PRIMARY KEY,
    -- The base that the client is on, or was on when it disconnected. It may be dead.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE,
    -- The entity that the client plays on that base, when it isn't its account's own: its avatar in a
    -- battle, for example. Null when it plays its account's entity, in the garage.
    --
    -- It stays set after the client disconnects, for as long as the entity exists: the next login to
    -- the account is sent to this base, to play that entity again.
    entity_id INTEGER
);

-- Deleting a base looks for its clients.
CREATE INDEX clients_base ON clients (base_id);
