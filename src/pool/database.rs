use anyhow::Result;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use sqlx::migrate::MigrateDatabase;
use std::path::Path;
use std::str::FromStr;
use tracing::info;

/// Database connection pool for the orchestrator
#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Create a new database connection pool
    ///
    /// If the database file doesn't exist, it will be created.
    /// Migrations will be automatically applied.
    pub async fn new(database_url: &str) -> Result<Self> {
        info!("Connecting to database: {}", database_url);

        // Create database if it doesn't exist
        if !sqlx::Sqlite::database_exists(database_url).await? {
            info!("Database doesn't exist, creating it");
            sqlx::Sqlite::create_database(database_url).await?;
        }

        // Create connection pool
        let options = SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;

        // Run migrations
        info!("Running database migrations");
        sqlx::migrate!("./migrations").run(&pool).await?;

        info!("Database initialized successfully");

        Ok(Self { pool })
    }

    /// Create an in-memory database (for testing)
    #[allow(dead_code)]
    pub async fn new_in_memory() -> Result<Self> {
        Self::new("sqlite::memory:").await
    }

    /// Create database from file path
    pub async fn new_from_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        let database_url = format!("sqlite://{}", path.display());
        Self::new(&database_url).await
    }

    /// Get the underlying connection pool
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Close the database connection pool
    #[allow(dead_code)]
    pub async fn close(self) {
        self.pool.close().await;
    }

    /// Get database statistics
    pub async fn stats(&self) -> DatabaseStats {
        DatabaseStats {
            size: self.pool.size(),
            idle: self.pool.num_idle(),
        }
    }
}

/// Database statistics
#[derive(Debug, Clone)]
pub struct DatabaseStats {
    pub size: u32,
    pub idle: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Row;

    #[tokio::test]
    async fn test_in_memory_database() {
        let db = Database::new_in_memory().await.unwrap();

        // Verify we can query the database
        let result = sqlx::query("SELECT COUNT(*) as count FROM machines")
            .fetch_one(db.pool())
            .await
            .unwrap();

        let count: i64 = result.get("count");
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn test_database_stats() {
        let db = Database::new_in_memory().await.unwrap();
        let stats = db.stats().await;

        assert!(stats.size > 0);
    }
}
