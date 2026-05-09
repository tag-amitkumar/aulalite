// crates/backend/src/services/recording.rs
//! Live class recording: ffmpeg wrapper trait, path helpers, time math.
//! RecorderTool trait + Mock land in Task 7; production impl in Task 8.

use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("ffmpeg failed: {0}")]
    FfmpegFailed(String),
    #[error("ffprobe failed: {0}")]
    FfprobeFailed(String),
    #[error("io: {0}")]
    Io(String),
}

/// Returns the MinIO object key for a recording's MP4.
/// `<tenant_simple>/<year>/<month>/<asset_id_simple>/recording.mp4`
pub fn recording_object_key(
    tenant_id: Uuid,
    asset_id: Uuid,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    use chrono::Datelike;
    format!(
        "{}/{:04}/{:02}/{}/recording.mp4",
        tenant_id.simple(),
        now.year(),
        now.month(),
        asset_id.simple(),
    )
}

/// Generates the contents of an ffmpeg `-f concat` manifest for the given
/// segment paths. Each line is `file '<path>'` with single-quote escaping
/// (an embedded quote becomes `'\''`).
pub fn concat_list_for(segments: &[PathBuf]) -> String {
    let mut out = String::with_capacity(segments.len() * 64);
    for seg in segments {
        let path = seg.to_string_lossy();
        let escaped = path.replace('\'', "'\\''");
        out.push_str("file '");
        out.push_str(&escaped);
        out.push_str("'\n");
    }
    out
}

/// Returns `(message_created_at - recording_started_at).total_seconds()`,
/// clamped to >= 0.0. Used by chat replay window queries to convert wall-clock
/// timestamps into video-relative offsets.
pub fn video_offset_seconds(
    message_created_at: chrono::DateTime<chrono::Utc>,
    recording_started_at: chrono::DateTime<chrono::Utc>,
) -> f64 {
    let delta = message_created_at - recording_started_at;
    let secs = delta.num_milliseconds() as f64 / 1000.0;
    if secs < 0.0 { 0.0 } else { secs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t() -> Uuid { Uuid::parse_str("9c2f4a8e-7b13-4f7c-91d2-b6a8e5c0d3e1").unwrap() }
    fn a() -> Uuid { Uuid::parse_str("4f1a2c8b-9d6e-4a7f-8c5b-3d2e1f9a0c8e").unwrap() }

    #[test]
    fn object_key_uses_simple_uuids_and_zero_padded_month() {
        let when = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 12, 0, 0).unwrap();
        let key = recording_object_key(t(), a(), when);
        assert_eq!(
            key,
            "9c2f4a8e7b134f7c91d2b6a8e5c0d3e1/2026/05/4f1a2c8b9d6e4a7f8c5b3d2e1f9a0c8e/recording.mp4"
        );
    }

    #[test]
    fn object_key_zero_pads_january() {
        let when = chrono::Utc.with_ymd_and_hms(2026, 1, 9, 0, 0, 0).unwrap();
        let key = recording_object_key(t(), a(), when);
        assert!(key.contains("/2026/01/"));
    }

    #[test]
    fn concat_list_for_simple_segments() {
        let segs = vec![PathBuf::from("/recordings/aula/x/y/z/seg1.mp4"), PathBuf::from("/recordings/aula/x/y/z/seg2.mp4")];
        let out = concat_list_for(&segs);
        assert_eq!(
            out,
            "file '/recordings/aula/x/y/z/seg1.mp4'\nfile '/recordings/aula/x/y/z/seg2.mp4'\n"
        );
    }

    #[test]
    fn concat_list_for_path_with_single_quote_escapes() {
        let segs = vec![PathBuf::from("/path/with'quote.mp4")];
        let out = concat_list_for(&segs);
        // The single quote is escaped: ' → '\''.
        assert_eq!(out, "file '/path/with'\\''quote.mp4'\n");
    }

    #[test]
    fn concat_list_for_empty_returns_empty_string() {
        assert_eq!(concat_list_for(&[]), "");
    }

    #[test]
    fn video_offset_simple() {
        let started = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 12, 0, 0).unwrap();
        let msg = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 12, 1, 30).unwrap();
        assert_eq!(video_offset_seconds(msg, started), 90.0);
    }

    #[test]
    fn video_offset_clamps_to_zero_when_message_predates_start() {
        let started = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 12, 0, 0).unwrap();
        let msg = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 11, 59, 0).unwrap();
        assert_eq!(video_offset_seconds(msg, started), 0.0);
    }

    #[test]
    fn video_offset_subsecond() {
        let started = chrono::Utc.with_ymd_and_hms(2026, 5, 9, 12, 0, 0).unwrap();
        let msg = started + chrono::Duration::milliseconds(500);
        assert!((video_offset_seconds(msg, started) - 0.5).abs() < 1e-9);
    }
}
