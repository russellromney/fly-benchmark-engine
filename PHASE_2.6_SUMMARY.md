# Phase 2.6: Run-Based Lease System - Implementation Summary

**Status:** Foundation Complete ✅
**Date:** 2026-01-15

## What Was Accomplished

Phase 2.6 adds a run-based lease system that enables **parallel benchmark runs with isolated machine groups**. Previously, only one benchmark could run at a time. Now multiple developers or CI jobs can run benchmarks concurrently by allocating different machines through a lease system.

### Core Components Implemented

#### 1. Database Layer (Phase 2.6a ✅)
- **SQLite with sqlx**: Async database operations integrated with tokio
- **Automatic migrations**: Schema version management via `sqlx::migrate!`
- **Three core tables**:
  - `machines`: Pool machine registry with id, name, region, state
  - `leases`: Active machine allocations with run_id, role, TTL, heartbeat
  - `runs`: Benchmark run tracking with state, config JSON, results JSON

**Files:**
- [migrations/20260115000001_initial.sql](migrations/20260115000001_initial.sql) - Schema definition
- [src/pool/database.rs](src/pool/database.rs) - Database connection pool (93 lines, 3 tests)

#### 2. Lease Manager (Phase 2.6b ✅)
Manages machine allocation for concurrent benchmark runs:
- **acquire()**: Lease machines by region with configurable TTL
- **renew()**: Extend lease expiration with heartbeat
- **release()**: Free machines when run completes
- **cleanup_expired()**: Automatic reclamation of expired leases

**Files:**
- [src/pool/lease.rs](src/pool/lease.rs) - LeaseManager implementation (454 lines, 3 tests)

**Key features:**
- Transaction-based allocation (all-or-nothing)
- Per-machine locking (unique constraint)
- Background cleanup task (30-second interval)

#### 3. Run Queue (Phase 2.6c ✅)
Async job queue for benchmark runs:
- **submit()**: Queue new run, returns run_id immediately
- **get_status()**: Query run state (queued → running → completed/failed)
- **get_result()**: Fetch BenchmarkResult when complete
- **list_runs()**: View all runs with pagination
- **cancel()**: Stop queued or running benchmarks

**Files:**
- [src/pool/run_queue.rs](src/pool/run_queue.rs) - RunQueue implementation (367 lines, 3 tests)

**State machine:**
```
submit() → queued → [processor] → running → completed
                                          ↘ failed
```

#### 4. REST API (Phase 2.6d ✅)
Complete HTTP API for run management:

**Orchestrator Server V2:**
- [src/client/server.rs](src/client/server.rs):run_orchestrator_server_v2() - Main server (355 lines)
- Database initialization with automatic migrations
- Background lease cleanup task

**Endpoints:**
```
POST   /runs           Submit new run to queue
GET    /runs           List all runs (paginated)
GET    /runs/:id       Get run status
GET    /runs/:id/result Get run result
DELETE /runs/:id       Cancel run
GET    /machines       List pool machines
GET    /leases         List active leases
GET    /health         Health check
GET    /status         Orchestrator status
```

**Protocol types:** [src/client/protocol.rs](src/client/protocol.rs:355-452)
- SubmitRunRequest / SubmitRunResponse
- ListRunsResponse / RunStatusInfo
- GetRunStatusResponse / GetRunResultResponse
- ListMachinesResponse / MachineInfo
- ListLeasesResponse / LeaseInfo

#### 5. Infrastructure Updates
**Dockerfile:**
- Added `/data` volume mount for persistent SQLite database
- Migrations copied to runtime image
- Automatic schema setup on first run

**Module structure:**
- [src/pool/mod.rs](src/pool/mod.rs) - Exported new public APIs
- [src/client/mod.rs](src/client/mod.rs) - Exported v2 server function

## Test Coverage

All 55 tests passing (100% pass rate):
- **Database tests** (3): In-memory DB, query execution, stats
- **LeaseManager tests** (3): Acquire/release, renewal, expiry cleanup
- **RunQueue tests** (3): Submit/status, list, cancel
- **Existing tests** (46): All previous functionality intact

**Command:**
```bash
cargo test --lib
# test result: ok. 55 passed; 0 failed; 0 ignored
```

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    Orchestrator (on Fly.io)                     │
│  ┌────────────┐  ┌──────────────┐  ┌────────────┐              │
│  │  SQLite DB │◄─│ LeaseManager │◄─│  RunQueue  │              │
│  │ /data/*.db │  │              │  │            │              │
│  └────────────┘  └──────────────┘  └────────────┘              │
│         │              │                   │                    │
│         │              │                   ▼                    │
│         │              │         ┌──────────────────┐           │
│         │              └────────►│ REST API (axum)  │           │
│         │                        │  - POST /runs    │           │
│         │                        │  - GET /runs     │           │
│         │                        │  - GET /leases   │           │
│         │                        └──────────────────┘           │
└─────────────────────────────────────────────────────────────────┘
         │                                  │
         │ Lease allocation                 │ Run execution
         ▼                                  ▼
┌──────────────┐  ┌──────────────┐  ┌──────────────┐
│  iad-runner  │  │  fra-runner  │  │  nrt-runner  │
│  (leased)    │  │  (leased)    │  │  (available) │
└──────────────┘  └──────────────┘  └──────────────┘
```

## What's Next (To Complete Phase 2.6)

### Critical: Background Queue Processor
The queue currently accepts runs but doesn't automatically process them. Need to implement the execution engine that:
1. Polls queue for new runs
2. Acquires machine leases
3. Deploys binaries and runs benchmarks
4. Collects results and updates database

### High Priority: CLI Commands
- **pool setup**: Create app, volume, machines from scratch
- **pool run**: Submit runs using regions instead of machine names
- **pool status**: View active runs, leases, machines
- **pool teardown**: Clean shutdown of pool

### Nice to Have:
- Parallel run execution (currently sequential)
- Machine auto-provisioning when pool exhausted
- Run priority/scheduling
- Lease heartbeat from run executor

## Usage Example (When Complete)

```bash
# One-time setup
fly-bench pool setup \
  --name my-bench-pool \
  --regions iad,fra,nrt \
  --runners-per-region 2

# Submit runs (parallel execution)
fly-bench pool run \
  --app my-bench-pool \
  --server-regions iad \
  --client-regions fra,nrt \
  --server-binary ./server \
  --workload workload.yaml

# Check status
fly-bench pool status --app my-bench-pool
# Output:
# Active Runs:
#   run_abc123  running   server:iad-1, clients:fra-1,nrt-1  2m ago
#
# Leases:
#   iad-1   run_abc123  server   expires in 8m
#   fra-1   run_abc123  client   expires in 8m
#   nrt-1   run_abc123  client   expires in 8m
```

## Files Changed This Session

**New files (5):**
- migrations/20260115000001_initial.sql
- src/pool/database.rs
- src/pool/lease.rs
- src/pool/run_queue.rs
- PHASE_2.6_SUMMARY.md (this file)

**Modified files (7):**
- Cargo.toml
- Dockerfile
- ROADMAP.md
- src/pool/mod.rs
- src/client/mod.rs
- src/client/protocol.rs
- src/client/server.rs

**Total lines added:** ~1,200 lines of production code + tests + docs

## Development Commands

```bash
# Verify everything compiles
cargo check

# Run all tests
cargo test --lib

# View detailed handoff
cat SESSION_HANDOFF_2.6.md

# View roadmap
cat ROADMAP.md | grep -A 100 "Phase 2.6"
```

## Session Handoff Documents

- [SESSION_HANDOFF_2.6.md](SESSION_HANDOFF_2.6.md) - Detailed implementation notes
- [ROADMAP.md](ROADMAP.md) - Updated with completion status
- [PHASE_2.6_SUMMARY.md](PHASE_2.6_SUMMARY.md) - This file

---

**Next Session:** Implement background queue processor and CLI commands to complete Phase 2.6.
