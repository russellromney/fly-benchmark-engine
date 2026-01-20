# Roadmap

Future features and plans for fly-benchmark-engine.

For completed work, see [CHANGELOG.md](CHANGELOG.md).

---

## Completed Phases

| Phase | Description | Version | Date |
|-------|-------------|---------|------|
| 1 | HTTP Single-Region | v0.1.0 | 2026-01-14 |
| 2 | Multi-Region Support | v0.2.0 | 2026-01-14 |
| 2.5a | Runner Mode | v0.2.1 | 2026-01-14 |
| 2.5b | Pool Management | v0.2.2 | 2026-01-14 |
| 2.5c | Pool-Based Orchestration | v0.2.3 | 2026-01-14 |
| 2.5d | Developer Experience Commands | v0.2.10 | 2026-01-17 |
| 2.6 | Run-Based Lease System | v0.2.4-v0.2.6 | 2026-01-15-17 |
| 2.7 | DST Integration | v0.2.7 | 2026-01-17 |
| 2.8 | DST Results via SQLite + Litestream | v0.2.8 | 2026-01-17 |
| 4 | Configuration Matrix | v0.2.11 | 2026-01-17 |
| 4.4b | Parallel Matrix Execution | v0.2.12 | 2026-01-17 |
| 4.7 | Enhanced Variable Substitution | v0.2.13 | 2026-01-18 |
| 4.8 | SSE Streaming for Real-Time Metrics | v0.2.14 | 2026-01-18 |
| 4.11 | Comparison Mode | v0.2.17 | 2026-01-20 |
| 3 | TCP Protocol Support | v0.2.18 | 2026-01-20 |

---

## Phase 4.11: Comparison Mode

**Status:** ✅ Complete

**Goal:** Compare two benchmark results side-by-side with visual indicators

**Implementation:**
- [x] Add `compare` subcommand to CLI
- [x] Support loading from JSON files (via `--output`)
- [x] Support loading from run IDs (via orchestrator API)
- [x] Comparison diff logic (baseline vs candidate)
- [x] Table output format (default)
- [x] JSON output format (for automation)
- [x] Markdown output format (for PR comments)
- [x] Show absolute diff and percentage change
- [x] Visual indicators for improvements/regressions

**CLI Design:**
```bash
# Compare two local JSON files
fly-bench compare results/baseline.json results/candidate.json

# Compare two run IDs from a pool
fly-bench compare run_abc123 run_def456 --pool my-bench-pool

# Output as Markdown for PR comments
fly-bench compare run_abc123 run_def456 --pool my-bench-pool --format markdown
```

**Example Output:**
```
Comparison: run_abc123 vs run_def456
================================================================================
Metric                       Baseline    Candidate         Diff     Change
------------------------- ------------ ------------ ------------ ---------- ------
Throughput (ops/sec)          1250.00      1450.00      +200.00     +16.0%    OK
Latency p50 (ms)                 2.50         2.10        -0.40     -16.0%    OK
Latency p95 (ms)                 8.00         7.20        -0.80     -10.0%    OK
Latency p99 (ms)                15.00        14.50        -0.50      -3.3%    OK
Success Rate                    99.50        99.80        +0.30      +0.3%    OK
Total Operations             75000.00     87000.00    +12000.00     +16.0%    OK
================================================================================
Summary: 6 improvements, 0 regressions
```

**Value:** Essential for open source adoption - enables users to measure "before vs after" performance changes, perfect for CI/CD integration and PR reviews.

---

## Phase 3: TCP Protocol Support

**Status:** ✅ Complete

**Goal:** Generic TCP protocol support for benchmarking databases and distributed systems

**Implementation:**
- [x] Extend WorkloadConfig with TCP-specific fields (`send`, `expect`, `expect_pattern`)
- [x] Add FramingStrategy enum (newline, CRLF, length-prefix, fixed-size, none)
- [x] Create TcpDriver implementing WorkloadDriver trait
- [x] TCP connection pool management
- [x] Framing strategy implementations
- [x] Variable substitution in TCP operations ({{random}}, {{random:N}})
- [x] Protocol dispatch in client server (HTTP vs TCP)
- [x] Unit tests for framing strategies
- [x] Example workload files (Redis RESP, simple TCP echo)

**CLI Design:**
```bash
# Benchmark Redis using TCP protocol
fly-bench pool run \
  --app redis-pool \
  --server-binary redis-server \
  --server-port 6379 \
  --workload examples/redis/workload-tcp.yaml
```

**Example Workload (Redis):**
```yaml
protocol: tcp
duration: 30s
rate_per_client: 1000
connections_per_client: 10
framing: crlf

operations:
  - name: redis-set
    send: "*3\r\n$3\r\nSET\r\n$5\r\nkey_{{random:10000}}\r\n$5\r\nvalue\r\n"
    expect: "+OK\r\n"
    weight: 30
  - name: redis-get
    send: "*2\r\n$3\r\nGET\r\n$5\r\nkey_{{random:10000}}\r\n"
    expect_pattern: "^\\$\\d+\r\n.*\r\n$"
    weight: 70
```

**Value:** Enables benchmarking of any TCP-based system (Redis, Postgres, MySQL, MongoDB, custom protocols). Generic framing strategies make it protocol-agnostic - users define the wire protocol in YAML, no code changes needed.

**Note:** Protocol-specific adapters (Phase 6) will build on this foundation to provide easier configuration for common systems.

---

## Phase 5: Advanced Configuration Dimensions

**Status:** Planned

**Goal:** Support more configuration options

- [ ] OS/kernel selection (Debian, Ubuntu, Alpine)
- [ ] Disk size and type configuration
- [ ] Network bandwidth limits
- [ ] IPv6 support
- [ ] Custom base images

**Example:**
```yaml
machines:
  - name: server
    base_os: ubuntu-24.04
    disk_gb: 50
    disk_type: nvme
    bandwidth_mbps: 1000
    ipv6: true
```

---

## Phase 6: Protocol Adapters

**Status:** Planned

**Goal:** Built-in support for common protocols

- [ ] Postgres adapter (pgwire protocol)
- [ ] MySQL adapter
- [ ] Redis adapter (RESP protocol)
- [ ] gRPC adapter
- [ ] WebSocket adapter
- [ ] MongoDB adapter

**Plugin System:**
- [ ] Define `WorkloadDriver` trait
- [ ] Adapter registry
- [ ] Community adapter contributions

---

## Phase 7: Advanced Topologies

**Status:** Planned

**Goal:** More complex deployment scenarios

- [ ] Cluster topologies (N-node setups)
- [ ] Load balancer support
- [ ] Auto-scaling groups
- [ ] Fault injection (network delays, partitions)
- [ ] Chaos engineering scenarios

**Example:**
```yaml
# topology-chaos.yaml
name: network-partition-test
machines:
  - name: node-1
    region: iad
  - name: node-2
    region: ord
  - name: node-3
    region: dfw
chaos:
  - type: network-partition
    duration: 30s
    partitions: [[node-1], [node-2, node-3]]
```

---

## Phase 8: Reporting & Visualization

**Status:** Planned

**Goal:** Better result presentation

- [ ] HTML dashboard generation
- [ ] Time-series graphs (latency over time)
- [ ] Comparison tables (system A vs B)
- [ ] Cost breakdown charts
- [ ] Export to CSV/Excel

**Deliverable:**
```bash
fly-bench report \
  --results results/*.json \
  --format html \
  --output report.html
# Opens interactive dashboard
```

---

## Phase 9: CI/CD Integration

**Status:** Planned

**Goal:** Automate benchmarking in CI

- [ ] GitHub Actions integration
- [ ] GitLab CI support
- [ ] Regression detection (compare vs baseline)
- [ ] Performance budgets (fail if slower than threshold)
- [ ] Historical result storage

**Example:**
```yaml
# .github/workflows/benchmark.yml
- name: Benchmark
  run: |
    fly-bench run --config benchmark.yaml
    fly-bench compare --baseline main --current PR
    fly-bench check-budget --max-latency 100ms
```

---

## Phase 10: Result Storage & Trends

**Status:** Planned

**Goal:** Track performance over time

- [ ] SQLite database for historical results
- [ ] Trend analysis (is latency increasing?)
- [ ] Regression detection
- [ ] Performance dashboards
- [ ] Alerting (Slack, email)

**Deliverable:**
```bash
fly-bench trends \
  --metric latency_p99 \
  --period 90d \
  --system my-api

# Output: p99 latency increased 23% over last 30 days
```

---

## Phase 11: Community & Ecosystem

**Status:** Planned

**Goal:** Build community around the tool

- [ ] Public adapter registry
- [ ] Workload template library
- [ ] Result sharing (opt-in leaderboards)
- [ ] Integration with benchmarking sites
- [ ] Documentation site

---

## Far Future Ideas

- [ ] Cost optimization suggestions
- [ ] Auto-tuning (find optimal config automatically)
- [ ] Multi-cloud support (AWS, GCP, Azure)
- [ ] Security scanning during benchmarks
- [ ] Observability integration (Prometheus, Grafana)
- [ ] Machine learning for anomaly detection

---

## Non-Goals

- **Correctness testing** - Use Jepsen or Antithesis
- **Monitoring** - Use Prometheus/Grafana/Datadog
- **Load testing SaaS** - This is a CLI tool
- **Production deployments** - This is for benchmarking only

---

## Contributing

Priority contribution areas:
1. Protocol adapters (Postgres, MySQL, Redis, etc.)
2. Topology templates
3. Workload examples
4. Documentation improvements
