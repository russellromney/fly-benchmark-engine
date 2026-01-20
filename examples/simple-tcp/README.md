# Simple TCP Echo Server Example

This example demonstrates TCP protocol benchmarking with a simple echo server.

## Quick Start

### 1. Start a TCP Echo Server

Using the included Python script:
```bash
python3 examples/simple-tcp/echo_server.py 9999
```

Or using `socat`:
```bash
socat -v TCP-LISTEN:9999,fork exec:'/bin/cat'
```

Or using `nc` (netcat):
```bash
while true; do nc -l 9999; done
```

### 2. Test Manually

In another terminal, verify the echo server works:
```bash
nc localhost 9999
# Type some text and press Enter - you should see it echoed back
```

### 3. Run TCP Benchmark via Client Mode

The TCP driver can be tested using the client mode:

**Terminal 1** - Start echo server:
```bash
python3 examples/simple-tcp/echo_server.py 9999
```

**Terminal 2** - Start benchmark client:
```bash
cargo run --bin fly-bench -- client --port 8080
```

**Terminal 3** - Send workload request:
```bash
curl -X POST http://localhost:8080/run \
  -H "Content-Type: application/json" \
  -d '{
    "target": "127.0.0.1:9999",
    "workload": {
      "protocol": "tcp",
      "duration": "5s",
      "rate_per_client": 10,
      "connections_per_client": 2,
      "framing": {"type": "newline"},
      "operations": [
        {
          "name": "echo-test",
          "send": "HELLO\n",
          "expect": "HELLO\n",
          "weight": 100,
          "method": "GET",
          "path": "/",
          "headers": {}
        }
      ]
    }
  }'
```

You should see a JSON response with benchmark metrics including total operations, success rate, and latency percentiles.

## Workload Details

The workload includes three operation types:

1. **echo-hello** (40% weight): Sends "HELLO\n" and expects the same response back
2. **echo-random** (40% weight): Sends a random message and doesn't validate response
3. **send-only** (20% weight): Fire-and-forget message, no response validation

## Configuration

- **Protocol**: TCP with newline framing
- **Duration**: 10 seconds
- **Rate**: 100 operations/second per client
- **Connections**: 5 concurrent connections per client

## Customization

You can modify the workload file to:
- Change framing strategy (newline, crlf, length_prefix, fixed_size, none)
- Add response validation with `expect` or `expect_pattern`
- Use variable substitution: `{{random}}` or `{{random:N}}`
- Adjust operation weights to change traffic distribution
