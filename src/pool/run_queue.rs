use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::sync::Arc;
use tracing::info;
use uuid::Uuid;

use super::lease::LeaseManager;
use crate::metrics::BenchmarkResult;

/// Configuration for a benchmark run
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    pub server_regions: Vec<String>,
    pub client_regions: Vec<String>,
    pub server_binary_url: String,
    pub server_port: u16,
    pub server_env: Vec<(String, String)>,
    pub server_args: Vec<String>,
    pub server_health_path: Option<String>,
    pub workload: crate::config::WorkloadConfig,
}

/// Status of a benchmark run
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunState {
    Queued,
    Running,
    Completed,
    Failed,
}

impl RunState {
    pub fn as_str(&self) -> &str {
        match self {
            RunState::Queued => "queued",
            RunState::Running => "running",
            RunState::Completed => "completed",
            RunState::Failed => "failed",
        }
    }

    pub fn from_str(s: &str) -> Result<Self> {
        match s {
            "queued" => Ok(RunState::Queued),
            "running" => Ok(RunState::Running),
            "completed" => Ok(RunState::Completed),
            "failed" => Ok(RunState::Failed),
            _ => Err(anyhow!("Invalid run state: {}", s)),
        }
    }
}

/// Status information about a run
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunStatus {
    pub id: String,
    pub state: RunState,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

/// Manages the queue of benchmark runs
pub struct RunQueue {
    pool: SqlitePool,
    lease_manager: Arc<LeaseManager>,
}

impl RunQueue {
    pub fn new(pool: SqlitePool, lease_manager: Arc<LeaseManager>) -> Self {
        Self {
            pool,
            lease_manager,
        }
    }

    /// Submit a new run (returns immediately with run ID)
    pub async fn submit(&self, config: RunConfig) -> Result<String> {
        let run_id = format!("run_{}", Uuid::new_v4());
        let config_json = serde_json::to_string(&config)?;
        let created_at = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO runs (id, state, config, created_at)
            VALUES (?1, ?2, ?3, ?4)
            "#,
        )
        .bind(&run_id)
        .bind(RunState::Queued.as_str())
        .bind(&config_json)
        .bind(created_at.to_rfc3339())
        .execute(&self.pool)
        .await?;

        info!("Submitted run {} to queue", run_id);

        Ok(run_id)
    }

    /// Get run status
    pub async fn get_status(&self, run_id: &str) -> Result<RunStatus> {
        let row: Option<(String, String, String, Option<String>, Option<String>, Option<String>)> =
            sqlx::query_as(
                r#"
                SELECT id, state, created_at, started_at, completed_at, error
                FROM runs
                WHERE id = ?1
                "#,
            )
            .bind(run_id)
            .fetch_optional(&self.pool)
            .await?;

        let (id, state, created_at, started_at, completed_at, error) =
            row.ok_or_else(|| anyhow!("Run {} not found", run_id))?;

        Ok(RunStatus {
            id,
            state: RunState::from_str(&state)?,
            created_at: DateTime::parse_from_rfc3339(&created_at)?
                .with_timezone(&Utc),
            started_at: started_at
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|dt| dt.with_timezone(&Utc)),
            completed_at: completed_at
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map(|dt| dt.with_timezone(&Utc)),
            error,
        })
    }

    /// Get run result (if complete)
    pub async fn get_result(&self, run_id: &str) -> Result<Option<BenchmarkResult>> {
        let row: Option<(Option<String>,)> = sqlx::query_as(
            r#"
            SELECT result
            FROM runs
            WHERE id = ?1
            "#,
        )
        .bind(run_id)
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some((Some(result_json),)) => {
                let result = serde_json::from_str(&result_json)?;
                Ok(Some(result))
            }
            Some((None,)) => Ok(None),
            None => Err(anyhow!("Run {} not found", run_id)),
        }
    }

    /// Update run state
    pub async fn update_state(&self, run_id: &str, state: RunState) -> Result<()> {
        let now = Utc::now();

        match state {
            RunState::Running => {
                sqlx::query(
                    r#"
                    UPDATE runs
                    SET state = ?1, started_at = ?2
                    WHERE id = ?3
                    "#,
                )
                .bind(state.as_str())
                .bind(now.to_rfc3339())
                .bind(run_id)
                .execute(&self.pool)
                .await?;
            }
            RunState::Completed | RunState::Failed => {
                sqlx::query(
                    r#"
                    UPDATE runs
                    SET state = ?1, completed_at = ?2
                    WHERE id = ?3
                    "#,
                )
                .bind(state.as_str())
                .bind(now.to_rfc3339())
                .bind(run_id)
                .execute(&self.pool)
                .await?;
            }
            _ => {
                sqlx::query(
                    r#"
                    UPDATE runs
                    SET state = ?1
                    WHERE id = ?2
                    "#,
                )
                .bind(state.as_str())
                .bind(run_id)
                .execute(&self.pool)
                .await?;
            }
        }

        Ok(())
    }

    /// Store run result
    pub async fn store_result(&self, run_id: &str, result: &BenchmarkResult) -> Result<()> {
        let result_json = serde_json::to_string(result)?;

        sqlx::query(
            r#"
            UPDATE runs
            SET result = ?1
            WHERE id = ?2
            "#,
        )
        .bind(&result_json)
        .bind(run_id)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Store run error
    pub async fn store_error(&self, run_id: &str, error: &str) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE runs
            SET error = ?1
            WHERE id = ?2
            "#,
        )
        .bind(error)
        .bind(run_id)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Get next queued run
    pub async fn get_next_queued_run(&self) -> Result<Option<(String, RunConfig)>> {
        let row: Option<(String, String)> = sqlx::query_as(
            r#"
            SELECT id, config
            FROM runs
            WHERE state = 'queued'
            ORDER BY created_at ASC
            LIMIT 1
            "#,
        )
        .fetch_optional(&self.pool)
        .await?;

        match row {
            Some((id, config_json)) => {
                let config = serde_json::from_str(&config_json)?;
                Ok(Some((id, config)))
            }
            None => Ok(None),
        }
    }

    /// List all runs
    pub async fn list_runs(&self, limit: Option<usize>) -> Result<Vec<RunStatus>> {
        let limit = limit.unwrap_or(100);

        let rows: Vec<(String, String, String, Option<String>, Option<String>, Option<String>)> =
            sqlx::query_as(
                r#"
                SELECT id, state, created_at, started_at, completed_at, error
                FROM runs
                ORDER BY created_at DESC
                LIMIT ?1
                "#,
            )
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await?;

        let statuses = rows
            .into_iter()
            .map(|(id, state, created_at, started_at, completed_at, error)| {
                Ok(RunStatus {
                    id,
                    state: RunState::from_str(&state)?,
                    created_at: DateTime::parse_from_rfc3339(&created_at)?
                        .with_timezone(&Utc),
                    started_at: started_at
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|dt| dt.with_timezone(&Utc)),
                    completed_at: completed_at
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|dt| dt.with_timezone(&Utc)),
                    error,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        Ok(statuses)
    }

    /// Cancel a run
    pub async fn cancel(&self, run_id: &str) -> Result<()> {
        info!("Cancelling run {}", run_id);

        // Release leases if any
        self.lease_manager.release(run_id).await.ok();

        // Update run state
        self.update_state(run_id, RunState::Failed).await?;
        self.store_error(run_id, "Cancelled by user").await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Database;

    async fn setup_test_db() -> (Database, Arc<LeaseManager>) {
        let db = Database::new_in_memory().await.unwrap();
        let lease_manager = Arc::new(LeaseManager::new(db.pool().clone()));

        // Insert test machines
        sqlx::query(
            r#"
            INSERT INTO machines (id, name, region, state)
            VALUES
                ('machine-1', 'iad-1', 'iad', 'available'),
                ('machine-2', 'fra-1', 'fra', 'available')
            "#,
        )
        .execute(db.pool())
        .await
        .unwrap();

        (db, lease_manager)
    }

    fn test_run_config() -> RunConfig {
        RunConfig {
            server_regions: vec!["iad".to_string()],
            client_regions: vec!["fra".to_string()],
            server_binary_url: "https://example.com/server".to_string(),
            server_port: 8080,
            server_env: vec![],
            server_args: vec![],
            server_health_path: Some("/health".to_string()),
            workload: crate::config::WorkloadConfig {
                protocol: crate::config::Protocol::Http,
                duration: std::time::Duration::from_secs(10),
                rate_per_client: 100,
                connections_per_client: 1,
                operations: vec![],
                framing: Default::default(),
            },
        }
    }

    #[tokio::test]
    async fn test_submit_and_get_status() {
        let (db, lease_manager) = setup_test_db().await;
        let queue = RunQueue::new(db.pool().clone(), lease_manager);

        let config = test_run_config();
        let run_id = queue.submit(config).await.unwrap();

        let status = queue.get_status(&run_id).await.unwrap();
        assert_eq!(status.state, RunState::Queued);
        assert!(status.started_at.is_none());
    }

    #[tokio::test]
    async fn test_list_runs() {
        let (db, lease_manager) = setup_test_db().await;
        let queue = RunQueue::new(db.pool().clone(), lease_manager);

        queue.submit(test_run_config()).await.unwrap();
        queue.submit(test_run_config()).await.unwrap();

        let runs = queue.list_runs(Some(10)).await.unwrap();
        assert_eq!(runs.len(), 2);
    }

    #[tokio::test]
    async fn test_cancel_run() {
        let (db, lease_manager) = setup_test_db().await;
        let queue = RunQueue::new(db.pool().clone(), lease_manager);

        let run_id = queue.submit(test_run_config()).await.unwrap();
        queue.cancel(&run_id).await.unwrap();

        let status = queue.get_status(&run_id).await.unwrap();
        assert_eq!(status.state, RunState::Failed);
        assert!(status.error.is_some());
    }
}
