# Changelog

All notable changes to fly-benchmark-engine will be documented here.

## [0.2.16] - 2026-01-20

### Phase 4.11: SSE Test Coverage

**Comprehensive test coverage for SSE streaming functionality**

#### Added

- **HTTP Driver Streaming Tests** (http.rs)
  - `test_run_streaming_emits_updates` - Verifies streaming emits Update and Complete events
  - `test_run_streaming_updates_show_progress` - Verifies elapsed time and operations increase
  - `test_run_streaming_handles_failures` - Verifies graceful handling of HTTP 500 errors
  - `test_run_streaming_channel_close_stops_emitter` - Verifies emitter stops when receiver drops
  - `test_stream_update_fields` - Verifies StreamUpdate field correctness

- **SSE Endpoint Tests** (server.rs)
  - `test_runner_stream_endpoint_returns_sse` - Verifies /run/stream returns text/event-stream
  - `test_runner_stream_endpoint_emits_update_events` - Verifies Update events during execution
  - `test_runner_stream_endpoint_handles_errors_gracefully` - Verifies completion despite failures
  - `test_stream_event_json_format` - Verifies StreamEvent serialization/deserialization

- **Test Runner App Update**
  - Added `/run/stream` route to `create_test_runner_app()` for SSE endpoint testing

#### Test Count

- 79 → 88 tests (+9 SSE-related tests)
- All 88 tests pass with 0 warnings

---

## [0.2.15] - 2026-01-18

### Phase 4.10: Parallel Orchestrator & Retry Logic

**Run matrix cells concurrently via orchestrator with automatic retry for transient failures**

#### Added

- **Parallel Matrix Execution via Orchestrator**
  - `--use-orchestrator` now works with `--parallel N` flag
  - Previously orchestrator mode only supported sequential execution
  - Enables concurrent benchmark runs through the orchestrator relay
  - Each parallel cell gets its own orchestrator request with SSE streaming
  - Machine leasing handled internally by orchestrator (no CLI-side allocation needed)

- **Automatic Retry for Transient Network Failures**
  - Up to 2 retries with 2-second delay between attempts
  - Detects retryable errors: connection errors, timeouts, SSE errors, network issues, broken pipe, reset by peer
  - Applies to both orchestrator and direct modes in parallel execution
  - Logs retry attempts with cell ID and attempt number

#### Example

```bash
# Run 4 matrix cells in parallel via orchestrator (new!)
fly-bench matrix \
  --app my-pool \
  --use-orchestrator \
  --server-binary ./my-server \
  --workload workload.yaml \
  --server-regions iad,ewr \
  --client-regions ord \
  --parallel 4
```

#### Removed

- **Dead Code Cleanup (~2,200 lines)**
  - Removed `src/pool/orchestrator.rs` - old pool orchestration (~600 lines)
  - Removed `src/pool/remote_orchestrator.rs` - remote orchestration (~600 lines)
  - Removed orchestrator v1 handlers from `src/client/server.rs` (~350 lines)
  - Removed `tests/integration/test_pool_orchestration.rs` - tests for removed code
  - Cleaned unused imports and exports across modules
  - Added `#[allow(dead_code)]` for legitimate utility methods kept for future use
  - Reduced compiler warnings from 59 to 0
  - Test count: 86 → 79 (removed 7 tests for dead code)

#### Technical Details

- Retry logic checks error message for patterns: "connection", "timeout", "sse error", "network", "broken pipe", "reset by peer"
- Uses `futures::stream::buffer_unordered` for efficient concurrent execution
- TUI callback helper (`make_tui_callback`) created for cleaner code in parallel branch

---

## [0.2.14] - 2026-01-18

### Phase 4.8: SSE Streaming for Real-Time Metrics

**Real-time visibility into benchmark progress via Server-Sent Events**

#### Added

- **StreamEvent Protocol Types**
  - `StreamEvent::Update` - Real-time progress updates (every 1s)
  - `StreamEvent::Complete` - Final results when benchmark completes
  - `StreamEvent::Error` - Error notifications during benchmark
  - Fields: elapsed_ms, operations, throughput, latency percentiles, region, client_name

- **HTTP Driver Streaming Support**
  - New `HttpDriver::run_streaming()` method
  - Emits `StreamUpdate` events every second during benchmark
  - Uses atomic counters and shared histogram for thread-safe metrics collection
  - Sends `StreamComplete` event with full `WorkloadMetrics` at end

- **Runner SSE Endpoint**
  - New `/run/stream` endpoint returning SSE stream
  - Same request format as `/run` but returns streaming events
  - Uses axum's `Sse<impl Stream>` response type
  - Includes keepalive for long-running benchmarks

- **CLI Streaming Support**
  - New `--no-stream` flag for matrix command (default: streaming enabled)
  - `run_matrix_cell_with_streaming()` function for SSE consumption
  - Uses `reqwest-eventsource` crate for SSE client

#### Dependencies

- Added `tokio-stream = "0.1"` for stream utilities
- Added `reqwest-eventsource = "0.6"` for SSE client consumption

#### Technical Details

- SSE events are JSON-serialized with `serde`
- Tagged enum format: `{"type": "update", ...}` / `{"type": "complete", ...}`
- 32-event channel buffer for backpressure handling
- Graceful handling of connection drops

---

## [0.2.13] - 2026-01-18

### Phase 4.7: Enhanced Variable Substitution

**Default values and extended YAML substitution support**

#### Added

- **Default Value Syntax: `${var:default}`**
  - Variables can now specify fallback values when not bound
  - Syntax: `${variable_name:default_value}`
  - Works in all substitution contexts (server args, env, workload YAML, system YAML, topology YAML)

  ```yaml
  # workload.yaml - uses defaults when variables not specified
  protocol: http
  duration: ${duration:60}s
  rate_per_client: ${rate:100}
  operations:
    - name: test
      path: ${endpoint:/api/health}
  ```

- **System YAML Variable Substitution** (`--system` flag)
  - Optional `--system` flag for matrix command
  - Variables in system.yaml are substituted per matrix cell
  - Enables testing different system configurations in the matrix

  ```yaml
  # system.yaml with variables
  name: my-app
  image: myapp:${version:latest}
  port: ${port:8080}
  environment:
    WORKERS: ${workers:4}
    CACHE_SIZE: ${cache_size:256}
  ```

- **Topology YAML Variable Substitution** (`--topology` flag)
  - Optional `--topology` flag for matrix command
  - Variables in topology.yaml are substituted per matrix cell
  - Enables testing different topology configurations

  ```yaml
  # topology.yaml with variables
  name: benchmark-topology
  machines:
    - name: server
      role: server
      region: ${region:iad}
      cpu: ${cpu:2}
      memory_mb: ${memory:1024}
  ```

#### Example Usage

```bash
# Use default values - no variables needed
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --workload workload.yaml

# Override defaults with specific values
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --workload workload.yaml \
  --variables "rate=500,1000,2000" \
  --variables "duration=30,60"

# Full YAML substitution across all config files
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --workload workload.yaml \
  --system system.yaml \
  --topology topology.yaml \
  --variables "cpu=2,4,8" \
  --variables "memory=512,1024"
```

#### Tests

- 8 new unit tests for default value functionality
  - `test_default_value_when_var_missing`
  - `test_default_value_overridden_by_binding`
  - `test_multiple_default_values`
  - `test_mixed_default_and_no_default`
  - `test_empty_default_value`
  - `test_default_value_with_special_chars`
  - `test_default_value_numeric`

#### Dependencies

- Added `regex = "1.10"` for variable substitution pattern matching

---

## [0.2.12] - 2026-01-17

### Phase 4.4b: Parallel Matrix Execution

**Run matrix cells concurrently for faster configuration testing**

#### Added

- **`--parallel N`** flag for `fly-bench matrix` command
  - Run up to N matrix cells concurrently using available pool machines
  - Automatically limits parallelism to available machines in requested regions
  - Round-robin machine allocation across cells
  - Binary uploaded once and reused across all cells
  - Real-time progress output showing completion status
  - Falls back to sequential execution when `--parallel 1` (default)

#### Example

```bash
# Run 4 matrix cells in parallel (4x faster for 12-cell matrix)
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --server-port 8080 \
  --workload workload.yaml \
  --variables "cpu=2,4,8" \
  --variables "memory=256,512" \
  --parallel 4

# Output during parallel execution:
# ========================================
# Executing Matrix
# Mode: Parallel (4 cells concurrently)
# Available machines: 4
# ========================================
#
# [1/6] Cell {"cpu": "2", "memory": "256"} - ✓ 12.3s, p99: 45.10ms, 1200 rps
# [2/6] Cell {"cpu": "4", "memory": "256"} - ✓ 11.8s, p99: 28.50ms, 2100 rps
# [3/6] Cell {"cpu": "2", "memory": "512"} - ✓ 12.1s, p99: 38.20ms, 1450 rps
# ...
```

#### Implementation Details

- Pre-discovers available machines before execution starts
- Uploads binary to Tigris once, reuses URL for all cells
- Uses `futures::stream::buffer_unordered` for efficient concurrent execution
- Each cell gets allocated a machine (cycles through available machines)
- Machine starting is handled per-cell to support stopped machines

---

## [0.2.11] - 2026-01-17

### Phase 4: Configuration Matrix

**Test multiple configurations automatically with Cartesian product expansion**

#### Added

- **`fly-bench matrix`** - Run configuration matrix benchmarks
  - Cartesian product expansion of all variable combinations
  - Variable substitution in server arguments and environment variables
  - Automatic comparison across all configurations
  - Best configuration detection based on optimization metric
  - Supports p50, p99, throughput, or mean latency optimization
  - Dry-run mode for previewing matrix without execution
  - Table and JSON output formats

#### Example

```bash
# Test multiple CPU and memory configurations
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --server-port 8080 \
  --workload workload.yaml \
  --variables "cpu=2,4,8" \
  --variables "memory=256,512"

# Output includes comparison table and best configuration:
#   cpu     memory   p50 (ms)   p99 (ms)   throughput
#   2       256      15.20      45.10      1200
#   2       512      12.80      38.20      1450
#   4       256      10.10      28.50      2100
#   4       512       8.50      22.10      2650  <- BEST
#
# Best Configuration (optimizing for P99):
#   cpu: 4
#   memory: 512
```

---

## [0.2.10] - 2026-01-17

### Phase 2.5d: Developer Experience Commands

**Convenient CLI commands for direct runner interaction during development**

#### Added

- **`fly-bench deploy`** - Deploy a binary to a specific runner machine
  - Resolves machine by name or ID
  - Auto-starts stopped machines
  - Uploads binary to Tigris S3
  - Supports environment variables, arguments, and health check paths
  - Shows deployment status with PID and startup time

- **`fly-bench status`** - Check runner status
  - Displays runner version, region, uptime
  - Shows current process info (binary, PID, port, status)
  - Supports `--format json` for scripting

- **`fly-bench stop`** - Stop the current process on a runner
  - Graceful shutdown (SIGTERM) by default
  - `--force` flag for immediate SIGKILL
  - Configurable timeout before forced termination

- **`fly-bench logs`** - View logs from a runner machine
  - Wraps `fly logs` with machine name resolution
  - `--follow` flag for continuous streaming

#### Usage

```bash
# Deploy a binary
fly-bench deploy --app my-pool --machine iad-1 --binary ./my-server --port 8080

# Check status
fly-bench status --app my-pool --machine iad-1

# Stop process
fly-bench stop --app my-pool --machine iad-1
fly-bench stop --app my-pool --machine iad-1 --force

# View logs
fly-bench logs --app my-pool --machine iad-1
```

---

## [0.2.9] - 2026-01-17

### Phase 2.5c.1: Integration Testing & Real-World Validation

**Comprehensive integration test suite for pool-based orchestration**

#### Added

- **Test Fixtures**
  - Go test server (`tests/fixtures/go-server/`) - Compiled binary for fast benchmarks
  - Python test server (`tests/fixtures/python-server/`) - FastAPI server for interpreted language testing
  - Test pool configuration (`tests/fixtures/pool-test.yaml`) - 4-machine pool config
  - Workload configurations for testing fast/slow endpoints

- **Integration Tests** (`tests/integration/test_pool_orchestration.rs`)
  - `test_end_to_end_go_deployment` - Single-region benchmark with Go server
  - `test_end_to_end_multi_region` - Multi-region benchmark (iad, fra, nrt)
  - `test_error_handling_missing_machine` - Validates error for nonexistent machines
  - `test_error_handling_binary_not_found` - Validates error for missing binaries
  - `test_environment_variables` - Custom environment variable passing
  - `test_pool_list_and_status` - Pool status verification
  - `test_workload_config_parsing` - Config parsing validation
  - `test_pool_config_parsing` - Pool config validation

- **Test Infrastructure**
  - Helper function `build_go_server()` - Automatic Go cross-compilation
  - Helper function `verify_benchmark_result()` - Result validation
  - Credential checking for Fly API and Tigris storage
  - Incremental rebuild detection for Go binary

#### Usage
```bash
# Run all integration tests (requires FLY_API_TOKEN and Tigris credentials)
cargo test --ignored -- --nocapture

# Run specific test
cargo test --ignored test_end_to_end_go_deployment -- --nocapture

# Prerequisites
export FLY_API_TOKEN="your_token"
export AWS_ACCESS_KEY_ID="..."
export AWS_SECRET_ACCESS_KEY="..."
export AWS_ENDPOINT_URL_S3="https://fly.storage.tigris.dev"
export BUCKET_NAME="your-bucket"

# Create test pool (one-time)
cargo run -- pool create --config tests/fixtures/pool-test.yaml
```

#### Cost
- Pool machines: ~$0.003/hour each (stopped when idle)
- Single test run: ~30 seconds = ~$0.001
- Machines auto-stop when not in use

---

## [0.2.8] - 2026-01-17

### Phase 2.8: DST Results via SQLite + Litestream

**Scalable DST result collection using SQLite replication to Tigris**

#### Problem Solved
Previous DST implementation (0.2.7) used stdout parsing which:
- Failed for large tests (>1000 seeds) due to HTTP response size limits (~2MB truncation)
- Had connection issues with large payloads
- Provided no incremental progress visibility during long-running tests

#### Solution
Replaced stdout capture with SQLite + Litestream replication:
- Runners write results to local SQLite database
- Litestream replicates to Tigris S3 in real-time
- Orchestrator downloads and merges databases after completion
- No size limits (SQLite scales to GB+)
- Reliable storage with automatic replication

#### Added
- **Litestream Integration**
  - Added Litestream 0.3.13 to runner Dockerfile
  - Created litestream.yml configuration for Tigris replication
  - Automatic detection of DST runs via environment variables
  - 5-second replication wait after test completion

- **ExecResponse Protocol Update**
  - Added `db_path` field to ExecResponse (backward compatible)
  - Returns path to replicated SQLite database

- **Runner /exec Endpoint Enhancement**
  - Detects Litestream mode via RUN_ID and LITESTREAM_BUCKET env vars
  - Spawns Litestream process before binary execution
  - Passes --db-path argument to DST binary
  - Waits for replication completion before returning
  - Gracefully handles Litestream failures

- **DST Command Updates**
  - Passes Tigris credentials to runners via environment variables
  - Downloads SQLite databases from Tigris after execution
  - Uses rusqlite for result aggregation
  - Merges results from multiple databases
  - Improved error reporting (download errors vs execution errors)

- **TigrisClient Enhancement**
  - Added `download_file()` method for downloading from S3

#### Dependencies
- Added `rusqlite = { version = "0.32", features = ["bundled"] }`

#### Files Modified
1. [Cargo.toml](Cargo.toml) - Added rusqlite dependency
2. [litestream.yml](litestream.yml) - New Litestream configuration
3. [Dockerfile](Dockerfile) - Install Litestream, copy config
4. [src/client/protocol.rs](src/client/protocol.rs) - Added db_path field to ExecResponse
5. [src/client/server.rs](src/client/server.rs) - Integrated Litestream in /exec endpoint
6. [src/main.rs](src/main.rs) - SQLite aggregation in dst command
7. [src/storage/tigris.rs](src/storage/tigris.rs) - Added download_file method

#### Usage
```bash
# Run DST with SQLite + Litestream (automatic if Tigris configured)
fly-bench dst \
  --app fly-bench-pool \
  --binary ./redlite-dst \
  --command properties \
  --seeds 10000 \
  --machines 2

# Output:
# [1/5] Discovering pool machines... ✓ Found 2 available machines
# [2/5] Uploading binary to Tigris... ✓ Uploaded (4.29 MB)
# [3/5] Calculating seed ranges... 5,000 seeds per machine
# [4/5] Executing DST on 2 machines...
#   • Machine 1/2 (iad) completed in 12.3s
#   • Machine 2/2 (iad) completed in 15.8s
# [5/5] Downloading and aggregating results...
#   • Downloading results from machine-1 (/tmp/dst_run123.db)...
#   • Downloading results from machine-2 (/tmp/dst_run123.db)...
# Total tests: 70,000 | Passed: 69,997 | Failed: 3 | Success: 99.996%
```

#### Benefits
- **No size limits:** SQLite handles GB+ of data
- **Reliable:** Litestream ensures data is replicated even if runner crashes
- **Incremental progress:** Can query partial results during long tests (future)
- **Clean separation:** Computation vs result collection
- **Backward compatible:** Falls back gracefully if Litestream not available

#### Known Limitations
- Requires Tigris credentials (AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY)
- Uses 5s fixed wait for replication (could be improved with polling)
- redlite-dst needs --db-path flag support (separate repo)

#### Cost
- Tigris storage: ~$0.02/GB/month
- 10,000 seeds = ~10MB SQLite DB
- Storage for 100 runs: ~10GB = $0.20/month

## [0.2.7] - 2026-01-17

### Phase 2.7: DST Integration (Complete)

**Distributed Systems Testing across Fly.io machines**

#### Added
- **`dst` Command** (`fly-bench dst`)
  - Distributes DST workloads across pool machines in parallel
  - Uploads binary to Tigris S3-compatible storage
  - Automatically calculates seed ranges per machine
  - Real-time progress indicators showing per-machine completion
  - Aggregates results from all machines
  - Reports failures with machine context
  - JSON output support for programmatic access
  - Comprehensive error handling and validation

**Implementation:**
1. [src/cli.rs:106-146](src/cli.rs#L106-L146) - CLI interface with full documentation
2. [src/main.rs:1021-1331](src/main.rs#L1021-L1331) - Complete DST orchestration logic

**Features:**
- **Binary validation:** Checks file existence before starting
- **Machine discovery:** Auto-discovers started machines in pool
- **Smart error messages:**
  - Binary not found → suggests building first
  - No machines started → suggests `fly machine start` command
  - FLY_API_TOKEN missing → clear error message
- **Progress reporting:** Shows each machine completion with duration
- **JSON parsing:** Handles header text in stdout (finds first `{`)
- **Parse error tracking:** Reports machines with JSON issues
- **Machine failure context:** Includes exit code, stderr, and error details

#### Usage
```bash
# Run DST properties test with 100K seeds across 10 machines
fly-bench dst \
  --app fly-bench-pool \
  --binary ./redlite-dst \
  --command properties \
  --seeds 100000 \
  --machines 10 \
  --output results.json

# Example output:
# [1/5] Discovering pool machines... ✓ Found 10 available machines
# [2/5] Uploading binary to Tigris... ✓ Uploaded (4.29 MB)
# [3/5] Calculating seed ranges... 10,000 seeds per machine
# [4/5] Executing DST on 10 machines...
#   • Machine 1/10 (iad) completed in 12.3s
#   • Machine 2/10 (lax) completed in 12.8s
#   ...
# [5/5] Aggregating results...
# Total tests: 700,000 | Passed: 699,997 | Failed: 3 | Success: 99.9996%
```

#### Performance
- **Test case:** 30 seeds × 7 properties = 210 tests
- **Execution time:** 1.55s across 2 machines
- **Binary upload:** 4.29 MB in ~3s
- **Total time:** ~6s end-to-end

#### Testing
- ✅ Tested with redlite-dst on fly-bench-pool
- ✅ Verified seed distribution (even split with remainder handling)
- ✅ Validated JSON parsing with actual output
- ✅ Confirmed progress indicators work correctly
- ✅ Tested error paths (missing binary, stopped machines)

## [0.2.6] - 2026-01-17

### Phase 2.6i: Pool Destroy Command

**Safe pool destruction with two-app architecture support**

#### Added
- **`pool destroy` Command** (`fly-bench pool destroy`)
  - Handles two-app architecture (orchestrator + runners)
  - Checks for active runs before deletion
  - Warns user about active runs that will be cancelled
  - Requires confirmation ("yes" prompt) unless --force flag
  - Deletes orchestrator app with machines and volume
  - Deletes runner app with all machines
  - Uses fly CLI for volume deletion
  - Graceful error handling with --force option
  - Clear progress indicators for each step

**Files modified:**
1. [src/cli.rs](src/cli.rs:224-246) - Updated `Destroy` command docs for two-app architecture
2. [src/main.rs](src/main.rs:131-133) - Updated destroy handler to use new function
3. [src/main.rs](src/main.rs:397-575) - Implemented `pool_destroy()` function

#### Usage
```bash
# Destroy pool with confirmation
fly-bench pool destroy --app fly-bench-pool

# Force destroy without confirmation
fly-bench pool destroy --app fly-bench-pool --force
```

#### Output Format
```
========================================
Pool Destruction: fly-bench-pool
========================================
This will delete:
  • Orchestrator app: fly-bench-pool-orchestrator
  • Runner app: fly-bench-pool
  • All machines in both apps
  • All volumes

⚠️  2 active runs will be cancelled

Type 'yes' to confirm destruction: yes

Destroying pool...

[1/2] Deleting orchestrator app: fly-bench-pool-orchestrator
  Stopping machine: orchestrator... ✓
  Deleting machine: orchestrator... ✓
  Deleting volume orchestrator_data... ✓
  Deleting app: fly-bench-pool-orchestrator... ✓

[2/2] Deleting runner app: fly-bench-pool
  Stopping machine: runner-iad-0... ✓
  Deleting machine: runner-iad-0... ✓
  Deleting app: fly-bench-pool... ✓

========================================
✓ Pool 'fly-bench-pool' destroyed successfully
========================================
```

#### Features
- Two-app deletion: {app}-orchestrator and {app}
- Active run detection via orchestrator API
- User confirmation with "yes" prompt (skippable with --force)
- Volume deletion via fly CLI (`fly volumes destroy`)
- Stops all machines before deletion
- Continues on errors when --force is used
- Skips apps that don't exist

#### Phase 2.6 Complete
🎉 **All Phase 2.6 sub-phases now complete!**

- ✅ Phase 2.6a: SQLite + Data Model
- ✅ Phase 2.6b: Lease Manager
- ✅ Phase 2.6c: Run Queue
- ✅ Phase 2.6d: Updated API
- ✅ Phase 2.6e: Background Queue Processor
- ✅ Phase 2.6f: pool setup Command
- ✅ Phase 2.6g: Orchestrator-Driven Discovery
- ✅ Phase 2.6h: pool status Command
- ✅ Phase 2.6i: pool destroy Command

#### Next Steps
Phase 2.7: DST Integration (redlite-dst)

## [0.2.5] - 2026-01-17

### Phase 2.6h: Pool Status Command

**View active runs, leases, and machine availability for pools**

#### Added
- **`pool status` Command** (`fly-bench pool status`)
  - View complete pool state in formatted output
  - Shows orchestrator URL and total machine count
  - Lists active benchmark runs with assigned machines (by region and role)
  - Lists active leases with expiration countdown (minutes/seconds)
  - Shows machine availability breakdown (available vs leased)
  - Automatically starts orchestrator if not running
  - Graceful error handling with helpful context messages

**Files modified:**
1. [src/cli.rs](src/cli.rs:264-274) - Added `Status` variant to `PoolCommands` enum
2. [src/main.rs](src/main.rs:152-154) - Added handler for `pool status` command
3. [src/main.rs](src/main.rs:208-399) - Implemented `pool_status()` function

#### Usage
```bash
# View pool status
fly-bench pool status --app fly-bench-pool
```

#### Output Format
```
========================================
Pool Status: fly-bench-pool
========================================
Orchestrator: https://fly-bench-pool-orchestrator.fly.dev
Machines: 4 total

Active Runs:
  run_abc123 | running  | iad:server, fra:client | 2026-01-17T12:34:56Z

Active Leases:
  run_abc123 | iad | server   | expires in 4m 23s
  run_abc123 | fra | client   | expires in 4m 23s

Machine Availability:
  Available: 2 machines
    • nrt (runner-nrt-0)
    • syd (runner-syd-0)
  Leased: 2 machines
    • iad (runner-iad-0)
    • fra (runner-fra-0)
========================================
```

#### Features
- Fetches data from orchestrator REST API endpoints:
  - `GET /runs` - All runs with status
  - `GET /leases` - Active leases
  - `GET /machines` - Pool machines
- Calculates lease expiration time in human-readable format
- Matches machines to leases by ID for accurate region display
- Filters runs to show only active (excludes completed/failed)
- Uses `fly-force-instance-id` header for targeted requests

#### Next Steps
To complete Phase 2.6: `pool teardown` command (Phase 2.6i)

## [0.2.4] - 2026-01-15

### Phase 2.6: Run-Based Lease System (Foundation)

**Enable parallel benchmark runs with isolated machine groups through a lease-based allocation system**

#### Added
- **Database Layer** (`src/pool/database.rs`)
  - SQLite integration via async sqlx library
  - Automatic schema migrations on startup
  - Connection pooling for concurrent operations
  - Support for both file-based and in-memory databases
  - Database statistics and monitoring

- **Schema & Migrations** (`migrations/20260115000001_initial.sql`)
  - `machines` table: Pool machine registry (id, name, region, state, private_ip)
  - `leases` table: Machine lease tracking (run_id, machine_id, role, TTL, heartbeat)
  - `runs` table: Benchmark run state (id, state, config JSON, result JSON, error)
  - Indexes for efficient region, state, and lease queries

- **Lease Manager** (`src/pool/lease.rs`)
  - `acquire()` - Lease machines by region with configurable TTL
  - `renew()` - Extend lease expiration with heartbeat mechanism
  - `release()` - Free machines when runs complete
  - `cleanup_expired()` - Automatic reclamation of expired leases
  - `list_active_leases()` - Query all active leases
  - Transaction-based allocation (all-or-nothing semantics)
  - Per-machine locking via unique constraints

- **Run Queue** (`src/pool/run_queue.rs`)
  - `submit()` - Queue new benchmark run, returns run_id immediately
  - `get_status()` - Query run state (queued → running → completed/failed)
  - `get_result()` - Fetch BenchmarkResult when complete
  - `list_runs()` - View all runs with pagination
  - `cancel()` - Stop queued or running benchmarks
  - State machine: submit → queued → running → completed/failed

- **REST API** (`src/client/server.rs::run_orchestrator_server_v2`)
  - Complete HTTP server for run management
  - Background lease cleanup task (30-second interval)
  - Endpoints:
    - `POST /runs` - Submit new run to queue
    - `GET /runs` - List all runs (paginated, limit 100)
    - `GET /runs/:id` - Get run status
    - `GET /runs/:id/result` - Get run result
    - `DELETE /runs/:id` - Cancel run
    - `GET /machines` - List pool machines
    - `GET /leases` - List active leases
    - `GET /health` - Health check with DB stats
    - `GET /status` - Orchestrator status with run/lease counts

- **Protocol Types** (`src/client/protocol.rs`)
  - `SubmitRunRequest` / `SubmitRunResponse`
  - `ListRunsResponse` / `RunStatusInfo`
  - `GetRunStatusResponse` / `GetRunResultResponse`
  - `ListMachinesResponse` / `MachineInfo`
  - `ListLeasesResponse` / `LeaseInfo`

- **Infrastructure**
  - Updated Dockerfile with `/data` volume mount for persistent SQLite
  - Migrations copied to runtime image for automatic schema setup
  - Module exports for new public APIs

#### Tests
- 55 total tests passing (100% pass rate)
  - 3 database tests (in-memory DB, query execution, stats)
  - 3 lease manager tests (acquire/release, renewal, expiry cleanup)
  - 3 run queue tests (submit/status, list, cancel)
  - 46 existing tests (all previous functionality intact)

#### Architecture
```
┌─────────────────────────────────────────────────────┐
│            Orchestrator (on Fly.io)                 │
│  ┌──────────┐  ┌──────────────┐  ┌────────────┐    │
│  │ SQLite DB│◄─│ LeaseManager │◄─│  RunQueue  │    │
│  │/data/*.db│  │              │  │            │    │
│  └──────────┘  └──────────────┘  └────────────┘    │
│       │              │                   │          │
│       │              │                   ▼          │
│       │              │         ┌──────────────────┐ │
│       │              └────────►│ REST API (axum)  │ │
│       │                        └──────────────────┘ │
└───────┼──────────────────────────────────────────┬─┘
        │ Lease allocation                         │
        ▼                                          ▼
┌──────────────┐  ┌──────────────┐  ┌──────────────┐
│  iad-runner  │  │  fra-runner  │  │  nrt-runner  │
│  (leased)    │  │  (leased)    │  │  (available) │
└──────────────┘  └──────────────┘  └──────────────┘
```

#### What's Complete
- Phase 2.6a: SQLite + Data Model ✅
- Phase 2.6b: Lease Manager ✅
- Phase 2.6c: Run Queue ✅
- Phase 2.6d: Updated API ✅
- Phase 2.6e: Background Queue Processor ✅ (2026-01-15)

#### Phase 2.6e: Background Queue Processor (Added 2026-01-15)

**Implemented** (`src/client/server.rs`):
- `spawn_queue_processor_task()` - Polls for queued runs every 5 seconds, spawns async tasks per run
- `execute_run()` - Complete run workflow:
  1. Updates run state to "running"
  2. Acquires machine leases (10-minute TTL)
  3. Starts machines via Fly API
  4. Deploys server binary using `binary_url` from run config
  5. Executes workload on all client machines in parallel
  6. Aggregates results from multiple clients
  7. Releases leases
  8. Stores result and updates state to "completed"
- `aggregate_run_results()` - Converts `WorkloadMetrics` to `RegionalMetrics`, aggregates across regions
- Error handling: Failed runs stored with error messages, state set to "failed"

**RunQueue Changes** (`src/pool/run_queue.rs`):
- Made methods public: `get_next_queued_run`, `update_state`, `store_result`, `store_error`

**Integration**:
- Queue processor spawned automatically in `run_orchestrator_server_v2()`
- Requires environment variables:
  - `FLY_API_TOKEN` - For Fly API access
  - `FLY_APP_NAME` - App name for machine targeting
- Uses `fly-force-instance-id` header for targeted HTTP requests to specific machines

**System Now Functional**: Runs submitted via `POST /runs` are automatically picked up and executed!

#### Phase 2.6f: pool setup Command (Added 2026-01-15)

**Implemented** (`src/commands/setup.rs`, 280 lines):
- Complete one-command pool provisioning from scratch
- Creates Fly app via FlyClient API
- Creates SQLite volume via `fly` CLI (1GB)
- Deploys orchestrator machine with volume mount at `/data`
- Sets `FLY_API_TOKEN` secret for queue processor
- Creates runner machines in specified regions (configurable count per region)
- Registers all machines in orchestrator database via `POST /machines`
- Waits for orchestrator health check (10 attempts, 2s interval)
- Displays helpful summary with next steps

**New endpoint** (`src/client/server.rs`):
- `POST /machines` - Register machine in pool database
  - Stores: id, name, region, state, private_ip
  - Upserts on conflict (idempotent)
  - Used by setup command after creating each machine

**CLI** (`src/cli.rs`):
```bash
fly-bench pool setup \
  --name my-pool \
  --regions iad,fra,nrt \
  --runners-per-region 2 \
  --org personal
```

**Hybrid approach**: Uses FlyClient API where available, falls back to `fly` CLI for volumes/secrets (simpler than implementing full Fly Volumes API).

#### Phase 2.6g: Orchestrator-Driven Discovery (Added 2026-01-17)

**Architecture Change:** Reversed the registration flow - orchestrator now actively discovers machines instead of passively waiting for HTTP registration.

**Problem:** Previous setup relied on runners POSTing to orchestrator during pool creation. If orchestrator wasn't ready or restarted, machines wouldn't be registered.

**Solution:** Orchestrator queries Fly API directly on startup using flyctl CLI.

**Implemented** (`src/client/server.rs`):
- `sync_machines_from_fly_api()` - Query Fly API using flyctl, upsert machines into database
- Integrated into `run_orchestrator_server_v2()` - runs after DB init, before HTTP server
- Uses `RUNNERS_APP_NAME` environment variable (distinct from auto-set `FLY_APP_NAME`)
- Self-healing: restart orchestrator anytime, it rediscovers the pool

**Updated** (`src/commands/setup.rs`):
- Removed fragile HTTP registration pattern (was 68 lines of error-prone code)
- Now just creates machines and lets orchestrator discover them
- Sets `RUNNERS_APP_NAME` environment variable on orchestrator
- Added info message: "The orchestrator will automatically discover and sync runner machines on startup"

**Dockerfile changes**:
- Added flyctl installation via `curl -L https://fly.io/install.sh | sh`
- Added to PATH: `ENV PATH="/root/.fly/bin:${PATH}"`
- ~50MB image size increase (acceptable trade-off for reliability)

**Benefits:**
- No setup-time race conditions
- Orchestrator self-heals on restart
- Simpler setup code (removed registration logic)
- Uses existing Fly CLI authentication

#### What's Next (To Complete Phase 2.6)
- `pool run` command - Submit runs using regions instead of machine names
- `pool status` command - View active runs, leases, machines
- `pool teardown` command - Clean shutdown of pool

#### Documentation
- `PHASE_2.6_SUMMARY.md` - Complete implementation overview
- `SESSION_HANDOFF_2.6.md` - Detailed technical notes
- `ROADMAP.md` - Updated with Phase 2.6 completion status

#### Dependencies
- Added `sqlx` v0.8 with features: sqlite, runtime-tokio-rustls, migrate, chrono, uuid

## [0.2.3] - 2026-01-14

### Phase 2.5c: Pool-Based Orchestration

**Run benchmarks using pre-provisioned machine pools - complete fast iteration workflow**

#### Added
- **Pool Orchestrator** (`src/pool/orchestrator.rs`)
  - `PoolOrchestrator` - Orchestrates benchmark runs using pool machines
  - `PoolRunConfig` - Configuration for pool-based benchmark runs
  - Binary deployment via runner `/deploy` endpoint
  - Distributed workload execution via runner `/run` endpoint
  - Automatic machine startup and health checking
  - Metrics collection and aggregation across regions
- **CLI Command** (`fly-bench pool run`)
  - `--app` - Fly.io app name for the pool
  - `--server` - Machine name to use as server
  - `--server-binary` - Path to server binary to deploy
  - `--server-port` - Port the server listens on (default: 8080)
  - `--server-env` - Environment variables (KEY=VALUE, repeatable)
  - `--server-args` - Arguments to pass to server binary
  - `--server-health-path` - Health check endpoint (e.g., "/health")
  - `--clients` - Comma-separated client machine names (optional)
  - `--workload` - Path to workload YAML config
  - `--output` - Output file for results (default: stdout)
- **Features**
  - Base64 binary upload (up to 10MB inline)
  - Fly internal DNS for machine-to-machine communication
  - Parallel machine startup and workload execution
  - Single-node benchmarks (server acts as client if no clients specified)
  - Automatic machine shutdown via Fly auto-stop

#### Usage
```bash
# Single-region benchmark (server acts as client)
fly-bench pool run \
  --app my-pool \
  --server iad-lg \
  --server-binary ./target/release/my-server \
  --server-port 8080 \
  --workload workload.yaml

# Multi-region benchmark
fly-bench pool run \
  --app my-pool \
  --server iad-lg \
  --server-binary ./target/release/my-server \
  --server-port 8080 \
  --server-env "DATABASE_URL=postgres://..." \
  --server-env "RUST_LOG=info" \
  --server-args "--workers 4" \
  --server-health-path "/health" \
  --clients iad-sm,fra-sm,nrt-sm \
  --workload workload.yaml \
  --output results.json
```

#### Workflow
1. Start required machines (server + clients)
2. Wait for machines to reach "started" state
3. Deploy server binary via POST /deploy
4. Wait for server health check to pass
5. Execute workload from all clients in parallel via POST /run
6. Collect and aggregate metrics by region
7. Return results (machines auto-stop when idle)

#### Tests
- 44 unit tests passing (5 new)
- Pool orchestrator tests for config validation
- Metrics aggregation tests (empty, single, multiple)
- Binary size constant validation
- **Note:** Integration tests with mocked Fly API/runner endpoints are not yet implemented
  - Current tests verify data structures and helper functions only
  - Full orchestration workflow requires manual testing with real Fly infrastructure

#### Limitations
- Binary size limited to 10MB for inline upload
- Requires runner image on pool machines (Phase 2.5b)
- Uses Fly internal DNS (requires machines in same app)
- No integration tests for orchestration workflow (manual testing required)

---

## [0.2.2] - 2026-01-14

### Phase 2.5b: Pool Management

**Pre-provision machines for fast iteration - reuse machines across benchmark runs**

#### Added
- **Pool Management Module** (`src/pool/`)
  - `config.rs` - PoolConfig struct and YAML parsing
  - `state.rs` - Machine state tracking (Fly + runner status)
  - `manager.rs` - Pool lifecycle management
- **CLI Commands** (`fly-bench pool`)
  - `create` - Create pool from config, provision machines (stopped)
  - `list` - Show pool machines, states, and running processes
  - `destroy` - Delete all machines and app
  - `start` - Start specific machines
  - `stop` - Stop specific machines
- **Pool Configuration** (`examples/pool.yaml`)
  - Pool name and Fly app name
  - Default machine settings (CPU, memory, auto-stop)
  - Machine specifications with region and size overrides
- **Fly API Extensions**
  - `start_machine` - Start stopped machines
  - `list_machines` - List all machines in an app
  - `app_exists` - Check if app exists
  - `CreateMachineConfig::for_pool_runner` - Pool runner config helper
  - `AutoStopConfig` - Auto-stop configuration struct
- **Pool State Types**
  - `PoolConfig` - Pool configuration from YAML
  - `MachineDefaults` - Default machine settings
  - `MachinePoolSpec` - Individual machine specification
  - `PoolStatus` - Aggregated pool status
  - `PoolMachineState` - Individual machine state
  - `FlyMachineState` - Fly API machine states

#### Usage
```bash
# Create pool from config (machines created stopped)
fly-bench pool create --config pool.yaml

# List pool status (shows machine states and processes)
fly-bench pool list --app my-pool-app
fly-bench pool list --config pool.yaml

# List as JSON
fly-bench pool list --app my-pool-app --format json

# Start specific machines
fly-bench pool start --app my-pool-app iad-sm fra-sm

# Stop specific machines
fly-bench pool stop --app my-pool-app iad-sm

# Destroy pool
fly-bench pool destroy --app my-pool-app
fly-bench pool destroy --config pool.yaml --force
```

#### Example Pool Config
```yaml
name: dev-pool
app: fly-bench-pool
organization: personal

defaults:
  cpu: 1
  memory_mb: 256
  auto_stop: true

machines:
  - name: iad-sm
    region: iad
  - name: fra-sm
    region: fra
  - name: iad-lg
    region: iad
    cpu: 4
    memory_mb: 4096
```

#### Tests
- 39 unit tests passing (8 new)
- Pool config parsing and validation tests
- Pool state tracking tests
- Pool manager tests

---

## [0.2.1] - 2026-01-14

### Phase 2.5a: Runner Mode

**Fast iteration cycle - upload binaries directly, skip Docker rebuilds**

#### Added
- **Runner Mode** (`fly-bench runner`)
  - HTTP server that accepts binary deployments
  - Process lifecycle management (spawn, monitor, stop)
  - Health check endpoint (`GET /health`)
  - Status endpoint (`GET /status`) - runner info + current process
  - Deploy endpoint (`POST /deploy`) - deploy and run binaries
  - Stop endpoint (`POST /stop`) - graceful shutdown (SIGTERM → SIGKILL)
  - Run endpoint (`POST /run`) - execute benchmark workloads
- **Runner Protocol Types**
  - `DeployRequest` - binary data/URL, name, port, env, args, health config
  - `DeployResponse` - status, pid, startup_ms, health_check_passed
  - `StatusResponse` - runner version, region, machine info, process info
  - `StopRequest/StopResponse` - graceful shutdown handling
  - `ProcessInfo` - binary name, pid, port, started_at, status
  - `ProcessStatus` - Running | Stopped | Crashed
  - `TerminationType` - Graceful | Forced | AlreadyStopped
- **Binary Upload Methods**
  - Base64 encoded (`binary_data`) - for small binaries <10MB
  - URL download (`binary_url`) - for larger binaries
- **Process Management**
  - Kills existing process before deploying new one
  - Writes binary to temp file with executable permissions
  - Spawns child process with env vars and args
  - Health check loop with configurable timeout
  - Graceful shutdown (SIGTERM, wait, SIGKILL fallback)
- **Dependencies**
  - `base64` for binary decoding
  - `nix` for Unix signal handling (SIGTERM)

#### Tests
- 31 unit tests passing (11 new)
- Protocol type serialization tests
- Runner endpoint tests (health, status, stop, deploy error handling)

#### Usage
```bash
# Start runner server
fly-bench runner --port 4444

# Deploy a binary
curl -X POST http://localhost:4444/deploy \
  -H "Content-Type: application/json" \
  -d '{"binary_name":"my-server","binary_data":"<base64>","port":8080}'

# Check status
curl http://localhost:4444/status

# Stop process
curl -X POST http://localhost:4444/stop -d '{}'
```

---

## [0.2.0] - 2026-01-14

### Phase 2: Multi-Region Support

**Deploy clients in multiple regions, collect per-region latency metrics**

#### Added
- **Client Mode** (`fly-bench client`)
  - HTTP server that accepts workload requests
  - Health check endpoint (`GET /health`)
  - Run workload endpoint (`POST /run`)
  - Reports region from `FLY_REGION` environment variable
- **Client-Server Protocol**
  - `RunRequest` - target URL + workload config
  - `RunResponse` - metrics + region + client name
- **Multi-Region Orchestration**
  - Deploy server to primary region
  - Deploy clients to multiple regions concurrently
  - Send workload to all clients in parallel
  - Aggregate metrics by region
- **Regional Metrics**
  - Per-region latency breakdown (p50, p95, p99)
  - Per-region throughput and success rate
  - Aggregate metrics across all regions
- **Example Configs**
  - `examples/nginx/topology-multi-region.yaml` - 3-region setup (iad, fra, nrt)
- **Dockerfile** for benchmark client image
- **Dependencies**
  - `axum` for client HTTP server
  - `tower-http` for middleware
  - `futures` for concurrent execution

#### Project Structure
```
fly-benchmark-engine/
├── src/
│   ├── client/             # NEW: Client mode
│   │   ├── mod.rs
│   │   ├── protocol.rs     # RunRequest/RunResponse
│   │   └── server.rs       # HTTP server
│   ├── fly/
│   │   └── orchestrator.rs # Updated for multi-region
│   └── ...
├── Dockerfile              # NEW: Client image
└── examples/nginx/
    └── topology-multi-region.yaml  # NEW
```

#### Usage
```bash
# Multi-region benchmark
fly-bench run \
  -s examples/nginx/system.yaml \
  -t examples/nginx/topology-multi-region.yaml \
  -w examples/nginx/workload.yaml

# Output shows latency by region:
# iad: p50=2ms, p95=5ms, p99=10ms
# fra: p50=85ms, p95=120ms, p99=180ms
# nrt: p50=150ms, p95=200ms, p99=280ms

# Run in client mode (for deployment)
fly-bench client --port 8080
```

#### Environment Variables
- `FLY_BENCH_CLIENT_IMAGE` - Custom Docker image for clients (default: ghcr.io/russellromney/fly-bench-client:latest)
- `FLY_REGION` - Set by Fly.io, used by client to report region
- `FLY_MACHINE_ID` - Set by Fly.io, used for client identification

#### Tests
- 20 unit tests passing (5 new)
- Protocol serialization tests
- Client server endpoint tests

---

## [0.1.0] - 2026-01-14

### Phase 1: HTTP Single-Region Implementation

**First working version of fly-benchmark-engine**

#### Added
- **CLI** (`fly-bench`) with `run` and `validate` commands
- **YAML Configuration Parsing**
  - System config (Docker image, port, environment, health check)
  - Topology config (machines, regions, CPU, memory)
  - Workload config (HTTP protocol, duration, rate, operations)
- **Fly.io API Client**
  - Create/delete apps
  - Create/delete/wait for machines
  - Auto-cleanup on completion
- **HTTP Workload Driver**
  - GET/POST/PUT/DELETE/PATCH/HEAD methods
  - Rate limiting with governor
  - Weighted operation selection
  - HDR histogram for latency percentiles
- **Metrics Collection**
  - Throughput (ops/sec)
  - Latency percentiles (p50, p95, p99)
  - Success rate
  - Cost estimation
  - JSON output format
- **Example Configs**
  - `examples/nginx/` - Simple HTTP benchmark

#### Project Structure
```
fly-benchmark-engine/
├── Cargo.toml
├── src/
│   ├── main.rs           # CLI entry point
│   ├── lib.rs            # Library exports
│   ├── cli.rs            # Clap CLI definitions
│   ├── config/           # YAML parsing
│   ├── fly/              # Fly.io API client
│   ├── workload/         # HTTP driver
│   └── metrics/          # Result aggregation
├── examples/nginx/       # Example configs
└── tests/                # 15 unit tests
```

#### Usage
```bash
# Validate configs
fly-bench validate -s system.yaml -t topology.yaml -w workload.yaml

# Dry run (no deployment)
fly-bench run -s system.yaml -t topology.yaml -w workload.yaml --dry-run

# Full run (requires FLY_API_TOKEN)
fly-bench run -s system.yaml -t topology.yaml -w workload.yaml -o results.json
```

#### Tests
- 15 unit tests passing
- Config parsing tests
- HTTP driver tests with wiremock
- Metrics serialization tests

---

## [Unreleased]

### Design Phase - 2026-01-14

**Complete design and architecture for generic distributed benchmarking framework**

#### Core Abstractions
- **System** - Any Docker image + port + health check
- **Topology** - Machine layout across Fly.io regions with configurable specs
- **Workload** - Protocol-specific operations (HTTP, TCP, custom drivers)
- **Metrics** - Standard JSON output (throughput, latency, errors, cost)

#### Configuration Dimensions
- Machine size (CPU: 1-8 cores, Memory: 512MB-8GB)
- Operating system (Debian, Ubuntu, Alpine)
- Language version (Node 18/20/22, Python 3.9/3.10/3.11, etc.)
- Disk configuration (size, type, IOPS)
- Network configuration (bandwidth, IPv6)
- Application configuration (workers, cache, connection pools)

#### Generic Framework Design
- Works with ANY Docker image (not just Redis/redlite)
- ANY protocol (HTTP, TCP, custom via WorkloadDriver trait)
- Matrix testing across all dimensions
- Cost estimation before running
- Real network conditions (multi-region, cross-datacenter)

#### DST Framework Integration
- Positioned as PERFORMANCE testing tool
- Complementary to CORRECTNESS tools (madsim, Jepsen, Antithesis)
- Clear testing workflow: unit tests → DST → performance → monitoring
- Proposed madsim Python bindings as future project

#### Inspiration
- [FoundationDB](https://apple.github.io/foundationdb/testing.html) - Pioneered deterministic simulation
- [TigerBeetle](https://github.com/tigerbeetle/tigerbeetle) - VOPR testing framework
- [Antithesis](https://antithesis.com) - Commercial DST platform

#### Documentation
- **README.md** (12KB) - Complete concept, design, usage guide
  - Core abstractions explained
  - Configuration dimensions with examples
  - Use cases (DB testing, API load testing, tech comparison)
  - CLI commands reference
  - Testing philosophy and workflow
  - Comparison with other tools

- **ROADMAP.md** (6KB) - 11 phases of development
  - Phase 1: HTTP single-region (Week 1)
  - Phase 2: Multi-region support (Week 2)
  - Phase 3: TCP protocols (Week 3)
  - Phase 4: Configuration matrix (Week 4)
  - Phases 5-11: Advanced features (OS config, adapters, topologies, reporting, CI/CD, community)

- **CHANGELOG.md** - This file
- **NEXT_SESSION.txt** - Handoff prompt with options and context

#### Origin Story
- Originally built for [redlite](https://github.com/russellromney/redlite) benchmarking
- Abstracted to work with any project/protocol
- Fills gap: cheap performance testing under real network conditions

#### Project Structure
```
fly-benchmark-engine/
├── README.md           - Complete guide
├── ROADMAP.md          - Future plans
├── CHANGELOG.md        - This file
├── NEXT_SESSION.txt    - Session handoff
├── Cargo.toml          - Rust project skeleton
├── .gitignore          - Standard ignores
├── topologies/         - Example configs (future)
├── examples/           - Usage examples (future)
└── docs/               - Extended docs (future)
```

#### Status
- ✅ Design complete
- ✅ Documentation comprehensive
- ⏸️ Implementation not started
- 📋 Next: Phase 1 (HTTP single-region) or redlite example

---

## Future Changelog Format

Once implementation begins:

### [0.1.0] - YYYY-MM-DD

#### Added
- Feature X
- Feature Y

#### Changed
- Thing A
- Thing B

#### Fixed
- Bug 1
- Bug 2

#### Removed
- Deprecated feature Z
