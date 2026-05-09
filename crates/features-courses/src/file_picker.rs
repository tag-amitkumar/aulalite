// crates/features-courses/src/file_picker.rs
//! Generic upload widget. The `validation` submodule is pure and unit-testable;
//! the rest of the file (XHR-based upload flow) lands in Task 20.

pub mod validation {
    /// Mirrors the backend matrix; provides instant client-side feedback.
    pub fn client_side_check(
        purpose: &str,
        content_type: &str,
        size_bytes: i64,
        allowed_types: &[&str],
        max_size_bytes: i64,
    ) -> Result<(), String> {
        if size_bytes < 0 {
            return Err("size must be non-negative".to_string());
        }
        if !allowed_types
            .iter()
            .any(|t| t.eq_ignore_ascii_case(content_type))
        {
            return Err(format!(
                "content type {content_type} not allowed for purpose {purpose}"
            ));
        }
        if size_bytes > max_size_bytes {
            return Err(format!(
                "size {size_bytes} exceeds {max_size_bytes} cap for purpose {purpose}"
            ));
        }
        Ok(())
    }

    pub const COVER_TYPES: &[&str] = &["image/jpeg", "image/png", "image/webp"];
    pub const VIDEO_TYPES: &[&str] = &["video/mp4", "video/webm"];
    pub const ATTACHMENT_TYPES: &[&str] = &[
        "application/pdf",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "application/zip",
        "text/plain",
        "text/csv",
        "image/jpeg",
        "image/png",
        "image/webp",
        "audio/mpeg",
        "video/mp4",
    ];
    pub const COVER_MAX: i64 = 5 * 1024 * 1024;
    pub const VIDEO_MAX: i64 = 500 * 1024 * 1024;
    pub const ATTACHMENT_MAX: i64 = 100 * 1024 * 1024;
}

#[cfg(test)]
mod tests {
    use super::validation::*;

    #[test]
    fn cover_accepts_jpeg() {
        assert!(client_side_check("cover", "image/jpeg", 1000, COVER_TYPES, COVER_MAX).is_ok());
    }

    #[test]
    fn cover_rejects_svg() {
        let err = client_side_check("cover", "image/svg+xml", 1000, COVER_TYPES, COVER_MAX)
            .unwrap_err();
        assert!(err.contains("not allowed"));
    }

    #[test]
    fn cover_rejects_oversized() {
        let err = client_side_check("cover", "image/png", COVER_MAX + 1, COVER_TYPES, COVER_MAX)
            .unwrap_err();
        assert!(err.contains("exceeds"));
    }

    #[test]
    fn video_accepts_mp4_under_cap() {
        assert!(client_side_check("video", "video/mp4", 100_000_000, VIDEO_TYPES, VIDEO_MAX).is_ok());
    }

    #[test]
    fn attachment_rejects_executable() {
        let err = client_side_check(
            "attachment",
            "application/x-msdownload",
            1000,
            ATTACHMENT_TYPES,
            ATTACHMENT_MAX,
        )
        .unwrap_err();
        assert!(err.contains("not allowed"));
    }
}
