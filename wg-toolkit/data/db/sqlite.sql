-- The tables of `SqliteDatabase`, as statements run in order, each once: see its `open`.
-- A statement never changes once released: another one, at the end, alters what it made.
-- Nothing here is ever removed or renamed, as a game's own queries may read it.

-- The bases of the cluster, those gone without leaving kept for a while.
CREATE TABLE bases (
    -- Never given again.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Where the other bases reach it, as `ip:port`.
    peer_addr TEXT NOT NULL,
    -- How busy it is, above 1 when it is late.
    load REAL NOT NULL,
    -- Its number of players.
    players INTEGER NOT NULL,
    -- Whether it takes nothing new, 0 or 1.
    draining INTEGER NOT NULL,
    -- Until when it is alive, unless it renews it, in milliseconds since 1970: past it, all
    -- it hosts is lost.
    alive_until INTEGER NOT NULL
);

-- The globals, each on a base.
CREATE TABLE globals (
    -- Unique in the cluster.
    name TEXT PRIMARY KEY,
    -- The base hosting it, if still alive.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE
) WITHOUT ROWID;

-- The connected clients, each on a base.
CREATE TABLE clients (
    -- The game's own id of its account.
    account_id INTEGER PRIMARY KEY,
    -- The base it is on, if still alive.
    base_id INTEGER NOT NULL REFERENCES bases (id) ON DELETE CASCADE
);

-- Deleting a base looks for its globals.
CREATE INDEX globals_base ON globals (base_id);

-- Deleting a base looks for its clients.
CREATE INDEX clients_base ON clients (base_id);
