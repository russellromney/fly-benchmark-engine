# Testing Strategy

## Current Test Coverage

The project has **44 passing unit tests** that cover:

✅ **Configuration parsing** - YAML deserialization, validation
✅ **Data structures** - Config objects, metrics, state tracking
✅ **Helper functions** - Metrics aggregation, weight selection
✅ **Protocol types** - Serialization/deserialization of request/response types
✅ **HTTP endpoints** (basic) - Health checks, request structure

## What's NOT Tested

The current tests are **shallow smoke tests**. They verify basic functionality but do NOT test:

❌ **Orchestration workflow** - The core `PoolOrchestrator::run()` method
❌ **Fly API interactions** - Machine starting, listing, state polling
❌ **Runner endpoints** - Binary deployment, workload execution
❌ **Error handling** - Timeouts, failures, partial client failures
❌ **Network calls** - HTTP client behavior, retries
❌ **State management** - Machine lifecycle, process tracking

## Integration Tests Needed for Production

To properly test the orchestration workflow, you would need:

### 1. Mock Fly API Server

```rust
#[tokio::test]
async fn test_orchestrator_starts_machines() {
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use wiremock::matchers::{method, path};

    let mock_fly = MockServer::start().await;

    // Mock: GET /apps/{app}/machines
    Mock::given(method("GET"))
        .and(path("/apps/test-pool/machines"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "id": "machine-1",
                "name": "iad-lg",
                "region": "iad",
                "state": "stopped"
            }
        ])))
        .mount(&mock_fly)
        .await;

    // Mock: POST /apps/{app}/machines/{id}/start
    Mock::given(method("POST"))
        .and(path("/apps/test-pool/machines/machine-1/start"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&mock_fly)
        .await;

    // Mock: GET /apps/{app}/machines/{id}/wait?state=started
    Mock::given(method("GET"))
        .and(path("/apps/test-pool/machines/machine-1/wait"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "machine-1",
            "state": "started"
        })))
        .mount(&mock_fly)
        .await;

    // Test orchestrator with mocked client
    let fly_client = FlyClient::with_base_url(&mock_fly.uri());
    let orchestrator = PoolOrchestrator::with_client(fly_client);

    // ... rest of test
}
```

### 2. Mock Runner Endpoints

```rust
#[tokio::test]
async fn test_orchestrator_deploys_binary() {
    let mock_runner = MockServer::start().await;

    // Mock: POST /deploy
    Mock::given(method("POST"))
        .and(path("/deploy"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": "ready",
            "pid": 1234,
            "startup_ms": 500,
            "health_check_passed": true
        })))
        .expect(1) // Verify called exactly once
        .mount(&mock_runner)
        .await;

    // ... test that binary is base64 encoded and POSTed correctly
}
```

### 3. End-to-End Integration Test

```rust
#[tokio::test]
async fn test_full_orchestration_workflow() {
    // This would require:
    // 1. Mock Fly API (list, start, wait)
    // 2. Mock runner /deploy endpoint
    // 3. Mock runner /run endpoint
    // 4. Mock target server (what the workload hits)

    // Verify:
    // - Machines started in correct order
    // - Binary deployed successfully
    // - Workload sent to all clients
    // - Metrics aggregated correctly
    // - Results returned with proper structure
}
```

### 4. Error Handling Tests

```rust
#[tokio::test]
async fn test_orchestrator_handles_missing_machine() {
    // Mock: GET /machines returns empty list
    // Verify: Error message says "machine 'iad-lg' not found"
}

#[tokio::test]
async fn test_orchestrator_handles_deploy_failure() {
    // Mock: POST /deploy returns 500 error
    // Verify: Error propagated correctly
}

#[tokio::test]
async fn test_orchestrator_handles_partial_client_failure() {
    // Mock: 2/3 clients succeed, 1 fails
    // Verify: Results aggregated from successful clients
    // Verify: Error logged but doesn't fail entire run
}
```

### 5. Performance Tests

```rust
#[tokio::test]
async fn test_machines_started_in_parallel() {
    // Verify start_machines() calls all machines concurrently, not sequentially
    // Measure: Should take ~1x start time, not N*start_time
}
```

## Manual Testing Checklist

Until integration tests are implemented, manual testing is required:

- [ ] Create pool with `fly-bench pool create`
- [ ] List pool status to verify machines created
- [ ] Build a test binary (e.g., simple HTTP server)
- [ ] Run single-region benchmark: `fly-bench pool run --server iad-lg --server-binary ./server --workload workload.yaml`
- [ ] Run multi-region benchmark with `--clients iad-sm,fra-sm,nrt-sm`
- [ ] Verify metrics are collected from all regions
- [ ] Verify machines auto-stop after benchmark
- [ ] Test error scenarios:
  - Invalid machine name
  - Binary file not found
  - Binary over 10MB
  - Server fails to start
  - Server fails health check
  - Workload fails

## Testing Strategy for Next Phases

### Phase 2.5d - Developer Experience
- Mock tests for `fly-bench deploy`, `status`, `stop` commands
- Verify process lifecycle management

### Phase 3 - TCP Protocol Support
- TCP driver unit tests
- Connection pooling tests
- Framing strategy tests

### Phase 4 - Configuration Matrix
- Matrix expansion tests
- Variable substitution tests
- Parallel execution tests

## Running Tests

```bash
# Run all unit tests
cargo test

# Run tests with output
cargo test -- --nocapture

# Run specific test
cargo test test_aggregate_metrics_multiple

# Run tests for specific module
cargo test pool::orchestrator

# Check test coverage (requires cargo-tarpaulin)
cargo tarpaulin --out Html
```

## Test-Driven Development Workflow

For new features:

1. **Write test first** (may fail to compile)
2. **Write minimal code** to make test compile
3. **Run test** - should fail
4. **Implement feature**
5. **Run test** - should pass
6. **Refactor** while keeping tests green
7. **Add edge case tests**

## Contributing Tests

When adding integration tests:

1. Use `wiremock` for HTTP mocking
2. Use `tempfile` for temporary files
3. Use `tokio::test` for async tests
4. Isolate tests (no shared state)
5. Clean up resources in tests
6. Use descriptive test names: `test_<component>_<scenario>_<expected_result>`

Example:
```rust
#[tokio::test]
async fn test_orchestrator_deploy_binary_larger_than_10mb_returns_error() {
    // ...
}
```
