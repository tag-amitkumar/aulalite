// crates/backend/src/storage/mod.rs
//! S3-compatible blob storage abstraction. Production implementation wraps
//! aws-sdk-s3 against an S3-compatible object store (RustFS in the AulaLite
//! stack); tests inject MockS3Client.

pub mod mock;
pub mod object_store;

use async_trait::async_trait;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("s3 error: {0}")]
    S3(String),
    #[error("object not found: {0}")]
    NotFound(String),
    #[error("size mismatch: expected {expected}, observed {observed}")]
    SizeMismatch { expected: i64, observed: i64 },
    #[error("bucket bootstrap failed: {0}")]
    BucketBootstrap(String),
}

/// Object metadata returned by `head_object`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectHead {
    pub size_bytes: i64,
    pub content_type: Option<String>,
}

/// Operations the upload handlers need from blob storage.
#[async_trait]
pub trait S3Client: Send + Sync {
    /// Mint a presigned URL the client uses to PUT bytes directly.
    /// `content_type` and `content_length` are baked into the signed URL,
    /// so the client must `PUT` with matching headers.
    async fn presigned_put_url(
        &self,
        key: &str,
        content_type: &str,
        content_length: i64,
        ttl: Duration,
    ) -> Result<String, StorageError>;

    /// Mint a presigned URL the client uses to GET bytes for display/download.
    async fn presigned_get_url(&self, key: &str, ttl: Duration) -> Result<String, StorageError>;

    /// Mint a presigned GET URL whose response says
    /// `Content-Disposition: attachment` (see [`attachment_disposition`]), so a
    /// browser SAVES the object as `filename` instead of opening it.
    ///
    /// A plain GET URL cannot do that for the browser: it lives on the storage
    /// origin, and browsers ignore `<a download>` on another origin's link, so
    /// a "Download" button pointing at it just navigated away to the file.
    /// Stores that cannot override response headers fall back to the plain URL.
    async fn presigned_download_url(
        &self,
        key: &str,
        ttl: Duration,
        filename: &str,
    ) -> Result<String, StorageError> {
        let _ = filename;
        self.presigned_get_url(key, ttl).await
    }

    /// HEAD the object; used by `/uploads/:id/complete` to verify size + presence.
    async fn head_object(&self, key: &str) -> Result<ObjectHead, StorageError>;

    /// Hard delete the object. The DB row is separately marked `pruned`.
    async fn delete_object(&self, key: &str) -> Result<(), StorageError>;

    /// Server-side direct upload (bypasses presigned URLs). Used by the
    /// recording sidecar to push remuxed MP4 bytes to the bucket. Phase 1b-δ.
    async fn put_object(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
    ) -> Result<(), StorageError>;

    /// Server-side direct upload that STREAMS from a file on disk.
    ///
    /// `put_object` takes a `Vec<u8>`, so uploading a recording through it
    /// holds the entire MP4 in memory. A two-hour class is routinely 1-3 GB,
    /// and the retention janitor can process several sessions back to back, so
    /// that path could OOM the backend container. Recording uploads use this
    /// instead, which hands the object store a streaming body.
    async fn put_object_file(
        &self,
        key: &str,
        path: &std::path::Path,
        content_type: &str,
    ) -> Result<(), StorageError>;

    /// Idempotent bucket creation. Called at backend startup.
    async fn ensure_bucket(&self, name: &str) -> Result<(), StorageError>;
}

/// RFC 5987 `attr-char`: everything else in a `filename*` value is
/// percent-encoded.
const RFC5987_ATTR: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// A `Content-Disposition` value that makes a browser save the response as
/// `filename`. `filename*` (RFC 6266) carries the exact UTF-8 name; the quoted
/// `filename` is the ASCII fallback for clients that ignore it, with quotes,
/// backslashes, control and non-ASCII characters replaced by `_`.
pub fn attachment_disposition(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let exact = percent_encoding::utf8_percent_encode(filename, RFC5987_ATTR);
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{exact}")
}

#[cfg(test)]
mod tests {
    use super::attachment_disposition;

    #[test]
    fn attachment_disposition_saves_under_the_given_name() {
        assert_eq!(
            attachment_disposition("Audit Course - 2026-09-29 18-23 UTC.mp4"),
            "attachment; filename=\"Audit Course - 2026-09-29 18-23 UTC.mp4\"; \
             filename*=UTF-8''Audit%20Course%20-%202026-09-29%2018-23%20UTC.mp4"
        );
    }

    #[test]
    fn attachment_disposition_cannot_be_broken_out_of_and_keeps_unicode() {
        let value = attachment_disposition("Физика \"A\\B\".mp4");
        // The quoted fallback can never be closed early or escaped.
        assert!(value.starts_with("attachment; filename=\"______ _A_B_.mp4\"; "));
        // The exact name survives, fully percent-encoded (no raw quote/space).
        assert!(value.ends_with(
            "filename*=UTF-8''%D0%A4%D0%B8%D0%B7%D0%B8%D0%BA%D0%B0%20%22A%5CB%22.mp4"
        ));
    }
}
