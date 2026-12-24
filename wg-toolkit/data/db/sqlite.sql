-- The tables of `SqliteDatabase`, as statements run in order, each once: see its `open`.
-- A statement never changes once released: another one, at the end, alters what it made.
-- Nothing here is ever removed or renamed, as a game's own queries may read it.

-- The bases of the cluster, those gone without leaving kept for a while.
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
    -- Until when it is alive, unless it renews it, in milliseconds since 1970: past it, all
    -- it hosts is lost.
    alive_until INTEGER NOT NULL
);

-- The globals, each on a base.
CREATE TABLE globals (
    -- Never given again, the same as it moves to another base.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Unique in the cluster.
    name TEXT NOT NULL UNIQUE,
    -- The base hosting it, if still alive.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE
);

-- The connected clients, each on a base.
CREATE TABLE clients (
    -- Its account.
    account_id INTEGER PRIMARY KEY,
    -- The base it is on, if still alive.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE
);

-- Deleting a base looks for its globals.
CREATE INDEX globals_base ON globals (base_id);

-- Deleting a base looks for its clients.
CREATE INDEX clients_base ON clients (base_id);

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

-- The accounts the clients log in to.
CREATE TABLE accounts (
    -- Never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Unique whatever its case, so that no player passes for another.
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- The hash of the password, with its salt and how it was made, in PHC format.
    password_hash TEXT NOT NULL,
    -- What it may do, `default` or `admin`, from its next login:
    --     UPDATE accounts SET role = 'admin' WHERE name = 'Theo';
    role TEXT NOT NULL DEFAULT 'default'
);
