use anyhow::{Context, Result};
use async_trait::async_trait;
use governor::{Quota, RateLimiter};
use hdrhistogram::Histogram;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use regex::Regex;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::client::{StreamComplete, StreamEvent, StreamUpdate};
use crate::config::{FramingStrategy, WorkloadConfig};
use crate::workload::driver::{WorkloadDriver, WorkloadMetrics};

/// Shared state for tracking benchmark progress during execution.
struct BenchmarkState {
    /// Number of successful operations
    successful: AtomicU64,
    /// Number of failed operations
    failed: AtomicU64,
    /// HDR histogram for latency tracking
    histogram: parking_lot::Mutex<Histogram<u64>>,
    /// Flag to signal completion
    completed: AtomicBool,
}

impl BenchmarkState {
    fn new() -> Self {
        Self {
            successful: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            histogram: parking_lot::Mutex::new(
                Histogram::<u64>::new_with_bounds(1, 60_000_000, 3)
                    .expect("Failed to create histogram"),
            ),
            completed: AtomicBool::new(false),
        }
    }

    fn get_snapshot(&self) -> MetricsSnapshot {
        let successful = self.successful.load(Ordering::Relaxed);
        let failed = self.failed.load(Ordering::Relaxed);
        let hist = self.histogram.lock();
        MetricsSnapshot {
            successful,
            failed,
            total: successful + failed,
            p50_us: hist.value_at_quantile(0.50),
            p95_us: hist.value_at_quantile(0.95),
            p99_us: hist.value_at_quantile(0.99),
            min_us: hist.min(),
            max_us: hist.max(),
            mean_us: hist.mean(),
        }
    }
}

/// Snapshot of metrics at a point in time.
struct MetricsSnapshot {
    successful: u64,
    failed: u64,
    total: u64,
    p50_us: u64,
    p95_us: u64,
    p99_us: u64,
    min_us: u64,
    max_us: u64,
    mean_us: f64,
}

pub struct TcpDriver;

impl TcpDriver {
    pub fn new() -> Self {
        Self
    }

    /// Run workload with streaming updates sent to the provided channel.
    pub async fn run_streaming(
        &self,
        target: &str,
        config: &WorkloadConfig,
        event_tx: mpsc::Sender<StreamEvent>,
        region: String,
        client_name: String,
    ) -> Result<WorkloadMetrics> {
        let duration = config.duration;
        let rate = config.rate_per_client;

        // Set up rate limiter
        let rate_limiter = Arc::new(RateLimiter::direct(Quota::per_second(
            NonZeroU32::new(rate).unwrap_or(NonZeroU32::new(1).unwrap()),
        )));

        // Set up shared state
        let state = Arc::new(BenchmarkState::new());

        let start_time = Instant::now();
        let end_time = start_time + duration;

        // Spawn the streaming emitter task
        let emitter_state = Arc::clone(&state);
        let emitter_region = region.clone();
        let emitter_client = client_name.clone();
        let emitter_tx = event_tx.clone();
        let emitter_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            let mut last_total = 0u64;

            loop {
                interval.tick().await;

                if emitter_state.completed.load(Ordering::Relaxed) {
                    break;
                }

                let snapshot = emitter_state.get_snapshot();
                let elapsed_ms = start_time.elapsed().as_millis() as u64;

                // Calculate throughput since last update
                let ops_delta = snapshot.total.saturating_sub(last_total);
                let throughput = ops_delta as f64;
                last_total = snapshot.total;

                let update = StreamUpdate {
                    elapsed_ms,
                    total_operations: snapshot.total,
                    successful_operations: snapshot.successful,
                    failed_operations: snapshot.failed,
                    current_throughput_ops_sec: throughput,
                    latency_p50_ms: snapshot.p50_us as f64 / 1000.0,
                    latency_p95_ms: snapshot.p95_us as f64 / 1000.0,
                    latency_p99_ms: snapshot.p99_us as f64 / 1000.0,
                    region: emitter_region.clone(),
                    client_name: emitter_client.clone(),
                };

                if emitter_tx.send(StreamEvent::Update(update)).await.is_err() {
                    break;
                }
            }
        });

        // Spawn worker tasks (one per connection)
        let num_workers = config.connections_per_client as usize;
        let mut handles = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let target = target.to_string();
            let config = config.clone();
            let rate_limiter = Arc::clone(&rate_limiter);
            let state = Arc::clone(&state);

            let handle = tokio::spawn(async move {
                // Establish TCP connection
                let mut stream = match TcpStream::connect(&target).await {
                    Ok(s) => s,
                    Err(_) => {
                        // Failed to connect, exit worker
                        return;
                    }
                };

                let mut rng = StdRng::from_entropy();

                while Instant::now() < end_time {
                    rate_limiter.until_ready().await;

                    if Instant::now() >= end_time {
                        break;
                    }

                    let random_value: u32 = rng.gen();
                    let operation = config.select_operation(random_value);

                    // Only process operations with send data
                    let send_data = match &operation.send {
                        Some(data) => data,
                        None => continue,
                    };

                    // Substitute variables
                    let send_data = substitute_variables(send_data, &mut rng);

                    let request_start = Instant::now();

                    // Write frame
                    let write_result = write_frame(&mut stream, &send_data, &config.framing).await;
                    if write_result.is_err() {
                        state.failed.fetch_add(1, Ordering::Relaxed);
                        // Try to reconnect
                        match TcpStream::connect(&target).await {
                            Ok(s) => stream = s,
                            Err(_) => break,
                        }
                        continue;
                    }

                    // Read response if expected
                    let success = if operation.expect.is_some() || operation.expect_pattern.is_some() {
                        match read_frame(&mut stream, &config.framing).await {
                            Ok(response) => {
                                // Validate response
                                validate_response(&response, operation.expect.as_ref(), operation.expect_pattern.as_ref())
                            }
                            Err(_) => false,
                        }
                    } else {
                        // No expectation, consider it successful
                        true
                    };

                    let latency_us = request_start.elapsed().as_micros() as u64;

                    if success {
                        state.successful.fetch_add(1, Ordering::Relaxed);
                        state.histogram.lock().record(latency_us).ok();
                    } else {
                        state.failed.fetch_add(1, Ordering::Relaxed);
                        state.histogram.lock().record(latency_us).ok();
                    }
                }
            });

            handles.push(handle);
        }

        // Wait for all workers
        for handle in handles {
            let _ = handle.await;
        }

        // Signal completion and wait for emitter to stop
        state.completed.store(true, Ordering::Relaxed);
        let _ = emitter_handle.await;

        // Build final metrics
        let elapsed = start_time.elapsed();
        let snapshot = state.get_snapshot();

        let metrics = WorkloadMetrics {
            total_operations: snapshot.total,
            successful_operations: snapshot.successful,
            failed_operations: snapshot.failed,
            throughput_ops_sec: snapshot.total as f64 / elapsed.as_secs_f64(),
            success_rate: if snapshot.total > 0 {
                snapshot.successful as f64 / snapshot.total as f64
            } else {
                0.0
            },
            latency_min_ms: snapshot.min_us as f64 / 1000.0,
            latency_max_ms: snapshot.max_us as f64 / 1000.0,
            latency_mean_ms: snapshot.mean_us / 1000.0,
            latency_p50_ms: snapshot.p50_us as f64 / 1000.0,
            latency_p95_ms: snapshot.p95_us as f64 / 1000.0,
            latency_p99_ms: snapshot.p99_us as f64 / 1000.0,
        };

        // Send completion event
        let complete = StreamComplete {
            metrics: metrics.clone(),
            region,
            client_name,
            duration_ms: elapsed.as_millis() as u64,
        };
        let _ = event_tx.send(StreamEvent::Complete(complete)).await;

        Ok(metrics)
    }
}

impl Default for TcpDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl WorkloadDriver for TcpDriver {
    async fn run(&self, target: &str, config: &WorkloadConfig) -> Result<WorkloadMetrics> {
        let duration = config.duration;
        let rate = config.rate_per_client;

        // Set up rate limiter
        let rate_limiter = Arc::new(RateLimiter::direct(Quota::per_second(
            NonZeroU32::new(rate).unwrap_or(NonZeroU32::new(1).unwrap()),
        )));

        // Set up counters and histogram
        let successful = Arc::new(AtomicU64::new(0));
        let failed = Arc::new(AtomicU64::new(0));
        let histogram = Arc::new(parking_lot::Mutex::new(
            Histogram::<u64>::new_with_bounds(1, 60_000_000, 3)
                .expect("Failed to create histogram"),
        ));

        let start_time = Instant::now();
        let end_time = start_time + duration;

        // Spawn worker tasks (one per connection)
        let num_workers = config.connections_per_client as usize;
        let mut handles = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let target = target.to_string();
            let config = config.clone();
            let rate_limiter = Arc::clone(&rate_limiter);
            let successful = Arc::clone(&successful);
            let failed = Arc::clone(&failed);
            let histogram = Arc::clone(&histogram);

            let handle = tokio::spawn(async move {
                // Establish TCP connection
                let mut stream = match TcpStream::connect(&target).await {
                    Ok(s) => s,
                    Err(_) => return,
                };

                let mut rng = StdRng::from_entropy();

                while Instant::now() < end_time {
                    rate_limiter.until_ready().await;

                    if Instant::now() >= end_time {
                        break;
                    }

                    let random_value: u32 = rng.gen();
                    let operation = config.select_operation(random_value);

                    // Only process operations with send data
                    let send_data = match &operation.send {
                        Some(data) => data,
                        None => continue,
                    };

                    // Substitute variables
                    let send_data = substitute_variables(send_data, &mut rng);

                    let request_start = Instant::now();

                    // Write frame
                    let write_result = write_frame(&mut stream, &send_data, &config.framing).await;
                    if write_result.is_err() {
                        failed.fetch_add(1, Ordering::Relaxed);
                        // Try to reconnect
                        match TcpStream::connect(&target).await {
                            Ok(s) => stream = s,
                            Err(_) => break,
                        }
                        continue;
                    }

                    // Read response if expected
                    let success = if operation.expect.is_some() || operation.expect_pattern.is_some() {
                        match read_frame(&mut stream, &config.framing).await {
                            Ok(response) => {
                                validate_response(&response, operation.expect.as_ref(), operation.expect_pattern.as_ref())
                            }
                            Err(_) => false,
                        }
                    } else {
                        true
                    };

                    let latency_us = request_start.elapsed().as_micros() as u64;

                    if success {
                        successful.fetch_add(1, Ordering::Relaxed);
                        histogram.lock().record(latency_us).ok();
                    } else {
                        failed.fetch_add(1, Ordering::Relaxed);
                        histogram.lock().record(latency_us).ok();
                    }
                }
            });

            handles.push(handle);
        }

        // Wait for all workers
        for handle in handles {
            let _ = handle.await;
        }

        // Build final metrics
        let elapsed = start_time.elapsed();
        let total_ops = successful.load(Ordering::Relaxed) + failed.load(Ordering::Relaxed);
        let successful_ops = successful.load(Ordering::Relaxed);
        let failed_ops = failed.load(Ordering::Relaxed);
        let hist = histogram.lock();

        Ok(WorkloadMetrics {
            total_operations: total_ops,
            successful_operations: successful_ops,
            failed_operations: failed_ops,
            throughput_ops_sec: total_ops as f64 / elapsed.as_secs_f64(),
            success_rate: if total_ops > 0 {
                successful_ops as f64 / total_ops as f64
            } else {
                0.0
            },
            latency_min_ms: hist.min() as f64 / 1000.0,
            latency_max_ms: hist.max() as f64 / 1000.0,
            latency_mean_ms: hist.mean() / 1000.0,
            latency_p50_ms: hist.value_at_quantile(0.50) as f64 / 1000.0,
            latency_p95_ms: hist.value_at_quantile(0.95) as f64 / 1000.0,
            latency_p99_ms: hist.value_at_quantile(0.99) as f64 / 1000.0,
        })
    }
}

/// Write a frame to the TCP stream according to the framing strategy.
async fn write_frame(
    stream: &mut TcpStream,
    data: &str,
    framing: &FramingStrategy,
) -> Result<()> {
    match framing {
        FramingStrategy::Newline => {
            stream.write_all(data.as_bytes()).await?;
            if !data.ends_with('\n') {
                stream.write_all(b"\n").await?;
            }
        }
        FramingStrategy::Crlf => {
            stream.write_all(data.as_bytes()).await?;
            if !data.ends_with("\r\n") {
                stream.write_all(b"\r\n").await?;
            }
        }
        FramingStrategy::LengthPrefix { bytes } => {
            let data_bytes = data.as_bytes();
            let length = data_bytes.len();

            // Write length prefix as big-endian
            match bytes {
                1 => stream.write_all(&[length as u8]).await?,
                2 => stream.write_all(&(length as u16).to_be_bytes()).await?,
                4 => stream.write_all(&(length as u32).to_be_bytes()).await?,
                8 => stream.write_all(&(length as u64).to_be_bytes()).await?,
                _ => anyhow::bail!("Unsupported length prefix size: {}", bytes),
            }

            stream.write_all(data_bytes).await?;
        }
        FramingStrategy::FixedSize { bytes } => {
            let data_bytes = data.as_bytes();
            if data_bytes.len() != *bytes {
                anyhow::bail!(
                    "Data size {} does not match fixed size {}",
                    data_bytes.len(),
                    bytes
                );
            }
            stream.write_all(data_bytes).await?;
        }
        FramingStrategy::NoFraming => {
            stream.write_all(data.as_bytes()).await?;
        }
    }
    stream.flush().await?;
    Ok(())
}

/// Read a frame from the TCP stream according to the framing strategy.
async fn read_frame(stream: &mut TcpStream, framing: &FramingStrategy) -> Result<String> {
    match framing {
        FramingStrategy::Newline => {
            let mut buffer = Vec::new();
            loop {
                let byte = stream.read_u8().await?;
                buffer.push(byte);
                if byte == b'\n' {
                    break;
                }
            }
            String::from_utf8(buffer).context("Invalid UTF-8 in response")
        }
        FramingStrategy::Crlf => {
            let mut buffer = Vec::new();
            loop {
                let byte = stream.read_u8().await?;
                buffer.push(byte);
                if buffer.len() >= 2 && &buffer[buffer.len() - 2..] == b"\r\n" {
                    break;
                }
            }
            String::from_utf8(buffer).context("Invalid UTF-8 in response")
        }
        FramingStrategy::LengthPrefix { bytes } => {
            // Read length prefix
            let length = match bytes {
                1 => stream.read_u8().await? as usize,
                2 => stream.read_u16().await? as usize,
                4 => stream.read_u32().await? as usize,
                8 => stream.read_u64().await? as usize,
                _ => anyhow::bail!("Unsupported length prefix size: {}", bytes),
            };

            // Read data
            let mut buffer = vec![0u8; length];
            stream.read_exact(&mut buffer).await?;
            String::from_utf8(buffer).context("Invalid UTF-8 in response")
        }
        FramingStrategy::FixedSize { bytes } => {
            let mut buffer = vec![0u8; *bytes];
            stream.read_exact(&mut buffer).await?;
            String::from_utf8(buffer).context("Invalid UTF-8 in response")
        }
        FramingStrategy::NoFraming => {
            // Read until connection closes or timeout
            let mut buffer = Vec::new();
            stream.read_to_end(&mut buffer).await?;
            String::from_utf8(buffer).context("Invalid UTF-8 in response")
        }
    }
}

/// Substitute {{random}} and {{random:N}} variables with random data.
fn substitute_variables(data: &str, rng: &mut StdRng) -> String {
    let mut result = data.to_string();

    // Replace {{random:N}} with N random alphanumeric characters
    let re_sized = Regex::new(r"\{\{random:(\d+)\}\}").unwrap();
    while let Some(caps) = re_sized.captures(&result.clone()) {
        let size: usize = caps[1].parse().unwrap_or(16);
        let random_str: String = (0..size)
            .map(|_| {
                let idx = rng.gen_range(0..62);
                match idx {
                    0..=25 => (b'a' + idx) as char,
                    26..=51 => (b'A' + (idx - 26)) as char,
                    _ => (b'0' + (idx - 52)) as char,
                }
            })
            .collect();
        result = re_sized.replace(&result, random_str.as_str()).to_string();
    }

    // Replace {{random}} with 16 random alphanumeric characters
    let re_default = Regex::new(r"\{\{random\}\}").unwrap();
    while re_default.is_match(&result) {
        let random_str: String = (0..16)
            .map(|_| {
                let idx = rng.gen_range(0..62);
                match idx {
                    0..=25 => (b'a' + idx) as char,
                    26..=51 => (b'A' + (idx - 26)) as char,
                    _ => (b'0' + (idx - 52)) as char,
                }
            })
            .collect();
        result = re_default.replace(&result, random_str.as_str()).to_string();
    }

    result
}

/// Validate response against expected value or pattern.
fn validate_response(
    response: &str,
    expect: Option<&String>,
    expect_pattern: Option<&String>,
) -> bool {
    if let Some(expected) = expect {
        return response == expected;
    }

    if let Some(pattern) = expect_pattern {
        if let Ok(re) = Regex::new(pattern) {
            return re.is_match(response);
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_substitute_variables_random() {
        let mut rng = StdRng::seed_from_u64(42);
        let result = substitute_variables("test {{random}}", &mut rng);
        assert_eq!(result.len(), "test ".len() + 16);
        assert!(result.starts_with("test "));
    }

    #[test]
    fn test_substitute_variables_random_sized() {
        let mut rng = StdRng::seed_from_u64(42);
        let result = substitute_variables("data {{random:10}}", &mut rng);
        assert_eq!(result.len(), "data ".len() + 10);
        assert!(result.starts_with("data "));
    }

    #[test]
    fn test_substitute_variables_multiple() {
        let mut rng = StdRng::seed_from_u64(42);
        let result = substitute_variables("{{random:5}} {{random:3}}", &mut rng);
        assert_eq!(result.len(), 5 + 1 + 3);
    }

    #[test]
    fn test_validate_response_exact() {
        let response = "PONG\n";
        let expect = Some(&"PONG\n".to_string());
        assert!(validate_response(response, expect, None));

        let expect_wrong = Some(&"WRONG\n".to_string());
        assert!(!validate_response(response, expect_wrong, None));
    }

    #[test]
    fn test_validate_response_pattern() {
        let response = "VALUE mykey 0 5\r\nhello\r\n";
        let pattern = Some(&r"^VALUE.*\r\n".to_string());
        assert!(validate_response(response, None, pattern));

        let pattern_wrong = Some(&r"^ERROR.*".to_string());
        assert!(!validate_response(response, None, pattern_wrong));
    }

    #[test]
    fn test_validate_response_no_expectation() {
        let response = "anything";
        assert!(validate_response(response, None, None));
    }
}
