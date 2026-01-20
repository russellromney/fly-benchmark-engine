# Integration Testing with Real Fly Machines

**Status: Fully Implemented (Phase 2.5c.1 - 2026-01-17)**

This directory contains **real end-to-end integration tests** that use actual Fly.io infrastructure to verify the orchestration workflow.

## Implementation Status

| Test | Status | Description |
|------|--------|-------------|
| `test_end_to_end_go_deployment` | Implemented | Single-region Go server benchmark |
| `test_end_to_end_multi_region` | Implemented | Multi-region benchmark (iad, fra, nrt) |
| `test_error_handling_missing_machine` | Implemented | Error handling for nonexistent machines |
| `test_error_handling_binary_not_found` | Implemented | Error handling for missing binaries |
| `test_environment_variables` | Implemented | Custom environment variable passing |
| `test_pool_list_and_status` | Implemented | Pool status verification |
| `test_workload_config_parsing` | Implemented | Config parsing validation |
| `test_pool_config_parsing` | Implemented | Pool config validation |

## Philosophy

**Mock tests are incomplete.** They verify your code calls the right functions, but don't prove:
- The Fly API works as expected
- Binary deployment handles real files correctly
- Health checks work with network latency
- Workload execution aggregates real HTTP responses

**Real integration tests** using actual Fly machines give confidence that **the entire system works**.

## Cost Structure

| Test Type | Duration | Machines | Cost per Run |
|-----------|----------|----------|--------------|
| Single-region | ~20s | 1 | $0.0002 |
| Multi-region | ~30s | 4 | $0.0003 |
| Full suite | ~2min | 4 | $0.001 |

**Monthly costs:**
- Daily runs (1x/day): ~$0.03/month
- CI runs (5x/day on main): ~$0.15/month
- Developer runs (10x/week): ~$0.04/month

**Total: ~$0.20/month for comprehensive integration testing**

Compare to: Manual testing = hours of dev time.

## Quick Start

### 1. Setup

```bash
# Set Fly API token
export FLY_API_TOKEN="your_token_here"

# Create test pool (one-time setup)
cd fly-benchmark-engine
cargo run -- pool create --config tests/fixtures/pool-test.yaml

# Verify pool created
cargo run -- pool list --app fly-bench-test-pool
```

### 2. Build Test Fixtures

```bash
# Build Go server
cd tests/fixtures/go-server
GOOS=linux GOARCH=amd64 go build -o server main.go
```

### 3. Manual Test Run

```bash
# Run single-region benchmark
cargo run -- pool run \
  --app fly-bench-test-pool \
  --server iad-lg \
  --server-binary ./tests/fixtures/go-server/server \
  --server-port 8080 \
  --server-health-path /health \
  --workload tests/fixtures/go-server/workload.yaml \
  --output test-results.json

# Verify results
cat test-results.json | jq .
```

### 4. Run Integration Tests

```bash
# Run all integration tests
cargo test --ignored -- --nocapture

# Run specific test
cargo test --ignored test_end_to_end_go_deployment -- --nocapture
```

## Test Fixtures

### Go Server

**Location:** `tests/fixtures/go-server/`

Simple HTTP server implementing:
- `GET /health` - Health check
- `GET /` - Fast response (~1ms)
- `GET /slow` - Slow response (100ms)
- `GET /error` - Returns 500

**Why Go?**
- Compiles to static binary
- Fast startup
- Cross-platform (easy to build linux/amd64 from any OS)
- Minimal dependencies

### Python Server

**Location:** `tests/fixtures/python-server/`

Same endpoints as Go, using FastAPI + uvicorn.

**Why Python?**
- Tests interpreted language deployment
- Requires dependency installation (uv)
- Different deployment strategy (script vs binary)
- Common use case for serverless

## Test Scenarios

### Scenario 1: Single-Region Deployment ✅

**Goal:** Verify basic orchestration works.

**Steps:**
1. Deploy Go server to iad-lg
2. Run workload from same machine (server acts as client)
3. Verify health check passed
4. Verify metrics collected

**Expected Results:**
```json
{
  "benchmark_id": "pool_abc123",
  "aggregate": {
    "total_operations": 1000,
    "success_rate": 1.0,
    "latency_p50_ms": 5.0
  },
  "by_region": {
    "iad": { ... }
  }
}
```

### Scenario 2: Multi-Region Deployment ✅

**Goal:** Verify distributed workload execution.

**Steps:**
1. Deploy server to iad-lg
2. Run workload from iad-sm, fra-sm, nrt-sm
3. Verify all clients executed workload
4. Verify regional latency differences

**Expected Results:**
- 3 regions in `by_region`
- Frankfurt (fra) latency > Virginia (iad)
- Tokyo (nrt) latency > Virginia (iad)

### Scenario 3: Error Handling ✅

**Test Cases:**
- Missing machine name → Clear error
- Binary not found → File error
- Server fails health check → Health check timeout
- Client fails during workload → Partial success

### Scenario 4: Performance Validation ⚡

**Verify:**
- Machines start in parallel (3 machines in ~10s, not 30s)
- Binary deployment is fast (<5s for 5MB binary)
- Workload execution is concurrent across clients

## Integration Test Structure

```
tests/
├── integration/
│   └── test_pool_orchestration.rs  # Integration test suite
└── fixtures/
    ├── go-server/                  # Compiled binary test
    │   ├── main.go
    │   ├── go.mod
    │   └── workload.yaml
    ├── python-server/              # Interpreted language test
    │   ├── server.py
    │   ├── pyproject.toml
    │   └── workload.yaml
    ├── pool-test.yaml              # Test pool configuration
    └── README.md                   # Fixture documentation
```

## Running in CI/CD

### GitHub Actions

```yaml
name: Integration Tests

on:
  push:
    branches: [main]
  workflow_dispatch:

jobs:
  integration:
    runs-on: ubuntu-latest
    if: github.ref == 'refs/heads/main'

    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable

      - name: Build Go test server
        run: |
          cd tests/fixtures/go-server
          GOOS=linux GOARCH=amd64 go build -o server main.go

      - name: Create test pool
        env:
          FLY_API_TOKEN: ${{ secrets.FLY_API_TOKEN }}
        run: |
          cargo run -- pool create --config tests/fixtures/pool-test.yaml

      - name: Run integration tests
        env:
          FLY_API_TOKEN: ${{ secrets.FLY_API_TOKEN }}
        run: cargo test --ignored -- --nocapture

      - name: Cleanup
        if: always()
        env:
          FLY_API_TOKEN: ${{ secrets.FLY_API_TOKEN }}
        run: |
          cargo run -- pool destroy --app fly-bench-test-pool --force
```

**When to Run:**
- ✅ On main branch (after PR merge)
- ✅ Manual trigger (workflow_dispatch)
- ❌ Not on every PR (too expensive)

## Implementing New Tests

### Template for Real Integration Test

```rust
#[tokio::test]
#[ignore]
async fn test_my_scenario() {
    // 1. Prerequisites
    check_fly_token();

    // 2. Setup
    let pool_config = fixtures_dir().join("pool-test.yaml");
    let manager = PoolManager::new()?;
    manager.create(&PoolConfig::from_file(&pool_config)?, None).await?;

    // 3. Run orchestration
    let orchestrator = PoolOrchestrator::new()?;
    let result = orchestrator.run(PoolRunConfig {
        // ... configuration
    }).await?;

    // 4. Assertions
    assert!(result.aggregate.success_rate > 0.99);
    assert!(result.aggregate.total_operations > 0);

    // 5. Cleanup
    manager.destroy("fly-bench-test-pool", true).await?;
}
```

### Test Guidelines

1. **Always cleanup** - Use `if: always()` in CI to destroy pool even on failure
2. **Check prerequisites** - Verify FLY_API_TOKEN before running
3. **Use #[ignore]** - Don't run on `cargo test` (require `--ignored`)
4. **Descriptive names** - `test_<component>_<scenario>_<expected>`
5. **Document costs** - Add comment with estimated cost per run

## Troubleshooting

### "Pool already exists" error

```bash
# Destroy existing pool first
cargo run -- pool destroy --app fly-bench-test-pool --force

# Create new pool
cargo run -- pool create --config tests/fixtures/pool-test.yaml
```

### "Health check timeout" error

- Verify server starts locally: `./tests/fixtures/go-server/server`
- Check health endpoint: `curl http://localhost:8080/health`
- Increase timeout in runner code if needed

### Machines don't auto-stop

- Verify `auto_stop: true` in pool config
- Check Fly.io console for machine state
- Manual stop: `cargo run -- pool stop --app fly-bench-test-pool iad-lg`

### CI tests fail but local tests pass

- Verify GitHub secret `FLY_API_TOKEN` is set
- Check Fly.io organization permissions
- Verify pool was cleaned up from previous run

## Future Enhancements

### Phase 2.5d - Developer Experience
- [ ] `fly-bench test` command to run integration tests
- [ ] Automatic pool creation/cleanup
- [ ] Test result caching
- [ ] Parallel test execution

### Phase 3 - More Test Fixtures
- [ ] Redis server fixture (TCP protocol)
- [ ] PostgreSQL fixture (database benchmarks)
- [ ] WebSocket server fixture
- [ ] gRPC server fixture

### Phase 4 - CI/CD Integration
- [ ] Benchmark regression testing
- [ ] Performance baseline tracking
- [ ] Automatic performance reports
- [ ] Slack/Discord notifications on regressions

## Contributing

When adding new features:

1. **Add test fixture** if needed (new protocol, new deployment type)
2. **Write integration test** that uses real Fly machines
3. **Update CI workflow** to include new test
4. **Document cost** estimate for new test

**Remember:** Integration tests > Mock tests for distributed systems.
