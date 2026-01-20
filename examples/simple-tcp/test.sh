#!/bin/bash
# End-to-end test for TCP benchmark driver

set -e

echo "Starting TCP echo server..."
python3 examples/simple-tcp/echo_server.py 9999 &
SERVER_PID=$!

# Give the server time to start
sleep 1

echo "Running TCP benchmark..."
cargo run --bin fly-bench -- run \
    --target 127.0.0.1:9999 \
    --workload examples/simple-tcp/test-workload.yaml

EXIT_CODE=$?

echo "Stopping echo server..."
kill $SERVER_PID 2>/dev/null || true

if [ $EXIT_CODE -eq 0 ]; then
    echo "✅ TCP end-to-end test PASSED"
else
    echo "❌ TCP end-to-end test FAILED"
    exit 1
fi
