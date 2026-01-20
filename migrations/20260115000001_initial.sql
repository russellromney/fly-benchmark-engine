-- Machine pool
CREATE TABLE machines (
    id TEXT PRIMARY KEY,           -- Fly machine ID
    name TEXT NOT NULL,
    region TEXT NOT NULL,
    state TEXT NOT NULL,           -- created, available, leased, stopped
    private_ip TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Index for faster region lookups
CREATE INDEX idx_machines_region ON machines(region);
CREATE INDEX idx_machines_state ON machines(state);

-- Active leases
CREATE TABLE leases (
    id TEXT PRIMARY KEY,           -- lease_<uuid>
    run_id TEXT NOT NULL,
    machine_id TEXT NOT NULL REFERENCES machines(id),
    role TEXT NOT NULL,            -- 'server' or 'client'
    acquired_at TEXT NOT NULL DEFAULT (datetime('now')),
    expires_at TEXT NOT NULL,
    last_heartbeat TEXT,
    UNIQUE(machine_id)             -- One lease per machine
);

-- Index for faster lease lookups
CREATE INDEX idx_leases_run_id ON leases(run_id);
CREATE INDEX idx_leases_expires_at ON leases(expires_at);

-- Benchmark runs
CREATE TABLE runs (
    id TEXT PRIMARY KEY,           -- run_<uuid>
    state TEXT NOT NULL,           -- queued, running, completed, failed
    config TEXT NOT NULL,          -- JSON blob of RunConfig
    result TEXT,                   -- JSON blob of BenchmarkResult
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    started_at TEXT,
    completed_at TEXT
);

-- Index for faster state lookups
CREATE INDEX idx_runs_state ON runs(state);
CREATE INDEX idx_runs_created_at ON runs(created_at);
