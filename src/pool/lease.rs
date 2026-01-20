use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, Utc};
use sqlx::SqlitePool;
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Machine role in a benchmark run
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineRole {
    Server,
    Client,
}

impl MachineRole {
    pub fn as_str(&self) -> &str {
        match self {
            MachineRole::Server => "server",
            MachineRole::Client => "client",
        }
    }

    pub fn from_str(s: &str) -> Result<Self> {
        match s {
            "server" => Ok(MachineRole::Server),
            "client" => Ok(MachineRole::Client),
            _ => Err(anyhow!("Invalid machine role: {}", s)),
        }
    }
}

/// A lease on a machine
#[derive(Debug, Clone)]
pub struct Lease {
    pub id: String,
    pub run_id: String,
    pub machine_id: String,
    pub role: MachineRole,
    pub acquired_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub last_heartbeat: Option<DateTime<Utc>>,
}

/// Machine info with private IP for network communication
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct LeasedMachine {
    pub machine_id: String,
    pub private_ip: Option<String>,
    pub region: String,
}

/// Set of leases acquired for a run
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct LeaseSet {
    pub run_id: String,
    pub server_machines: Vec<String>,
    pub client_machines: Vec<String>,
    /// Detailed machine info including private IPs
    pub servers: Vec<LeasedMachine>,
    pub clients: Vec<LeasedMachine>,
    pub leases: Vec<Lease>,
}

/// Manages machine leases for benchmark runs
pub struct LeaseManager {
    pool: SqlitePool,
}

impl LeaseManager {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Acquire machines for a run
    ///
    /// This will attempt to find available machines in the requested regions
    /// and create leases for them. If not enough machines are available,
    /// it returns an error.
    pub async fn acquire(
        &self,
        run_id: &str,
        server_regions: &[String],
        client_regions: &[String],
        ttl: Duration,
    ) -> Result<LeaseSet> {
        info!(
            "Acquiring leases for run {}: {} servers, {} clients",
            run_id,
            server_regions.len(),
            client_regions.len()
        );

        let expires_at = Utc::now() + ttl;
        let mut server_machines = Vec::new();
        let mut client_machines = Vec::new();
        let mut servers = Vec::new();
        let mut clients = Vec::new();
        let mut leases = Vec::new();

        // Start a transaction
        let mut tx = self.pool.begin().await?;

        // Acquire server machines
        for region in server_regions {
            let (lease, machine_info) = self
                .acquire_machine_in_region(&mut tx, run_id, region, MachineRole::Server, expires_at)
                .await?;
            server_machines.push(lease.machine_id.clone());
            servers.push(machine_info);
            leases.push(lease);
        }

        // Acquire client machines
        for region in client_regions {
            let (lease, machine_info) = self
                .acquire_machine_in_region(&mut tx, run_id, region, MachineRole::Client, expires_at)
                .await?;
            client_machines.push(lease.machine_id.clone());
            clients.push(machine_info);
            leases.push(lease);
        }

        // Commit transaction
        tx.commit().await?;

        info!(
            "Successfully acquired {} leases for run {}",
            leases.len(),
            run_id
        );

        Ok(LeaseSet {
            run_id: run_id.to_string(),
            server_machines,
            client_machines,
            servers,
            clients,
            leases,
        })
    }

    /// Acquire a single machine in a specific region
    async fn acquire_machine_in_region(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        run_id: &str,
        region: &str,
        role: MachineRole,
        expires_at: DateTime<Utc>,
    ) -> Result<(Lease, LeasedMachine)> {
        debug!(
            "Looking for available {} machine in region {}",
            role.as_str(),
            region
        );

        // Find an available machine in the region (not currently leased)
        // Also fetch private_ip for private network communication
        let machine: Option<(String, Option<String>, String)> = sqlx::query_as(
            r#"
            SELECT m.id, m.private_ip, m.region
            FROM machines m
            LEFT JOIN leases l ON m.id = l.machine_id
            WHERE m.region = ?1
              AND m.state = 'available'
              AND l.id IS NULL
            LIMIT 1
            "#,
        )
        .bind(region)
        .fetch_optional(&mut **tx)
        .await?;

        let (machine_id, private_ip, machine_region) = machine
            .ok_or_else(|| anyhow!("No available machines in region {}", region))?;

        // Create lease
        let lease_id = format!("lease_{}", Uuid::new_v4());
        let acquired_at = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO leases (id, run_id, machine_id, role, acquired_at, expires_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
        )
        .bind(&lease_id)
        .bind(run_id)
        .bind(&machine_id)
        .bind(role.as_str())
        .bind(acquired_at.to_rfc3339())
        .bind(expires_at.to_rfc3339())
        .execute(&mut **tx)
        .await?;

        // Update machine state
        sqlx::query(
            r#"
            UPDATE machines
            SET state = 'leased', updated_at = datetime('now')
            WHERE id = ?1
            "#,
        )
        .bind(&machine_id)
        .execute(&mut **tx)
        .await?;

        debug!(
            "Acquired {} machine {} in region {} (private_ip: {:?})",
            role.as_str(),
            machine_id,
            region,
            private_ip
        );

        let lease = Lease {
            id: lease_id,
            run_id: run_id.to_string(),
            machine_id: machine_id.clone(),
            role,
            acquired_at,
            expires_at,
            last_heartbeat: None,
        };

        let machine_info = LeasedMachine {
            machine_id,
            private_ip,
            region: machine_region,
        };

        Ok((lease, machine_info))
    }

    /// Renew all leases for a run
    #[allow(dead_code)]
    pub async fn renew(&self, run_id: &str, ttl: Duration) -> Result<()> {
        let expires_at = Utc::now() + ttl;
        let now = Utc::now();

        let result = sqlx::query(
            r#"
            UPDATE leases
            SET expires_at = ?1, last_heartbeat = ?2
            WHERE run_id = ?3
            "#,
        )
        .bind(expires_at.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(run_id)
        .execute(&self.pool)
        .await?;

        debug!(
            "Renewed {} leases for run {}",
            result.rows_affected(),
            run_id
        );

        Ok(())
    }

    /// Release all leases for a run
    pub async fn release(&self, run_id: &str) -> Result<()> {
        info!("Releasing leases for run {}", run_id);

        let mut tx = self.pool.begin().await?;

        // Get all machines for this run
        let machines: Vec<(String,)> = sqlx::query_as(
            r#"
            SELECT machine_id FROM leases WHERE run_id = ?1
            "#,
        )
        .bind(run_id)
        .fetch_all(&mut *tx)
        .await?;

        // Delete leases
        sqlx::query(
            r#"
            DELETE FROM leases WHERE run_id = ?1
            "#,
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await?;

        // Update machine states back to available
        for (machine_id,) in machines {
            sqlx::query(
                r#"
                UPDATE machines
                SET state = 'available', updated_at = datetime('now')
                WHERE id = ?1
                "#,
            )
            .bind(&machine_id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;

        info!("Released leases for run {}", run_id);

        Ok(())
    }

    /// Check for expired leases and reclaim machines
    pub async fn cleanup_expired(&self) -> Result<Vec<String>> {
        let now = Utc::now();

        // Find expired leases
        let expired: Vec<(String, String)> = sqlx::query_as(
            r#"
            SELECT id, machine_id
            FROM leases
            WHERE expires_at < ?1
            "#,
        )
        .bind(now.to_rfc3339())
        .fetch_all(&self.pool)
        .await?;

        if expired.is_empty() {
            return Ok(Vec::new());
        }

        warn!("Found {} expired leases", expired.len());

        let mut tx = self.pool.begin().await?;
        let mut reclaimed = Vec::new();

        for (lease_id, machine_id) in expired {
            // Delete lease
            sqlx::query(
                r#"
                DELETE FROM leases WHERE id = ?1
                "#,
            )
            .bind(&lease_id)
            .execute(&mut *tx)
            .await?;

            // Update machine state
            sqlx::query(
                r#"
                UPDATE machines
                SET state = 'available', updated_at = datetime('now')
                WHERE id = ?1
                "#,
            )
            .bind(&machine_id)
            .execute(&mut *tx)
            .await?;

            reclaimed.push(machine_id);
        }

        tx.commit().await?;

        info!("Reclaimed {} machines from expired leases", reclaimed.len());

        Ok(reclaimed)
    }

    /// Get all active leases
    pub async fn list_active_leases(&self) -> Result<Vec<Lease>> {
        let rows: Vec<(String, String, String, String, String, String, Option<String>)> =
            sqlx::query_as(
                r#"
                SELECT id, run_id, machine_id, role, acquired_at, expires_at, last_heartbeat
                FROM leases
                ORDER BY acquired_at DESC
                "#,
            )
            .fetch_all(&self.pool)
            .await?;

        let leases = rows
            .into_iter()
            .map(
                |(id, run_id, machine_id, role, acquired_at, expires_at, last_heartbeat)| Lease {
                    id,
                    run_id,
                    machine_id,
                    role: MachineRole::from_str(&role).unwrap(),
                    acquired_at: DateTime::parse_from_rfc3339(&acquired_at)
                        .unwrap()
                        .with_timezone(&Utc),
                    expires_at: DateTime::parse_from_rfc3339(&expires_at)
                        .unwrap()
                        .with_timezone(&Utc),
                    last_heartbeat: last_heartbeat.and_then(|s| {
                        DateTime::parse_from_rfc3339(&s)
                            .ok()
                            .map(|dt| dt.with_timezone(&Utc))
                    }),
                },
            )
            .collect();

        Ok(leases)
    }

    /// Get leases for a specific run
    #[allow(dead_code)]
    pub async fn get_leases_for_run(&self, run_id: &str) -> Result<Vec<Lease>> {
        let rows: Vec<(String, String, String, String, String, String, Option<String>)> =
            sqlx::query_as(
                r#"
                SELECT id, run_id, machine_id, role, acquired_at, expires_at, last_heartbeat
                FROM leases
                WHERE run_id = ?1
                ORDER BY acquired_at DESC
                "#,
            )
            .bind(run_id)
            .fetch_all(&self.pool)
            .await?;

        let leases = rows
            .into_iter()
            .map(
                |(id, run_id, machine_id, role, acquired_at, expires_at, last_heartbeat)| Lease {
                    id,
                    run_id,
                    machine_id,
                    role: MachineRole::from_str(&role).unwrap(),
                    acquired_at: DateTime::parse_from_rfc3339(&acquired_at)
                        .unwrap()
                        .with_timezone(&Utc),
                    expires_at: DateTime::parse_from_rfc3339(&expires_at)
                        .unwrap()
                        .with_timezone(&Utc),
                    last_heartbeat: last_heartbeat.and_then(|s| {
                        DateTime::parse_from_rfc3339(&s)
                            .ok()
                            .map(|dt| dt.with_timezone(&Utc))
                    }),
                },
            )
            .collect();

        Ok(leases)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Database;

    async fn setup_test_db() -> Database {
        let db = Database::new_in_memory().await.unwrap();

        // Insert test machines
        sqlx::query(
            r#"
            INSERT INTO machines (id, name, region, state)
            VALUES
                ('machine-1', 'iad-1', 'iad', 'available'),
                ('machine-2', 'iad-2', 'iad', 'available'),
                ('machine-3', 'fra-1', 'fra', 'available'),
                ('machine-4', 'nrt-1', 'nrt', 'available')
            "#,
        )
        .execute(db.pool())
        .await
        .unwrap();

        db
    }

    #[tokio::test]
    async fn test_acquire_and_release() {
        let db = setup_test_db().await;
        let manager = LeaseManager::new(db.pool().clone());

        let ttl = Duration::minutes(10);
        let lease_set = manager
            .acquire("run-1", &["iad".to_string()], &["fra".to_string()], ttl)
            .await
            .unwrap();

        assert_eq!(lease_set.server_machines.len(), 1);
        assert_eq!(lease_set.client_machines.len(), 1);
        assert_eq!(lease_set.leases.len(), 2);

        // Release leases
        manager.release("run-1").await.unwrap();

        // Verify machines are available again
        let leases = manager.list_active_leases().await.unwrap();
        assert_eq!(leases.len(), 0);
    }

    #[tokio::test]
    async fn test_expired_lease_cleanup() {
        let db = setup_test_db().await;
        let manager = LeaseManager::new(db.pool().clone());

        // Acquire with very short TTL
        let ttl = Duration::seconds(-10); // Already expired
        manager
            .acquire("run-1", &["iad".to_string()], &[], ttl)
            .await
            .unwrap();

        // Cleanup expired leases
        let reclaimed = manager.cleanup_expired().await.unwrap();
        assert_eq!(reclaimed.len(), 1);

        // Verify no active leases
        let leases = manager.list_active_leases().await.unwrap();
        assert_eq!(leases.len(), 0);
    }

    #[tokio::test]
    async fn test_renew_leases() {
        let db = setup_test_db().await;
        let manager = LeaseManager::new(db.pool().clone());

        let ttl = Duration::minutes(10);
        manager
            .acquire("run-1", &["iad".to_string()], &[], ttl)
            .await
            .unwrap();

        // Renew
        manager.renew("run-1", Duration::minutes(20)).await.unwrap();

        let leases = manager.get_leases_for_run("run-1").await.unwrap();
        assert_eq!(leases.len(), 1);
        assert!(leases[0].last_heartbeat.is_some());
    }
}
