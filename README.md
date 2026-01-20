# fly-benchmark-engine

Distributed benchmarking on Fly.io. Deploy binaries to machines across regions, run workloads, collect metrics.

## Installation

```bash
cargo install fly-benchmark-engine

# Or from source
git clone https://github.com/russellromney/fly-benchmark-engine
cd fly-benchmark-engine
cargo build --release
```

Requires `FLY_API_TOKEN` environment variable.

## Commands

### Pool Management

Pre-provision machines for fast iteration:

```bash
# Create pool from config
fly-bench pool setup --name my-pool --regions iad,fra --runners-per-region 2

# Check pool status
fly-bench pool status --app my-pool

# Destroy pool
fly-bench pool destroy --app my-pool
```

### Run Benchmarks

```bash
# Single benchmark using pool
fly-bench pool run \
  --app my-pool \
  --server iad-1 \
  --server-binary ./my-server \
  --server-port 8080 \
  --clients fra-1,nrt-1 \
  --workload workload.yaml

# Direct machine interaction
fly-bench deploy --app my-pool --machine iad-1 --binary ./my-server --port 8080
fly-bench status --app my-pool --machine iad-1
fly-bench stop --app my-pool --machine iad-1
fly-bench logs --app my-pool --machine iad-1
```

### Configuration Matrix

Test multiple configurations with Cartesian product expansion:

```bash
fly-bench matrix \
  --app my-pool \
  --server-binary ./my-server \
  --server-port 8080 \
  --workload workload.yaml \
  --variables "cpu=2,4,8" \
  --variables "memory=256,512" \
  --parallel 4 \
  --optimize p99
```

Flags:
- `--variables "name=val1,val2"` - Define matrix variables (repeatable)
- `--parallel N` - Run N cells concurrently (works with `--use-orchestrator`)
- `--optimize <p50|p99|throughput|mean>` - Metric to optimize (default: p99)
- `--dry-run` - Preview matrix without execution
- `--system <path>` - Optional system.yaml with variable substitution
- `--topology <path>` - Optional topology.yaml with variable substitution
- `--output <path>` - Write results to file
- `--format <table|json>` - Output format

## Configuration

### workload.yaml

```yaml
protocol: http
duration: 60s
rate_per_client: 1000

operations:
  - name: get-user
    method: GET
    path: /api/users/{{random:1000}}
    weight: 70
  - name: create-user
    method: POST
    path: /api/users
    body: '{"name": "user{{random}}"}'
    weight: 30
```

### system.yaml

```yaml
name: my-app
image: myapp:latest
port: 8080
environment:
  WORKERS: "4"
health_check:
  path: /health
  interval_seconds: 5
```

### topology.yaml

```yaml
name: multi-region
machines:
  - name: server
    role: server
    region: iad
    cpu: 4
    memory_mb: 4096
  - name: client-eu
    role: client
    region: fra
    cpu: 1
    memory_mb: 512
```

### pool.yaml

```yaml
name: dev-pool
app: fly-bench-pool
organization: personal

defaults:
  cpu: 1
  memory_mb: 256
  auto_stop: true

machines:
  - name: iad-1
    region: iad
  - name: fra-1
    region: fra
  - name: iad-lg
    region: iad
    cpu: 4
    memory_mb: 4096
```

## Variable Substitution

Variables can be used in workload.yaml, system.yaml, and topology.yaml:

```yaml
# Syntax
${var}           # Replaced with value, unchanged if not defined
${var:default}   # Replaced with value, uses default if not defined

# Example
protocol: http
duration: ${duration:60}s
rate_per_client: ${rate:100}
```

Variables are set via `--variables` flag or `--server-env`:

```bash
fly-bench matrix \
  --workload workload.yaml \
  --variables "rate=100,500,1000" \
  --variables "duration=30,60" \
  --server-env "WORKERS=${workers:4}"
```

## Output

### Metrics (JSON)

```json
{
  "total_requests": 125000,
  "successful_requests": 124937,
  "failed_requests": 63,
  "duration_seconds": 60.0,
  "requests_per_second": 2083.0,
  "latency_ms": {
    "p50": 2.1,
    "p95": 8.3,
    "p99": 15.7,
    "mean": 3.2
  },
  "by_region": {
    "iad": {"p50": 2.0, "p99": 10.2, "rps": 800},
    "fra": {"p50": 45.3, "p99": 120.5, "rps": 200}
  }
}
```

### Matrix Output

```
  cpu   memory   p50 (ms)   p99 (ms)   throughput
  2     256      15.20      45.10      1200
  2     512      12.80      38.20      1450
  4     256      10.10      28.50      2100
  4     512       8.50      22.10      2650  <- BEST

Best Configuration (optimizing for P99):
  cpu: 4, memory: 512
```

## Runner Mode

Machines run an HTTP server that accepts binary deployments:

```bash
fly-bench runner --port 4444
```

Endpoints:
- `POST /deploy` - Deploy and run a binary
- `GET /status` - Current process info
- `POST /stop` - Stop current process
- `POST /run` - Execute benchmark workload
- `GET /health` - Health check

## Architecture

```
┌─────────────────────────────────────────────────────┐
│            Orchestrator (on Fly.io)                 │
│  ┌──────────┐  ┌──────────────┐  ┌────────────┐    │
│  │ SQLite DB│◄─│ LeaseManager │◄─│  RunQueue  │    │
│  └──────────┘  └──────────────┘  └────────────┘    │
│                        │                            │
│                        ▼                            │
│               ┌──────────────────┐                  │
│               │   REST API       │                  │
│               └──────────────────┘                  │
└───────────────────────┬─────────────────────────────┘
                        │
        ┌───────────────┼───────────────┐
        ▼               ▼               ▼
┌──────────────┐ ┌──────────────┐ ┌──────────────┐
│  iad-runner  │ │  fra-runner  │ │  nrt-runner  │
│  (leased)    │ │  (leased)    │ │  (available) │
└──────────────┘ └──────────────┘ └──────────────┘
```

- Orchestrator manages run queue, machine leases, and result aggregation
- Runners accept binary deployments and execute workloads
- Machines auto-discovered via Fly API on orchestrator startup
- Leases have TTL with automatic cleanup

## Project Structure

```
src/
├── main.rs           # CLI entry point
├── cli.rs            # Clap definitions
├── config/           # YAML parsing (system, topology, workload)
├── client/           # Runner HTTP server and protocol
├── fly/              # Fly.io API client
├── pool/             # Pool management, leases, run queue
├── workload/         # HTTP driver
├── metrics/          # Result aggregation
└── storage/          # Tigris S3 client
```

## Testing

```bash
# Run all tests
cargo test

# Run with output
cargo test -- --nocapture

# Run specific module tests
cargo test config::workload
cargo test workload::tcp
```

## Status

- HTTP workload driver with rate limiting
- TCP protocol support with configurable framing
- Multi-region benchmarking
- Pool-based machine management with leases
- Configuration matrix with parallel execution
- Variable substitution with defaults
- SSE streaming for real-time metrics
- 100+ unit tests

See [CHANGELOG.md](./CHANGELOG.md) for version history.

## License

Apache 2.0
