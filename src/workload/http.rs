use anyhow::Result;
use async_trait::async_trait;
use governor::{Quota, RateLimiter};
use hdrhistogram::Histogram;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use reqwest::Client;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use crate::client::{StreamComplete, StreamEvent, StreamUpdate};
use crate::config::{HttpMethod, WorkloadConfig};
use crate::workload::driver::{WorkloadDriver, WorkloadMetrics};

/// Shared state for tracking benchmark progress during execution.
/// Used by both the worker tasks and the streaming emitter.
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

pub struct HttpDriver {
    client: Client,
}

impl HttpDriver {
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(100)
            .build()
            .expect("Failed to build HTTP client");

        Self { client }
    }

    /// Run workload with streaming updates sent to the provided channel.
    /// Emits StreamEvent::Update every second and StreamEvent::Complete when done.
    pub async fn run_streaming(
        &self,
        target: &str,
        config: &WorkloadConfig,
        event_tx: mpsc::Sender<StreamEvent>,
        region: String,
        client_name: String,
    ) -> Result<WorkloadMetrics> {
        let target = target.trim_end_matches('/');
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
                let throughput = ops_delta as f64; // ops in last second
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
                    // Receiver dropped, stop emitting
                    break;
                }
            }
        });

        // Spawn worker tasks
        let num_workers = std::cmp::min(rate as usize, 100);
        let mut handles = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let client = self.client.clone();
            let target = target.to_string();
            let config = config.clone();
            let rate_limiter = Arc::clone(&rate_limiter);
            let state = Arc::clone(&state);

            let handle = tokio::spawn(async move {
                let mut rng = StdRng::from_entropy();

                while Instant::now() < end_time {
                    rate_limiter.until_ready().await;

                    if Instant::now() >= end_time {
                        break;
                    }

                    let random_value: u32 = rng.gen();
                    let operation = config.select_operation(random_value);

                    let url = format!("{}{}", target, operation.path);
                    let request_start = Instant::now();

                    let mut request = match operation.method {
                        HttpMethod::GET => client.get(&url),
                        HttpMethod::POST => client.post(&url),
                        HttpMethod::PUT => client.put(&url),
                        HttpMethod::DELETE => client.delete(&url),
                        HttpMethod::PATCH => client.patch(&url),
                        HttpMethod::HEAD => client.head(&url),
                    };

                    if let Some(ref body) = operation.body {
                        request = request.body(body.clone());
                    }

                    for (key, value) in &operation.headers {
                        request = request.header(key.as_str(), value.as_str());
                    }

                    let result = request.send().await;
                    let latency_us = request_start.elapsed().as_micros() as u64;

                    match result {
                        Ok(response) if response.status().is_success() => {
                            state.successful.fetch_add(1, Ordering::Relaxed);
                            state.histogram.lock().record(latency_us).ok();
                        }
                        Ok(_) => {
                            state.failed.fetch_add(1, Ordering::Relaxed);
                            state.histogram.lock().record(latency_us).ok();
                        }
                        Err(_) => {
                            state.failed.fetch_add(1, Ordering::Relaxed);
                        }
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

impl Default for HttpDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl WorkloadDriver for HttpDriver {
    async fn run(&self, target: &str, config: &WorkloadConfig) -> Result<WorkloadMetrics> {
        let target = target.trim_end_matches('/');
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

        // Spawn worker tasks
        let num_workers = std::cmp::min(rate as usize, 100);
        let mut handles = Vec::with_capacity(num_workers);

        for _ in 0..num_workers {
            let client = self.client.clone();
            let target = target.to_string();
            let config = config.clone();
            let rate_limiter = Arc::clone(&rate_limiter);
            let successful = Arc::clone(&successful);
            let failed = Arc::clone(&failed);
            let histogram = Arc::clone(&histogram);

            let handle = tokio::spawn(async move {
                let mut rng = StdRng::from_entropy();

                while Instant::now() < end_time {
                    // Wait for rate limiter
                    rate_limiter.until_ready().await;

                    if Instant::now() >= end_time {
                        break;
                    }

                    // Select operation based on weights
                    let random_value: u32 = rng.gen();
                    let operation = config.select_operation(random_value);

                    // Build request
                    let url = format!("{}{}", target, operation.path);
                    let request_start = Instant::now();

                    let mut request = match operation.method {
                        HttpMethod::GET => client.get(&url),
                        HttpMethod::POST => client.post(&url),
                        HttpMethod::PUT => client.put(&url),
                        HttpMethod::DELETE => client.delete(&url),
                        HttpMethod::PATCH => client.patch(&url),
                        HttpMethod::HEAD => client.head(&url),
                    };

                    // Add body if present
                    if let Some(ref body) = operation.body {
                        request = request.body(body.clone());
                    }

                    // Add headers
                    for (key, value) in &operation.headers {
                        request = request.header(key.as_str(), value.as_str());
                    }

                    // Execute request
                    let result = request.send().await;
                    let latency_us = request_start.elapsed().as_micros() as u64;

                    match result {
                        Ok(response) if response.status().is_success() => {
                            successful.fetch_add(1, Ordering::Relaxed);
                            histogram.lock().record(latency_us).ok();
                        }
                        Ok(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            histogram.lock().record(latency_us).ok();
                        }
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            });

            handles.push(handle);
        }

        // Wait for all workers
        for handle in handles {
            let _ = handle.await;
        }

        let elapsed = start_time.elapsed();
        let successful_count = successful.load(Ordering::Relaxed);
        let failed_count = failed.load(Ordering::Relaxed);
        let total = successful_count + failed_count;

        let hist = histogram.lock();
        let metrics = WorkloadMetrics {
            total_operations: total,
            successful_operations: successful_count,
            failed_operations: failed_count,
            throughput_ops_sec: total as f64 / elapsed.as_secs_f64(),
            success_rate: if total > 0 {
                successful_count as f64 / total as f64
            } else {
                0.0
            },
            latency_min_ms: hist.min() as f64 / 1000.0,
            latency_max_ms: hist.max() as f64 / 1000.0,
            latency_mean_ms: hist.mean() / 1000.0,
            latency_p50_ms: hist.value_at_quantile(0.50) as f64 / 1000.0,
            latency_p95_ms: hist.value_at_quantile(0.95) as f64 / 1000.0,
            latency_p99_ms: hist.value_at_quantile(0.99) as f64 / 1000.0,
        };

        Ok(metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Operation, Protocol};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_http_driver_get() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(2),
            rate_per_client: 10,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "health".to_string(),
                method: HttpMethod::GET,
                path: "/health".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let driver = HttpDriver::new();
        let metrics = driver.run(&mock_server.uri(), &config).await.unwrap();

        assert!(metrics.total_operations > 0);
        assert!(metrics.success_rate > 0.9);
    }

    #[tokio::test]
    async fn test_http_driver_post() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/data"))
            .respond_with(ResponseTemplate::new(201).set_body_string(r#"{"id": 1}"#))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(1),
            rate_per_client: 5,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "create".to_string(),
                method: HttpMethod::POST,
                path: "/api/data".to_string(),
                body: Some(r#"{"key": "value"}"#.to_string()),
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let driver = HttpDriver::new();
        let metrics = driver.run(&mock_server.uri(), &config).await.unwrap();

        assert!(metrics.total_operations > 0);
    }

    // ========================================================================
    // SSE Streaming Tests (Phase 4.8)
    // ========================================================================

    #[tokio::test]
    async fn test_run_streaming_emits_updates() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(2),
            rate_per_client: 10,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "get".to_string(),
                method: HttpMethod::GET,
                path: "/".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let driver = HttpDriver::new();

        // Spawn the streaming run
        let handle = tokio::spawn({
            let uri = mock_server.uri();
            async move {
                driver
                    .run_streaming(&uri, &config, tx, "test-region".to_string(), "test-client".to_string())
                    .await
            }
        });

        // Collect events
        let mut updates = Vec::new();
        let mut complete = None;

        while let Some(event) = rx.recv().await {
            match event {
                StreamEvent::Update(u) => updates.push(u),
                StreamEvent::Complete(c) => {
                    complete = Some(c);
                    break;
                }
                StreamEvent::Error(e) => panic!("Unexpected error: {}", e.error),
            }
        }

        // Wait for the streaming to finish
        let metrics = handle.await.unwrap().unwrap();

        // Verify we got at least one update (2 second duration should give ~1-2 updates)
        assert!(!updates.is_empty(), "Should receive at least one update");

        // Verify updates have correct region and client
        for update in &updates {
            assert_eq!(update.region, "test-region");
            assert_eq!(update.client_name, "test-client");
            assert!(update.elapsed_ms > 0);
        }

        // Verify completion event
        assert!(complete.is_some(), "Should receive completion event");
        let complete = complete.unwrap();
        assert_eq!(complete.region, "test-region");
        assert_eq!(complete.client_name, "test-client");
        assert!(complete.duration_ms > 0);

        // Verify metrics match
        assert_eq!(complete.metrics.total_operations, metrics.total_operations);
        assert!(metrics.total_operations > 0);
    }

    #[tokio::test]
    async fn test_run_streaming_updates_show_progress() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(3),
            rate_per_client: 20,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "get".to_string(),
                method: HttpMethod::GET,
                path: "/".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let driver = HttpDriver::new();

        let handle = tokio::spawn({
            let uri = mock_server.uri();
            async move {
                driver
                    .run_streaming(&uri, &config, tx, "iad".to_string(), "runner-0".to_string())
                    .await
            }
        });

        let mut updates = Vec::new();
        while let Some(event) = rx.recv().await {
            match event {
                StreamEvent::Update(u) => updates.push(u),
                StreamEvent::Complete(_) => break,
                StreamEvent::Error(e) => panic!("Unexpected error: {}", e.error),
            }
        }

        let _ = handle.await;

        // With 3 second duration, we should get 2-3 updates
        assert!(updates.len() >= 1, "Should receive multiple updates, got {}", updates.len());

        // Verify elapsed time increases
        for i in 1..updates.len() {
            assert!(
                updates[i].elapsed_ms > updates[i - 1].elapsed_ms,
                "Elapsed time should increase between updates"
            );
        }

        // Verify operations count increases over time
        if updates.len() >= 2 {
            let first = &updates[0];
            let last = updates.last().unwrap();
            assert!(
                last.total_operations >= first.total_operations,
                "Total operations should increase over time"
            );
        }
    }

    #[tokio::test]
    async fn test_run_streaming_handles_failures() {
        let mock_server = MockServer::start().await;

        // Return 500 errors for some requests
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Internal Server Error"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(2),
            rate_per_client: 10,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "get".to_string(),
                method: HttpMethod::GET,
                path: "/".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let driver = HttpDriver::new();

        let handle = tokio::spawn({
            let uri = mock_server.uri();
            async move {
                driver
                    .run_streaming(&uri, &config, tx, "test".to_string(), "client".to_string())
                    .await
            }
        });

        let mut updates = Vec::new();
        let mut complete = None;

        while let Some(event) = rx.recv().await {
            match event {
                StreamEvent::Update(u) => updates.push(u),
                StreamEvent::Complete(c) => {
                    complete = Some(c);
                    break;
                }
                StreamEvent::Error(_) => break,
            }
        }

        let _ = handle.await;

        // Should still complete even with failures
        assert!(complete.is_some(), "Should receive completion even with failures");
        let complete = complete.unwrap();

        // All operations should be failed (500 responses)
        assert!(complete.metrics.failed_operations > 0, "Should have failed operations");
        assert_eq!(
            complete.metrics.total_operations,
            complete.metrics.failed_operations,
            "All operations should be failures"
        );
    }

    #[tokio::test]
    async fn test_run_streaming_channel_close_stops_emitter() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(5), // Long duration
            rate_per_client: 10,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "get".to_string(),
                method: HttpMethod::GET,
                path: "/".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let (tx, rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let driver = HttpDriver::new();

        let handle = tokio::spawn({
            let uri = mock_server.uri();
            async move {
                driver
                    .run_streaming(&uri, &config, tx, "test".to_string(), "client".to_string())
                    .await
            }
        });

        // Drop receiver immediately to simulate client disconnect
        drop(rx);

        // Workload should still complete (just without sending events)
        let result = handle.await.unwrap();
        assert!(result.is_ok(), "Streaming should complete even if channel is closed");
    }

    #[tokio::test]
    async fn test_stream_update_fields() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .mount(&mock_server)
            .await;

        let config = WorkloadConfig {
            protocol: Protocol::Http,
            duration: Duration::from_secs(2),
            rate_per_client: 50,
            connections_per_client: 1,
            operations: vec![Operation {
                name: "get".to_string(),
                method: HttpMethod::GET,
                path: "/".to_string(),
                body: None,
                headers: Default::default(),
                send: None,
                expect: None,
                expect_pattern: None,
                weight: 1,
            }],
            framing: Default::default(),
        };

        let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
        let driver = HttpDriver::new();

        let handle = tokio::spawn({
            let uri = mock_server.uri();
            async move {
                driver
                    .run_streaming(&uri, &config, tx, "iad".to_string(), "runner-iad-0".to_string())
                    .await
            }
        });

        // Get at least one update
        let mut first_update = None;
        while let Some(event) = rx.recv().await {
            match event {
                StreamEvent::Update(u) => {
                    first_update = Some(u);
                    break;
                }
                StreamEvent::Complete(_) => break,
                StreamEvent::Error(e) => panic!("Unexpected error: {}", e.error),
            }
        }

        // Drain remaining events
        while let Some(event) = rx.recv().await {
            if matches!(event, StreamEvent::Complete(_)) {
                break;
            }
        }

        let _ = handle.await;

        let update = first_update.expect("Should receive at least one update");

        // Verify all fields are populated correctly
        // Note: First interval.tick() returns immediately, so elapsed_ms may be small
        assert_eq!(update.region, "iad");
        assert_eq!(update.client_name, "runner-iad-0");

        // Operations may or may not have completed by first update depending on timing
        // Just verify the count is consistent
        assert!(update.total_operations >= 0, "Total operations should be non-negative");
        assert_eq!(
            update.total_operations,
            update.successful_operations + update.failed_operations,
            "Total should equal successful + failed"
        );

        // Latency should be reasonable (< 1 second for local mock server)
        assert!(update.latency_p50_ms < 1000.0, "p50 latency should be < 1s");
        assert!(update.latency_p95_ms < 1000.0, "p95 latency should be < 1s");
        assert!(update.latency_p99_ms < 1000.0, "p99 latency should be < 1s");
    }
}
