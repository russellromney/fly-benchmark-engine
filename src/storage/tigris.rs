//! Tigris (S3-compatible) client for binary uploads

use anyhow::{Context, Result};
use s3::bucket::Bucket;
use s3::creds::Credentials;
use s3::Region;
use std::path::Path;
use tracing::info;

#[derive(Debug)]
pub struct TigrisClient {
    bucket: Box<Bucket>,
}

impl TigrisClient {
    /// Create a new Tigris client from environment variables.
    ///
    /// Required env vars (set automatically when Tigris bucket is attached to Fly app):
    /// - AWS_ACCESS_KEY_ID
    /// - AWS_SECRET_ACCESS_KEY
    /// - AWS_ENDPOINT_URL_S3
    /// - BUCKET_NAME
    pub fn from_env() -> Result<Self> {
        let access_key = std::env::var("AWS_ACCESS_KEY_ID")
            .context("AWS_ACCESS_KEY_ID not set")?;
        let secret_key = std::env::var("AWS_SECRET_ACCESS_KEY")
            .context("AWS_SECRET_ACCESS_KEY not set")?;
        let endpoint = std::env::var("AWS_ENDPOINT_URL_S3")
            .context("AWS_ENDPOINT_URL_S3 not set")?;
        let bucket_name = std::env::var("BUCKET_NAME")
            .context("BUCKET_NAME not set")?;

        Self::new(&access_key, &secret_key, &endpoint, &bucket_name)
    }

    /// Create a new Tigris client with explicit credentials.
    pub fn new(
        access_key: &str,
        secret_key: &str,
        endpoint: &str,
        bucket_name: &str,
    ) -> Result<Self> {
        let credentials = Credentials::new(
            Some(access_key),
            Some(secret_key),
            None,
            None,
            None,
        )?;

        let region = Region::Custom {
            region: "auto".to_string(),
            endpoint: endpoint.to_string(),
        };

        let bucket = Bucket::new(bucket_name, region, credentials)?
            .with_path_style();

        Ok(Self { bucket })
    }

    /// Upload a binary file to Tigris and return a presigned download URL.
    ///
    /// The key is constructed as: `binaries/{run_id}/{filename}`
    pub async fn upload_binary(
        &self,
        binary_path: &Path,
        run_id: &str,
    ) -> Result<String> {
        let filename = binary_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid binary filename")?;

        let key = format!("binaries/{}/{}", run_id, filename);
        let content = tokio::fs::read(binary_path).await
            .context("Failed to read binary file")?;

        let size = content.len();
        info!(key = %key, size_bytes = size, "Uploading binary to Tigris");

        self.bucket
            .put_object(&key, &content)
            .await
            .context("Failed to upload to Tigris")?;

        // Generate presigned URL valid for 1 hour
        let presigned_url = self.bucket
            .presign_get(&key, 3600, None)
            .await
            .context("Failed to generate presigned URL")?;

        info!(key = %key, "Binary uploaded successfully");
        Ok(presigned_url)
    }

    /// Download a file from Tigris.
    ///
    /// The key can be any S3 path (e.g., "runs/run123/machine456.db")
    pub async fn download_file(&self, key: &str) -> Result<Vec<u8>> {
        info!(key = %key, "Downloading file from Tigris");

        let response = self.bucket
            .get_object(key)
            .await
            .context("Failed to download from Tigris")?;

        info!(key = %key, size_bytes = response.bytes().len(), "File downloaded successfully");
        Ok(response.bytes().to_vec())
    }

    /// Delete a binary from Tigris.
    #[allow(dead_code)]
    pub async fn delete_binary(&self, run_id: &str, filename: &str) -> Result<()> {
        let key = format!("binaries/{}/{}", run_id, filename);
        self.bucket
            .delete_object(&key)
            .await
            .context("Failed to delete from Tigris")?;
        Ok(())
    }

    /// Clean up all binaries for a run.
    #[allow(dead_code)]
    pub async fn cleanup_run(&self, run_id: &str) -> Result<()> {
        let prefix = format!("binaries/{}/", run_id);
        let objects = self.bucket
            .list(prefix.clone(), None)
            .await
            .context("Failed to list objects")?;

        for list in objects {
            for obj in list.contents {
                self.bucket
                    .delete_object(&obj.key)
                    .await
                    .context("Failed to delete object")?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tigris_client_missing_env() {
        // Clear env vars to test error handling
        std::env::remove_var("AWS_ACCESS_KEY_ID");
        let result = TigrisClient::from_env();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("AWS_ACCESS_KEY_ID"));
    }
}
