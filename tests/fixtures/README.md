# Test Fixtures for Integration Testing

This directory contains toy server implementations for testing the full orchestration workflow with real Fly machines.

## Quick Start

### Prerequisites

1. Set up Fly API token:
   ```bash
   export FLY_API_TOKEN="your_token_here"
   ```

2. Create test pool:
   ```bash
   cd /path/to/fly-benchmark-engine
   cargo run -- pool create --config tests/fixtures/pool-test.yaml
   ```

3. Verify pool created:
   ```bash
   cargo run -- pool list --app fly-bench-test-pool
   ```

## Test Servers

### Go Server (Compiled Binary)

**Build:**
```bash
cd tests/fixtures/go-server
GOOS=linux GOARCH=amd64 go build -o server main.go
```

**Run locally:**
```bash
./server  # Starts on port 8080
curl http://localhost:8080/health
```

**Deploy to Fly pool:**
```bash
cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./tests/fixtures/go-server/server \
  --server-port 8080 \
  --server-health-path /health \
  --workload tests/fixtures/go-server/workload.yaml \
  --output results.json
```

**Endpoints:**
- `GET /health` → 200 OK
- `GET /` → 200 "Hello from Go server!"
- `GET /slow` → 200 after 100ms
- `GET /error` → 500 Internal Error

### Python Server (Interpreted)

**Setup locally:**
```bash
cd tests/fixtures/python-server
uv run python server.py
```

**Deploy to Fly pool:**
```bash
# Note: Currently requires Python script deployment support
# Coming in Phase 2.5d

cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./tests/fixtures/python-server/server.py \
  --server-port 8080 \
  --server-args "uv run python server.py --host 0.0.0.0 --port 8080" \
  --server-env "PYTHONUNBUFFERED=1" \
  --server-health-path /health \
  --workload tests/fixtures/python-server/workload.yaml
```

**Endpoints:** Same as Go server

## Test Scenarios

### Scenario 1: Single-Region Benchmark

Tests basic orchestration: deploy server, run workload from server machine as client.

```bash
cd tests/fixtures/go-server
GOOS=linux GOARCH=amd64 go build -o server main.go

cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./server \
  --server-port 8080 \
  --server-health-path /health \
  --workload workload.yaml

# Should complete in ~15-20 seconds
# Verify: Health check passed, metrics collected
```

### Scenario 2: Multi-Region Benchmark

Tests distributed workload execution across 3 regions.

```bash
cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./tests/fixtures/go-server/server \
  --server-port 8080 \
  --server-health-path /health \
  --clients iad-sm,fra-sm,nrt-sm \
  --workload tests/fixtures/go-server/workload.yaml \
  --output multi-region-results.json

# Should complete in ~20-30 seconds
# Verify: 3 regions in by_region results
# Verify: fra and nrt have higher latency than iad
```

### Scenario 3: Environment Variables

Tests environment variable passing to server.

```bash
cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./tests/fixtures/go-server/server \
  --server-port 8080 \
  --server-env "LOG_LEVEL=debug" \
  --server-env "CUSTOM_VAR=test123" \
  --workload tests/fixtures/go-server/workload.yaml
```

### Scenario 4: Error Handling

Test various error conditions:

```bash
# Missing machine
cargo run -- pool run --app fly-bench-test-pool --server nonexistent --server-binary ./server --workload workload.yaml
# Expected: Error: "Server machine 'nonexistent' not found in pool"

# Binary not found
cargo run -- pool run --app fly-bench-test-pool --server iad-lg --server-binary ./missing --workload workload.yaml
# Expected: Error: "Failed to read binary: ..."

# Invalid workload config
cargo run -- pool run --app fly-bench-test-pool --server iad-lg --server-binary ./server --workload missing.yaml
# Expected: Error: "Failed to load workload config..."
```

## Cleanup

After testing:

```bash
# Destroy test pool
cargo run -- pool destroy --app fly-bench-test-pool --force
```

## Cost Estimation

- Pool creation: 4 machines × $0.003/hour = $0.012/hour
- Single test run: ~30 seconds = $0.0001
- 10 test runs: ~$0.001
- Daily testing (5 runs): ~$0.005/day = $0.15/month

Keep machines stopped when not testing to avoid charges.

## Integration Tests

Automated integration tests using these fixtures:

```bash
# Run integration tests (requires FLY_API_TOKEN)
cargo test --ignored -- --nocapture

# Run specific integration test
cargo test --ignored test_end_to_end_go_deployment -- --nocapture
```

See `tests/integration/` for test implementations.

## Troubleshooting

**Problem:** Pool creation fails with "app already exists"

**Solution:**
```bash
cargo run -- pool destroy --app fly-bench-test-pool --force
cargo run -- pool create --config tests/fixtures/pool-test.yaml
```

**Problem:** Server deployment fails with "health check timeout"

**Solution:**
- Verify server binary starts correctly locally
- Check health endpoint returns 200 OK
- Increase health check timeout in runner code

**Problem:** Machines don't auto-stop

**Solution:**
- Verify `auto_stop: true` in pool-test.yaml
- Check Fly.io console for machine state
- Manually stop: `cargo run -- pool stop --app fly-bench-test-pool iad-lg`
