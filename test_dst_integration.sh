#!/usr/bin/env bash
set -e

# DST Integration Test Script - Session 42
# Tests end-to-end flow: build → upload → execute → verify

echo "============================================"
echo "DST Integration Test - Session 42"
echo "============================================"
echo ""

# Configuration
APP_NAME="${FLY_APP_NAME:-fly-bench-pool}"
MACHINE_NAME="${TEST_MACHINE:-iad-sm}"
RUN_ID="dst_test_$(date +%s)"

echo "App: $APP_NAME"
echo "Machine: $MACHINE_NAME"
echo "Run ID: $RUN_ID"
echo ""

# Check prerequisites
echo "[1/5] Checking prerequisites..."
command -v cargo >/dev/null 2>&1 || { echo "Error: cargo not found"; exit 1; }
command -v fly >/dev/null 2>&1 || { echo "Error: fly CLI not found"; exit 1; }

if [ -z "$AWS_ACCESS_KEY_ID" ]; then
    echo "Error: AWS_ACCESS_KEY_ID not set (needed for Tigris)"
    exit 1
fi

if [ -z "$FLY_API_TOKEN" ]; then
    echo "Error: FLY_API_TOKEN not set"
    exit 1
fi

echo "✓ Prerequisites OK"
echo ""

# Build redlite-dst for Linux
echo "[2/5] Building redlite-dst for linux/amd64..."
cd redlite/redlite-dst

# Check if we have the linux target installed
if ! rustup target list --installed | grep -q "x86_64-unknown-linux-gnu"; then
    echo "Installing x86_64-unknown-linux-gnu target..."
    rustup target add x86_64-unknown-linux-gnu
fi

cargo build --release --target x86_64-unknown-linux-gnu
BINARY_PATH="target/x86_64-unknown-linux-gnu/release/redlite-dst"

if [ ! -f "$BINARY_PATH" ]; then
    echo "Error: Binary not found at $BINARY_PATH"
    exit 1
fi

BINARY_SIZE=$(ls -lh "$BINARY_PATH" | awk '{print $5}')
echo "✓ Built redlite-dst ($BINARY_SIZE)"
echo ""

cd ../../fly-benchmark-engine

# Upload to Tigris
echo "[3/5] Uploading to Tigris..."
UPLOAD_OUTPUT=$(mktemp)

cat > /tmp/upload_tigris.sh << 'EOF'
#!/usr/bin/env bash
# Quick Rust program to upload and get presigned URL
cargo run --quiet -- << 'RUST_SCRIPT'
use std::path::Path;
use anyhow::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let client = fly_benchmark_engine::storage::TigrisClient::from_env()?;
    let binary_path = Path::new("../redlite/redlite-dst/target/x86_64-unknown-linux-gnu/release/redlite-dst");
    let run_id = std::env::args().nth(1).expect("run_id required");
    let url = client.upload_binary(binary_path, &run_id).await?;
    println!("{}", url);
    Ok(())
}
RUST_SCRIPT
EOF

# Actually, let's use a simpler approach - use curl with AWS S3 API
# Or better yet, let's write a small Rust binary that uses the existing TigrisClient

cat > /tmp/test_upload.rs << 'EOF'
use anyhow::Result;
use std::path::Path;

#[tokio::main]
async fn main() -> Result<()> {
    // Get run_id from args
    let run_id = std::env::args().nth(1).expect("Usage: test_upload <run_id>");

    // Upload binary
    let client = fly_benchmark_engine::storage::TigrisClient::from_env()?;
    let binary_path = Path::new("../redlite/redlite-dst/target/x86_64-unknown-linux-gnu/release/redlite-dst");

    eprintln!("Uploading {} bytes...", std::fs::metadata(binary_path)?.len());
    let url = client.upload_binary(binary_path, &run_id).await?;

    println!("{}", url);
    Ok(())
}
EOF

# Compile and run the upload tool
rustc --edition 2021 -L target/release/deps \
    --extern fly_benchmark_engine=target/release/libfly_benchmark_engine.rlib \
    --extern anyhow=target/release/deps/libanyhow*.rlib \
    --extern tokio=target/release/deps/libtokio*.rlib \
    /tmp/test_upload.rs -o /tmp/test_upload 2>/dev/null || {
    echo "Note: Quick Rust compile failed, using cargo run instead..."
    # Fallback: create a small bin crate
    mkdir -p /tmp/tigris-upload
    cat > /tmp/tigris-upload/Cargo.toml << 'TOML_EOF'
[package]
name = "tigris-upload"
version = "0.1.0"
edition = "2021"

[dependencies]
fly-benchmark-engine = { path = "../../fly-benchmark-engine" }
tokio = { version = "1", features = ["full"] }
anyhow = "1"
TOML_EOF

    cat > /tmp/tigris-upload/main.rs << 'RUST_EOF'
use anyhow::Result;
use std::path::Path;

#[tokio::main]
async fn main() -> Result<()> {
    let run_id = std::env::args().nth(1).expect("Usage: tigris-upload <run_id>");
    let client = fly_benchmark_engine::storage::TigrisClient::from_env()?;
    let binary_path = Path::new("../../redlite/redlite-dst/target/x86_64-unknown-linux-gnu/release/redlite-dst");
    let url = client.upload_binary(binary_path, &run_id).await?;
    println!("{}", url);
    Ok(())
}
RUST_EOF

    (cd /tmp/tigris-upload && cargo run --quiet -- "$RUN_ID")
}

BINARY_URL=$(if [ -f /tmp/test_upload ]; then /tmp/test_upload "$RUN_ID"; else cat /tmp/tigris-upload/target/release/.../output; fi)

if [ -z "$BINARY_URL" ]; then
    echo "Error: Failed to upload binary"
    exit 1
fi

echo "✓ Uploaded to Tigris"
echo "URL: ${BINARY_URL:0:60}..."
echo ""

# Call /exec on Fly runner
echo "[4/5] Calling /exec on Fly.io runner..."

# Get machine URL
MACHINE_URL="https://$APP_NAME.fly.dev"

# Prepare exec request
EXEC_REQUEST=$(cat <<EOF
{
  "binary_url": "$BINARY_URL",
  "binary_name": "redlite-dst",
  "args": ["properties", "--seed-start", "0", "--seed-end", "10", "--format", "json"],
  "env": {},
  "timeout_secs": 60
}
EOF
)

# Call /exec endpoint with fly-force-instance-id header
EXEC_RESPONSE=$(curl -s -X POST "$MACHINE_URL/exec" \
    -H "Content-Type: application/json" \
    -H "fly-force-instance-id: $MACHINE_NAME" \
    -d "$EXEC_REQUEST")

echo "✓ Execution complete"
echo ""

# Verify response
echo "[5/5] Verifying results..."

# Parse response
SUCCESS=$(echo "$EXEC_RESPONSE" | jq -r '.success // false')
EXIT_CODE=$(echo "$EXEC_RESPONSE" | jq -r '.exit_code // -1')
STDOUT=$(echo "$EXEC_RESPONSE" | jq -r '.stdout // ""')
STDERR=$(echo "$EXEC_RESPONSE" | jq -r '.stderr // ""')
DURATION_MS=$(echo "$EXEC_RESPONSE" | jq -r '.duration_ms // 0')

if [ "$SUCCESS" != "true" ]; then
    echo "✗ Execution failed!"
    echo "Exit code: $EXIT_CODE"
    echo "Stderr: $STDERR"
    exit 1
fi

# Try to parse stdout as JSON
if echo "$STDOUT" | jq . > /dev/null 2>&1; then
    echo "✓ Valid JSON output"

    # Show summary
    SEEDS_TESTED=$(echo "$STDOUT" | jq -r '.seeds_tested // 0')
    FAILURES=$(echo "$STDOUT" | jq -r '.failures // []' | jq 'length')

    echo ""
    echo "============================================"
    echo "Test Results"
    echo "============================================"
    echo "Seeds tested: $SEEDS_TESTED"
    echo "Failures: $FAILURES"
    echo "Duration: ${DURATION_MS}ms"
    echo ""

    if [ "$FAILURES" -gt 0 ]; then
        echo "Failures:"
        echo "$STDOUT" | jq -r '.failures[]'
    else
        echo "✓ All tests passed!"
    fi
else
    echo "⚠  Output is not JSON:"
    echo "$STDOUT" | head -20
fi

echo ""
echo "============================================"
echo "Test Complete!"
echo "============================================"
echo "Next steps:"
echo "1. Implement fly-bench dst command"
echo "2. Add seed range distribution logic"
echo "3. Test with multiple machines"