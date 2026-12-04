// crates/backend/src/storage/mock.rs
//! In-memory mock for testing. Captures every call and serves deterministic
//! presigned URLs and HEAD responses based on what tests "simulate".

use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum S3Call {
    PresignPut {
        key: String,
        content_type: String,
        content_length: i64,
        ttl_secs: u64,
    },
    PresignGet {
        key: String,
        ttl_secs: u64,
    },
    Head {
        key: String,
    },
    GetRange {
        key: String,
        range: Option<String>,
    },
    Delete {
        key: String,
    },
    PutObject {
        key: String,
        size: usize,
        content_type: String,
    },
    EnsureBucket {
        name: String,
    },
}

#[derive(Clone, Default)]
pub struct MockS3Client {
    pub calls: Arc<Mutex<Vec<S3Call>>>,
    /// Objects the test has "simulated" being in storage.
    /// Map key -> (size, content_type).
    pub objects: Arc<Mutex<HashMap<String, (i64, String)>>>,
}

impl MockS3Client {
    pub fn new() -> Self {
        Self::default()
    }

    /// Test helper: declare that an object exists with the given size + type.
    /// Used to make `head_object` return success.
    pub fn simulate_object(
        &self,
        key: impl Into<String>,
        size: i64,
        content_type: impl Into<String>,
    ) {
        self.objects
            .lock()
            .unwrap()
            .insert(key.into(), (size, content_type.into()));
    }

    pub fn calls(&self) -> Vec<S3Call> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: S3Call) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl S3Client for MockS3Client {
    async fn presigned_put_url(
        &self,
        key: &str,
        content_type: &str,
        content_length: i64,
        ttl: Duration,
    ) -> Result<String, StorageError> {
        self.record(S3Call::PresignPut {
            key: key.to_string(),
            content_type: content_type.to_string(),
            content_length,
            ttl_secs: ttl.as_secs(),
        });
        Ok(format!("https://mock.s3/put/{key}?ttl={}", ttl.as_secs()))
    }

    async fn presigned_get_url(&self, key: &str, ttl: Duration) -> Result<String, StorageError> {
        self.record(S3Call::PresignGet {
            key: key.to_string(),
            ttl_secs: ttl.as_secs(),
        });
        Ok(format!("https://mock.s3/get/{key}?ttl={}", ttl.as_secs()))
    }

    async fn head_object(&self, key: &str) -> Result<ObjectHead, StorageError> {
        self.record(S3Call::Head {
            key: key.to_string(),
        });
        let objects = self.objects.lock().unwrap();
        match objects.get(key) {
            Some((size, ct)) => Ok(ObjectHead {
                size_bytes: *size,
                content_type: Some(ct.clone()),
            }),
            None => Err(StorageError::NotFound(key.to_string())),
        }
    }

    /// Serves `size` deterministic bytes (`byte i == i % 251`) for a simulated
    /// object, honouring a single `bytes=a-b` / `bytes=a-` / `bytes=-n` range.
    async fn get_object_range(
        &self,
        key: &str,
        range: Option<&str>,
    ) -> Result<ObjectRange, StorageError> {
        self.record(S3Call::GetRange {
            key: key.to_string(),
            range: range.map(str::to_string),
        });
        let (size, content_type) = self
            .objects
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .ok_or_else(|| StorageError::NotFound(key.to_string()))?;
        let size = size.max(0) as u64;
        let span = match range {
            None => None,
            Some(value) => {
                let spec = value.trim().strip_prefix("bytes=").unwrap_or("");
                let (start, end) = spec.split_once('-').unwrap_or(("", ""));
                let parsed = match (start.trim(), end.trim()) {
                    ("", suffix) => suffix
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .map(|n| (size.saturating_sub(n), size.saturating_sub(1))),
                    (a, "") => a.parse::<u64>().ok().map(|a| (a, size.saturating_sub(1))),
                    (a, b) => match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(a), Ok(b)) if a <= b => Some((a, b.min(size.saturating_sub(1)))),
                        _ => None,
                    },
                };
                match parsed {
                    Some((a, b)) if a < size && a <= b => Some((a, b)),
                    _ => {
                        return Ok(ObjectRange {
                            status: 416,
                            content_length: Some(0),
                            content_range: Some(format!("bytes */{size}")),
                            content_type: None,
                            body: Box::pin(futures_util::stream::empty()),
                        })
                    }
                }
            }
        };
        let (start, end, status) = match span {
            Some((a, b)) => (a, b, 206),
            None => (0, size.saturating_sub(1), 200),
        };
        let bytes: Vec<u8> = if size == 0 {
            Vec::new()
        } else {
            (start..=end).map(|i| (i % 251) as u8).collect()
        };
        Ok(ObjectRange {
            status,
            content_length: Some(bytes.len() as u64),
            content_range: (status == 206).then(|| format!("bytes {start}-{end}/{size}")),
            content_type: Some(content_type),
            body: Box::pin(futures_util::stream::once(async move {
                Ok(axum::body::Bytes::from(bytes))
            })),
        })
    }

    async fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        self.record(S3Call::Delete {
            key: key.to_string(),
        });
        self.objects.lock().unwrap().remove(key);
        Ok(())
    }

    async fn put_object(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), StorageError> {
        self.record(S3Call::PutObject {
            key: key.to_string(),
            size: body.len(),
            content_type: content_type.to_string(),
        });
        // Mock the object existing for subsequent head_object calls.
        self.objects.lock().unwrap().insert(
            key.to_string(),
            (body.len() as i64, content_type.to_string()),
        );
        Ok(())
    }

    async fn put_object_file(
        &self,
        key: &str,
        path: &std::path::Path,
        content_type: &str,
    ) -> Result<(), StorageError> {
        // The mock records the same call shape as put_object so existing
        // assertions keep working; it reads the file only to learn its size.
        let size = tokio::fs::metadata(path)
            .await
            .map_err(|e| {
                StorageError::S3(format!(
                    "put_object_file: cannot stat {}: {e}",
                    path.display()
                ))
            })?
            .len() as usize;
        self.record(S3Call::PutObject {
            key: key.to_string(),
            size,
            content_type: content_type.to_string(),
        });
        self.objects
            .lock()
            .unwrap()
            .insert(key.to_string(), (size as i64, content_type.to_string()));
        Ok(())
    }

    async fn ensure_bucket(&self, name: &str) -> Result<(), StorageError> {
        self.record(S3Call::EnsureBucket {
            name: name.to_string(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_records_all_call_types() {
        let s3 = MockS3Client::new();
        s3.simulate_object("k", 100, "image/png");
        let _ = s3
            .presigned_put_url("k", "image/png", 100, Duration::from_secs(900))
            .await
            .unwrap();
        let _ = s3
            .presigned_get_url("k", Duration::from_secs(900))
            .await
            .unwrap();
        let head = s3.head_object("k").await.unwrap();
        s3.delete_object("k").await.unwrap();
        s3.ensure_bucket("aulalite").await.unwrap();
        let calls = s3.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(head.size_bytes, 100);
        assert!(matches!(calls[0], S3Call::PresignPut { .. }));
        assert!(matches!(calls[4], S3Call::EnsureBucket { .. }));
    }

    #[tokio::test]
    async fn head_returns_not_found_for_unsimulated_key() {
        let s3 = MockS3Client::new();
        let err = s3.head_object("missing").await.unwrap_err();
        assert!(matches!(err, StorageError::NotFound(_)));
    }
}
