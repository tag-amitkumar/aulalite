// crates/backend/src/storage/object_store.rs
//! Production `S3Client` implementation backed by aws-sdk-s3 against an
//! S3-compatible object store. AulaLite ships RustFS (https://rustfs.com) as
//! the bundled store, but any S3-compatible endpoint works. Uses path-style
//! addressing (force_path_style=true) which RustFS/MinIO require; AWS S3 itself
//! accepts both.

use super::*;
use async_trait::async_trait;
use aws_config::{BehaviorVersion, Region};
use aws_credential_types::Credentials;
use aws_sdk_s3::{
    config::Builder as S3ConfigBuilder, presigning::PresigningConfig, primitives::ByteStream,
    Client,
};
use std::time::Duration;

#[derive(Clone)]
pub struct S3CompatClient {
    pub client: Client,
    pub bucket: String,
}

pub struct S3CompatConfig {
    pub endpoint_url: String,
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl S3CompatClient {
    pub fn new(cfg: S3CompatConfig) -> Self {
        let credentials = Credentials::new(
            cfg.access_key_id,
            cfg.secret_access_key,
            None,
            None,
            "static",
        );
        let s3_config = S3ConfigBuilder::new()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(cfg.endpoint_url)
            .region(Region::new(cfg.region))
            .credentials_provider(credentials)
            .force_path_style(true)
            .build();
        let client = Client::from_conf(s3_config);
        Self {
            client,
            bucket: cfg.bucket,
        }
    }
}

fn map_err<E: std::fmt::Debug>(prefix: &str, err: E) -> StorageError {
    StorageError::S3(format!("{prefix}: {err:?}"))
}

#[async_trait]
impl S3Client for S3CompatClient {
    async fn presigned_put_url(
        &self,
        key: &str,
        content_type: &str,
        content_length: i64,
        ttl: Duration,
    ) -> Result<String, StorageError> {
        let presigning =
            PresigningConfig::expires_in(ttl).map_err(|e| map_err("presigning config", e))?;
        let req = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .content_type(content_type)
            .content_length(content_length)
            .presigned(presigning)
            .await
            .map_err(|e| map_err("presigned put", e))?;
        Ok(req.uri().to_string())
    }

    async fn presigned_get_url(&self, key: &str, ttl: Duration) -> Result<String, StorageError> {
        let presigning =
            PresigningConfig::expires_in(ttl).map_err(|e| map_err("presigning config", e))?;
        let req = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .presigned(presigning)
            .await
            .map_err(|e| map_err("presigned get", e))?;
        Ok(req.uri().to_string())
    }

    async fn head_object(&self, key: &str) -> Result<ObjectHead, StorageError> {
        let resp = self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await;
        match resp {
            Ok(o) => Ok(ObjectHead {
                size_bytes: o.content_length().unwrap_or(0),
                content_type: o.content_type().map(|s| s.to_string()),
            }),
            Err(e) => {
                let svc_err = e.into_service_error();
                if svc_err.is_not_found() {
                    Err(StorageError::NotFound(key.to_string()))
                } else {
                    Err(StorageError::S3(format!("head_object: {svc_err:?}")))
                }
            }
        }
    }

    async fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        let _ = ByteStream::from_static(b""); // ensure import path is valid
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| map_err("delete_object", e))?;
        Ok(())
    }

    async fn put_object(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), StorageError> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(body))
            .content_type(content_type)
            .send()
            .await
            .map_err(|e| map_err("put_object", e))?;
        Ok(())
    }

    async fn ensure_bucket(&self, name: &str) -> Result<(), StorageError> {
        // HEAD bucket; if 404, create.
        let head = self.client.head_bucket().bucket(name).send().await;
        if head.is_ok() {
            return Ok(());
        }
        let svc_err = head.err().unwrap().into_service_error();
        if !svc_err.is_not_found() {
            return Err(StorageError::BucketBootstrap(format!(
                "head_bucket failed (non-404): {svc_err:?}"
            )));
        }
        self.client
            .create_bucket()
            .bucket(name)
            .send()
            .await
            .map_err(|e| StorageError::BucketBootstrap(format!("create_bucket: {e:?}")))?;
        Ok(())
    }
}
