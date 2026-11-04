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
    #[error("recording storage limit reached")]
    RecordingStorageLimitReached,
    #[error("recording finalization commit outcome is uncertain: {0}")]
    FinalizationCommitUncertain(String),
}

/// Returns the object-storage key for a recording's MP4.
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
    if secs < 0.0 {
        0.0
    } else {
        secs
    }
}

use crate::db::recordings as db_rec;
use crate::storage::S3Client;
use async_trait::async_trait;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[async_trait]
pub trait RecorderTool: Send + Sync {
    /// Concatenate fmp4 segments via ffmpeg `-c copy` (no re-encode).
    /// Writes the produced MP4 to `output`.
    async fn remux_to_mp4(&self, segments: &[PathBuf], output: &Path) -> Result<(), RecorderError>;

    /// Probe duration in seconds via ffprobe.
    async fn probe_duration_seconds(&self, path: &Path) -> Result<i32, RecorderError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecorderCall {
    Remux {
        segments: Vec<PathBuf>,
        output: PathBuf,
    },
    ProbeDuration {
        path: PathBuf,
    },
}

/// Test-only stub for `RecorderTool`. `#[doc(hidden)]` so it does not
/// surface in generated rustdoc and so production callers do not stumble
/// onto it via tab-completion.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct MockRecorderTool {
    pub calls: Arc<Mutex<Vec<RecorderCall>>>,
    pub duration_seconds: Arc<Mutex<i32>>,
}

impl MockRecorderTool {
    pub fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            duration_seconds: Arc::new(Mutex::new(60)),
        }
    }

    pub fn set_duration_seconds(&self, s: i32) {
        *self.duration_seconds.lock().unwrap() = s;
    }

    pub fn calls(&self) -> Vec<RecorderCall> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: RecorderCall) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl RecorderTool for MockRecorderTool {
    async fn remux_to_mp4(&self, segments: &[PathBuf], output: &Path) -> Result<(), RecorderError> {
        self.record(RecorderCall::Remux {
            segments: segments.to_vec(),
            output: output.to_path_buf(),
        });
        std::fs::write(output, b"\x00\x00\x00\x18ftypmp42")
            .map_err(|e| RecorderError::Io(e.to_string()))?;
        Ok(())
    }

    async fn probe_duration_seconds(&self, path: &Path) -> Result<i32, RecorderError> {
        self.record(RecorderCall::ProbeDuration {
            path: path.to_path_buf(),
        });
        Ok(*self.duration_seconds.lock().unwrap())
    }
}

#[derive(Clone, Default)]
pub struct RealFfmpegRecorder;

impl RealFfmpegRecorder {
    pub fn new() -> Self {
        Self
    }
}

/// What one recorded segment holds, as far as joining segments is concerned.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentLayout {
    pub has_video: bool,
    pub has_audio: bool,
    /// Sample rate and channel count of the first audio stream.
    pub audio: Option<(u32, u32)>,
    pub duration_seconds: f64,
}

async fn probe_layout(path: &Path) -> Result<SegmentLayout, RecorderError> {
    #[derive(serde::Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<ProbeStream>,
        format: Option<ProbeFormat>,
    }
    #[derive(serde::Deserialize)]
    struct ProbeStream {
        codec_type: Option<String>,
        sample_rate: Option<String>,
        channels: Option<u32>,
    }
    #[derive(serde::Deserialize)]
    struct ProbeFormat {
        duration: Option<String>,
    }
    let output = tokio::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,sample_rate,channels:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .await
        .map_err(|e| RecorderError::Io(format!("spawn ffprobe: {e}")))?;
    if !output.status.success() {
        return Err(RecorderError::FfprobeFailed(
            String::from_utf8_lossy(&output.stderr).to_string(),
        ));
    }
    let probe: Probe = serde_json::from_slice(&output.stdout)
        .map_err(|e| RecorderError::FfprobeFailed(format!("parse layout: {e}")))?;
    let kind = |k: &str| {
        probe
            .streams
            .iter()
            .any(|s| s.codec_type.as_deref() == Some(k))
    };
    let audio = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
        .and_then(|s| Some((s.sample_rate.as_deref()?.parse().ok()?, s.channels?)));
    Ok(SegmentLayout {
        has_video: kind("video"),
        has_audio: kind("audio"),
        audio,
        duration_seconds: probe
            .format
            .and_then(|f| f.duration)
            .and_then(|d| d.parse().ok())
            .unwrap_or(0.0),
    })
}

/// ffmpeg arguments that rewrite one segment into the recording's common
/// layout: video first, then audio, whichever of them the recording has.
///
/// MediaMTX writes a publish's tracks in the order it negotiated them, and a
/// teacher whose tab reloads or reconnects mid-class publishes again with that
/// order free to change. The concat demuxer pairs streams by POSITION, so it
/// spliced the second part's video into the first part's audio track and vice
/// versa: the recording came out about twice as long as the class and broken
/// after the join (seen on real classes at 167-190% of their length).
///
/// A part lacking a track the others have (an audio-only broadcast that later
/// gained a camera, or the reverse) gets a stand-in so every part still has the
/// same layout: silence like the other parts' audio, or a tiny black picture
/// whose H.264 parameter sets travel in-band, so a player crossing the join
/// never decodes one part's frames with the other's settings. Real tracks are
/// only ever copied, never re-encoded.
pub fn normalize_segment_args(
    segment: &Path,
    layout: &SegmentLayout,
    want_video: bool,
    want_audio: bool,
    audio: (u32, u32),
    target: &Path,
) -> Vec<std::ffi::OsString> {
    fn push(args: &mut Vec<std::ffi::OsString>, parts: &[&str]) {
        args.extend(parts.iter().map(std::ffi::OsString::from));
    }
    let mut inputs: Vec<std::ffi::OsString> =
        vec!["-y".into(), "-i".into(), segment.as_os_str().into()];
    let mut outputs: Vec<std::ffi::OsString> = Vec::new();
    let duration = format!("{:.3}", layout.duration_seconds.max(0.1));
    let mut next_input = 1;
    if want_video {
        if layout.has_video {
            push(&mut outputs, &["-map", "0:v:0", "-c:v", "copy"]);
        } else {
            push(
                &mut inputs,
                &[
                    "-f",
                    "lavfi",
                    "-t",
                    duration.as_str(),
                    "-i",
                    "color=c=black:s=320x180:r=5",
                ],
            );
            let map = format!("{next_input}:v:0");
            push(
                &mut outputs,
                &[
                    "-map",
                    map.as_str(),
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-tune",
                    "stillimage",
                    "-profile:v",
                    "baseline",
                    "-pix_fmt",
                    "yuv420p",
                    "-x264-params",
                    "repeat-headers=1",
                ],
            );
            next_input += 1;
        }
    }
    if want_audio {
        if layout.has_audio {
            push(&mut outputs, &["-map", "0:a:0", "-c:a", "copy"]);
        } else {
            let (rate, channels) = audio;
            let layout_name = if channels == 1 { "mono" } else { "stereo" };
            let silence = format!("anullsrc=r={rate}:cl={layout_name}");
            push(
                &mut inputs,
                &[
                    "-f",
                    "lavfi",
                    "-t",
                    duration.as_str(),
                    "-i",
                    silence.as_str(),
                ],
            );
            let map = format!("{next_input}:a:0");
            push(
                &mut outputs,
                &["-map", map.as_str(), "-c:a", "libopus", "-b:a", "24k"],
            );
        }
    }
    inputs.extend(outputs);
    push(&mut inputs, &["-f", "mp4"]);
    inputs.push(target.as_os_str().into());
    inputs
}

async fn run_ffmpeg(args: &[std::ffi::OsString]) -> Result<(), RecorderError> {
    let status = tokio::process::Command::new("ffmpeg")
        .args(args)
        .stderr(std::process::Stdio::piped())
        .output()
        .await
        .map_err(|e| RecorderError::Io(format!("spawn ffmpeg: {e}")))?;
    if !status.status.success() {
        let stderr = String::from_utf8_lossy(&status.stderr);
        let tail = if stderr.len() > 1000 {
            let mut start = stderr.len() - 1000;
            while !stderr.is_char_boundary(start) {
                start += 1;
            }
            stderr[start..].to_string()
        } else {
            stderr.to_string()
        };
        return Err(RecorderError::FfmpegFailed(tail));
    }
    Ok(())
}

/// Bring every segment of a multi-part recording to one layout (see
/// [`normalize_segment_args`]), returning the rewritten parts in order.
async fn normalize_segments(
    segments: &[PathBuf],
    work: &Path,
) -> Result<Vec<PathBuf>, RecorderError> {
    let mut layouts = Vec::with_capacity(segments.len());
    for segment in segments {
        layouts.push(probe_layout(segment).await?);
    }
    let want_video = layouts.iter().any(|l| l.has_video);
    let want_audio = layouts.iter().any(|l| l.has_audio);
    let audio = layouts.iter().find_map(|l| l.audio).unwrap_or((48_000, 2));
    let mut parts = Vec::with_capacity(segments.len());
    for (index, (segment, layout)) in segments.iter().zip(&layouts).enumerate() {
        let target = work.join(format!("part-{index:05}.mp4"));
        run_ffmpeg(&normalize_segment_args(
            segment, layout, want_video, want_audio, audio, &target,
        ))
        .await?;
        parts.push(target);
    }
    Ok(parts)
}

#[async_trait]
impl RecorderTool for RealFfmpegRecorder {
    async fn remux_to_mp4(&self, segments: &[PathBuf], output: &Path) -> Result<(), RecorderError> {
        // An uninterrupted broadcast is one segment and needs no joining. A
        // class with several (the teacher reconnected) is first brought to one
        // stream layout so the parts join like with like.
        if segments.len() > 1 {
            let work = std::env::temp_dir()
                .join(format!("aulalite-remux-{}", uuid::Uuid::new_v4().simple()));
            tokio::fs::create_dir_all(&work)
                .await
                .map_err(|e| RecorderError::Io(format!("create remux dir: {e}")))?;
            let joined = async {
                let parts = normalize_segments(segments, &work).await?;
                concat_copy(&parts, output).await
            }
            .await;
            let _ = tokio::fs::remove_dir_all(&work).await;
            return joined;
        }
        concat_copy(segments, output).await
    }

    async fn probe_duration_seconds(&self, path: &Path) -> Result<i32, RecorderError> {
        self.probe_duration(path).await
    }
}

impl RealFfmpegRecorder {
    async fn probe_duration(&self, path: &Path) -> Result<i32, RecorderError> {
        let output = tokio::process::Command::new("ffprobe")
            .arg("-v")
            .arg("error")
            .arg("-show_entries")
            .arg("format=duration")
            .arg("-of")
            .arg("default=nw=1:nk=1")
            .arg(path)
            .output()
            .await
            .map_err(|e| RecorderError::Io(format!("spawn ffprobe: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RecorderError::FfprobeFailed(stderr.to_string()));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let secs: f64 = stdout
            .trim()
            .parse()
            .map_err(|e| RecorderError::FfprobeFailed(format!("parse duration: {e}")))?;
        Ok(secs.max(0.0).round() as i32)
    }
}

/// Join already-compatible MP4/fMP4 files with the concat demuxer, copying
/// every stream (no re-encode).
async fn concat_copy(segments: &[PathBuf], output: &Path) -> Result<(), RecorderError> {
    let manifest_path = std::env::temp_dir().join(format!(
        "aulalite-concat-{}.txt",
        uuid::Uuid::new_v4().simple()
    ));
    tokio::fs::write(&manifest_path, concat_list_for(segments))
        .await
        .map_err(|e| RecorderError::Io(format!("write manifest: {e}")))?;
    let args: Vec<std::ffi::OsString> = vec![
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        manifest_path.as_os_str().into(),
        "-c".into(),
        "copy".into(),
        output.as_os_str().into(),
    ];
    let result = run_ffmpeg(&args).await;
    let _ = tokio::fs::remove_file(&manifest_path).await;
    result
}

/// How often a long remux or upload refreshes its recording row's
/// `processing_updated_at`. The sweep fails rows untouched for 15 minutes as
/// orphans of a crashed worker; a multi-hour class uploading to Google Drive
/// over a home uplink can legitimately take longer than that.
const PROCESSING_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(60);

/// Run `work` while keeping the recording row visibly alive (see
/// [`PROCESSING_HEARTBEAT`]). A failed heartbeat is only logged: the work
/// itself decides the outcome.
async fn with_heartbeat<T>(
    pool: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    recording_id: uuid::Uuid,
    work: impl std::future::Future<Output = T>,
) -> T {
    tokio::pin!(work);
    let mut ticker = tokio::time::interval(PROCESSING_HEARTBEAT);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await; // the first tick completes immediately
    loop {
        tokio::select! {
            out = &mut work => return out,
            _ = ticker.tick() => {
                if let Err(e) = touch_processing(pool, tenant_id, recording_id).await {
                    tracing::warn!(error = %e, %recording_id, "recording heartbeat failed");
                }
            }
        }
    }
}

async fn touch_processing(
    pool: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    recording_id: uuid::Uuid,
) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(|e| format!("tx begin: {e}"))?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("set_config: {e}"))?;
    db_rec::touch_processing(&mut tx, recording_id)
        .await
        .map_err(|e| format!("touch: {e}"))?;
    tx.commit().await.map_err(|e| format!("tx commit: {e}"))
}

/// The name a recording gets in Google Drive, where the Drive's owner manages
/// it: the course and when the class started, e.g.
/// `Audit Course - 2026-09-29 18-23 UTC.mp4`, never a storage key. Characters
/// file systems reject are replaced.
pub fn recording_file_name(
    course_title: &str,
    started_at: chrono::DateTime<chrono::Utc>,
) -> String {
    let cleaned: String = course_title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let title = cleaned.trim().trim_matches('.').trim();
    let title = if title.is_empty() {
        "Class recording"
    } else {
        title
    };
    format!("{title} - {}.mp4", started_at.format("%Y-%m-%d %H-%M UTC"))
}

/// Course title for a session, read under the session's tenant. Only used to
/// name the Drive file, so any failure falls back to a generic name.
async fn course_title_for(
    pool: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
    session_id: uuid::Uuid,
) -> String {
    let lookup = async {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant_id.to_string())
            .execute(&mut *tx)
            .await?;
        let title: Option<String> = sqlx::query_scalar(
            "SELECT c.title FROM live_sessions ls JOIN courses c ON c.id = ls.course_id
              WHERE ls.id = $1 AND ls.tenant_id = $2",
        )
        .bind(session_id)
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok::<_, sqlx::Error>(title)
    };
    match lookup.await {
        Ok(Some(title)) => title,
        Ok(None) => String::new(),
        Err(e) => {
            tracing::warn!(error = %e, %session_id, "course title lookup for recording name failed");
            String::new()
        }
    }
}

/// Where a finished recording's MP4 ended up: the `file_assets.bucket` /
/// `object_key` pair. For Google Drive the bucket is
/// `google-drive:<folder id>` and the key is the Drive file id.
struct StoredRecording {
    bucket: String,
    object_key: String,
}

/// Best-effort removal of an uploaded recording whose database finalization
/// failed, from whichever store holds it.
async fn discard_stored(
    storage: &dyn S3Client,
    drive: Option<&crate::services::google_drive::GoogleDriveClient>,
    stored: &StoredRecording,
) {
    if crate::services::google_drive::is_drive_bucket(&stored.bucket) {
        match drive {
            Some(drive) => {
                if let Err(e) = drive.delete_file(&stored.object_key).await {
                    tracing::warn!(error = %e, file_id = %stored.object_key, "failed to delete unfinalized Drive recording");
                }
            }
            None => {
                tracing::warn!(file_id = %stored.object_key, "unfinalized Drive recording left behind: Drive is not configured")
            }
        }
    } else if let Err(delete_error) = storage.delete_object(&stored.object_key).await {
        tracing::warn!(?delete_error, key = %stored.object_key, "failed to delete unfinalized recording object");
    }
}

/// Processes one ended session: insert pending → remux → upload → mark available.
/// The MP4 goes to Google Drive when `drive` is configured, otherwise to the
/// object store. Returns Ok(Some(recording_id)) on success, Ok(None) if session
/// is too short or another sweep already won the race, Err on processing failure.
#[allow(clippy::too_many_arguments)]
pub async fn process_one_session(
    pool: &sqlx::PgPool,
    storage: &dyn S3Client,
    bucket: &str,
    drive: Option<&crate::services::google_drive::GoogleDriveClient>,
    recorder: &dyn RecorderTool,
    recordings_dir: &std::path::Path,
    tenant_id: uuid::Uuid,
    session_id: uuid::Uuid,
    started_at: chrono::DateTime<chrono::Utc>,
    ended_at: chrono::DateTime<chrono::Utc>,
) -> Result<Option<uuid::Uuid>, RecorderError> {
    let duration_initial = (ended_at - started_at).num_seconds() as i32;
    if duration_initial < 5 {
        return Ok(None);
    }

    let tenant_id_str = tenant_id.to_string();

    // Step 1: atomically create/claim pending -> remuxing. This also makes the
    // manual retry endpoint functional: resetting a failed row to pending lets
    // the next sweep claim it without creating a duplicate recording.
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| RecorderError::Io(format!("tx begin: {e}")))?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(&tenant_id_str)
        .execute(&mut *tx)
        .await
        .map_err(|e| RecorderError::Io(format!("set_config: {e}")))?;
    let row = db_rec::claim_for_processing(
        &mut tx,
        tenant_id,
        session_id,
        started_at,
        ended_at,
        duration_initial,
    )
    .await
    .map_err(|e| RecorderError::Io(format!("insert_pending: {e}")))?;
    tx.commit()
        .await
        .map_err(|e| RecorderError::Io(format!("tx commit: {e}")))?;
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };

    // Refuse expensive remux work when the plan is already exactly full. The
    // exact byte-size reservation is acquired after ffmpeg produces the MP4.
    match crate::db::usage_limits::recording_storage_capacity(pool, tenant_id, 1).await {
        Ok(decision) if decision.is_limit_reached() => {
            mark_failed(pool, row.id, tenant_id, "recording_storage_limit_reached").await;
            return Err(RecorderError::RecordingStorageLimitReached);
        }
        Ok(_) => {}
        Err(e) => {
            mark_failed(
                pool,
                row.id,
                tenant_id,
                &format!("recording quota preflight: {e}"),
            )
            .await;
            return Err(RecorderError::Io(format!("recording quota preflight: {e}")));
        }
    }

    // Step 3: enumerate segments.
    let segments = match enumerate_session_segments(recordings_dir, tenant_id, session_id) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => {
            mark_failed(pool, row.id, tenant_id, "no segments found on disk").await;
            return Err(RecorderError::Io("no segments".into()));
        }
        Err(e) => {
            mark_failed(pool, row.id, tenant_id, &format!("enumerate: {e}")).await;
            return Err(RecorderError::Io(e.to_string()));
        }
    };

    // Step 4: remux to tmp MP4.
    let tmp_mp4 =
        std::env::temp_dir().join(format!("aulalite-recording-{}.mp4", session_id.simple()));
    if let Err(e) = with_heartbeat(
        pool,
        tenant_id,
        row.id,
        recorder.remux_to_mp4(&segments, &tmp_mp4),
    )
    .await
    {
        mark_failed(pool, row.id, tenant_id, &format!("ffmpeg: {e}")).await;
        return Err(e);
    }

    // Step 5: probe duration.
    let duration = match recorder.probe_duration_seconds(&tmp_mp4).await {
        Ok(d) => d.max(1),
        Err(e) => {
            mark_failed(pool, row.id, tenant_id, &format!("ffprobe: {e}")).await;
            return Err(e);
        }
    };

    // Step 6: status → uploading. Same rationale as Step 2.
    if let Err(e) = transition_status(pool, &tenant_id_str, row.id, "uploading").await {
        mark_failed(
            pool,
            row.id,
            tenant_id,
            &format!("set status uploading: {e}"),
        )
        .await;
        return Err(RecorderError::Io(e));
    }

    // Step 7: size the MP4, then stream it to the object store.
    //
    // Only the metadata is read here. A two-hour class remuxes to 1-3 GB and
    // the janitor can process several sessions back to back, so buffering the
    // whole file into a Vec<u8> before uploading risked OOM-ing the container.
    let mp4_size = match tokio::fs::metadata(&tmp_mp4).await {
        Ok(m) => m.len() as i64,
        Err(e) => {
            mark_failed(pool, row.id, tenant_id, &format!("stat mp4: {e}")).await;
            return Err(RecorderError::Io(e.to_string()));
        }
    };

    let asset_id = uuid::Uuid::new_v4();

    // Reserve exact bytes before the object-store write. The reservation is a
    // short DB transaction and prevents concurrent recording workers from both
    // consuming the tenant's final available storage.
    match crate::db::usage_limits::reserve_recording_storage(pool, tenant_id, row.id, mp4_size)
        .await
    {
        Ok(decision) if decision.is_limit_reached() => {
            let _ = tokio::fs::remove_file(&tmp_mp4).await;
            mark_failed(pool, row.id, tenant_id, "recording_storage_limit_reached").await;
            return Err(RecorderError::RecordingStorageLimitReached);
        }
        Ok(_) => {}
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp_mp4).await;
            mark_failed(
                pool,
                row.id,
                tenant_id,
                &format!("reserve recording quota: {e}"),
            )
            .await;
            return Err(RecorderError::Io(format!("reserve recording quota: {e}")));
        }
    }

    // Upload, streamed from disk in bounded chunks: to the configured Google
    // Drive folder, otherwise to the object store. Either way the file stays
    // private; viewers only ever reach it through the authenticated stream.
    let stored = match drive {
        Some(drive) => {
            let course_title = course_title_for(pool, tenant_id, session_id).await;
            let metadata = crate::services::google_drive::UploadMetadata {
                name: recording_file_name(&course_title, started_at),
                mime_type: "video/mp4".into(),
                description: Some(format!("AulaLite class recording, session {session_id}.")),
                app_properties: [
                    ("aulalite_tenant", tenant_id.to_string()),
                    ("aulalite_session", session_id.to_string()),
                    ("aulalite_recording", row.id.to_string()),
                ]
                .into_iter()
                .map(|(key, value)| (key.to_string(), value))
                .collect(),
            };
            with_heartbeat(
                pool,
                tenant_id,
                row.id,
                drive.upload_file(&tmp_mp4, &metadata),
            )
            .await
            .map(|(file, folder)| StoredRecording {
                bucket: format!(
                    "{}{folder}",
                    crate::services::google_drive::DRIVE_BUCKET_PREFIX
                ),
                object_key: file.id,
            })
            .map_err(|e| format!("google drive upload: {e}"))
        }
        None => {
            let key = recording_object_key(tenant_id, asset_id, chrono::Utc::now());
            with_heartbeat(
                pool,
                tenant_id,
                row.id,
                storage.put_object_file(&key, &tmp_mp4, "video/mp4"),
            )
            .await
            .map(|()| StoredRecording {
                bucket: bucket.to_string(),
                object_key: key,
            })
            .map_err(|e| format!("s3 put: {e}"))
        }
    };
    let stored = match stored {
        Ok(stored) => stored,
        Err(reason) => {
            if let Err(release_error) =
                crate::db::usage_limits::release_recording_reservation(pool, tenant_id, row.id)
                    .await
            {
                tracing::warn!(?release_error, recording_id = %row.id, "failed to release recording quota reservation");
            }
            let _ = tokio::fs::remove_file(&tmp_mp4).await;
            mark_failed(pool, row.id, tenant_id, &reason).await;
            return Err(RecorderError::Io(reason));
        }
    };

    // Step 8: validate the still-current plan, insert the file_asset, consume
    // the reservation, and mark available in one atomic DB transaction.
    let finalization: Result<(), RecorderError> = async {
        let mut tx = pool
            .begin()
            .await
            .map_err(|e| RecorderError::Io(format!("tx begin: {e}")))?;
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(&tenant_id_str)
            .execute(&mut *tx)
            .await
            .map_err(|e| RecorderError::Io(format!("set_config: {e}")))?;
        let final_quota = crate::db::usage_limits::validate_recording_finalization(
            &mut tx, tenant_id, row.id, mp4_size,
        )
        .await
        .map_err(|e| RecorderError::Io(format!("validate recording quota: {e}")))?;
        if final_quota.is_limit_reached() {
            return Err(RecorderError::RecordingStorageLimitReached);
        }

        // Resolve the owner inside the tenant-scoped transaction. A bare pool
        // read is filtered by FORCE RLS under the production database role.
        let owner_user_id: uuid::Uuid = sqlx::query_scalar(
            "SELECT primary_teacher_id
               FROM live_sessions
              WHERE id = $1 AND tenant_id = $2",
        )
        .bind(session_id)
        .bind(tenant_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| RecorderError::Io(format!("fetch session owner: {e}")))?;
        sqlx::query(
            "INSERT INTO file_assets (id, tenant_id, owner_user_id, bucket, object_key,
                                      content_type, size_bytes, status, visibility,
                                      linked_entity_type, linked_entity_id)
             VALUES ($1, $2, $3, $4, $5, 'video/mp4', $6, 'available', 'private',
                     'session_recording', $7)",
        )
        .bind(asset_id)
        .bind(tenant_id)
        .bind(owner_user_id)
        .bind(&stored.bucket)
        .bind(&stored.object_key)
        .bind(mp4_size)
        .bind(row.id)
        .execute(&mut *tx)
        .await
        .map_err(|e| RecorderError::Io(format!("insert file_asset: {e}")))?;
        db_rec::mark_available(&mut tx, row.id, asset_id, duration)
            .await
            .map_err(|e| RecorderError::Io(format!("mark_available: {e}")))?;
        crate::db::usage_limits::consume_recording_reservation(&mut tx, row.id)
            .await
            .map_err(|e| RecorderError::Io(format!("consume recording reservation: {e}")))?;
        tx.commit()
            .await
            .map_err(|e| RecorderError::FinalizationCommitUncertain(e.to_string()))?;
        Ok(())
    }
    .await;

    if let Err(error) = finalization {
        if matches!(&error, RecorderError::FinalizationCommitUncertain(_)) {
            // A lost connection cannot tell us whether COMMIT reached
            // PostgreSQL. Never delete the object or downgrade the row here:
            // if the commit landed, doing either would corrupt an available
            // recording. If it did not, the in-progress sweep reclaims the row
            // and the byte reservation expires automatically.
            tracing::error!(recording_id = %row.id, error = %error, "recording finalization commit outcome uncertain");
            let _ = tokio::fs::remove_file(&tmp_mp4).await;
            return Err(error);
        }
        // The DB mutation did not complete, so the object must not remain as
        // untracked/billable storage. Deletion and reservation release are
        // independently best-effort and loudly observable.
        discard_stored(storage, drive, &stored).await;
        if let Err(release_error) =
            crate::db::usage_limits::release_recording_reservation(pool, tenant_id, row.id).await
        {
            tracing::warn!(?release_error, recording_id = %row.id, "failed to release recording quota reservation");
        }
        let _ = tokio::fs::remove_file(&tmp_mp4).await;
        mark_failed(pool, row.id, tenant_id, &error.to_string()).await;
        return Err(error);
    }

    // Step 10: best-effort cleanup of the temp MP4.
    let _ = tokio::fs::remove_file(&tmp_mp4).await;

    Ok(Some(row.id))
}

/// Transitions a recording row to `new_status` inside its own short tx, with
/// `app.tenant_id` set first so RLS policies on `recordings` apply. Returns
/// a stringified error on failure so callers can wrap into RecorderError.
async fn transition_status(
    pool: &sqlx::PgPool,
    tenant_id_str: &str,
    id: uuid::Uuid,
    new_status: &str,
) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(|e| format!("tx begin: {e}"))?;
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id_str)
        .execute(&mut *tx)
        .await
        .map_err(|e| format!("set_config: {e}"))?;
    db_rec::set_status(&mut tx, id, new_status, None)
        .await
        .map_err(|e| format!("set_status({new_status}): {e}"))?;
    tx.commit().await.map_err(|e| format!("tx commit: {e}"))?;
    Ok(())
}

/// Public counterpart of `mark_failed` for use by the background sweep when
/// reclaiming stuck rows. Same semantics — best-effort, logs on error.
pub async fn mark_orphan_failed(
    pool: &sqlx::PgPool,
    id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    reason: &str,
) {
    mark_failed(pool, id, tenant_id, reason).await;
}

async fn mark_failed(pool: &sqlx::PgPool, id: uuid::Uuid, tenant_id: uuid::Uuid, reason: &str) {
    // Truncate at a UTF-8 char boundary so we never panic on non-ASCII paths
    // (ffmpeg can emit them).
    let truncated = if reason.len() > 1000 {
        let mut start = reason.len() - 1000;
        while start < reason.len() && !reason.is_char_boundary(start) {
            start += 1;
        }
        &reason[start..]
    } else {
        reason
    };
    let tx = pool.begin().await;
    match tx {
        Ok(mut tx) => {
            if let Err(e) = sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
                .bind(tenant_id.to_string())
                .execute(&mut *tx)
                .await
            {
                tracing::warn!(?e, ?id, "mark_failed: set_config failed");
                return;
            }
            if let Err(e) = db_rec::set_status(&mut tx, id, "failed", Some(truncated)).await {
                tracing::warn!(?e, ?id, "mark_failed: set_status failed");
                return;
            }
            match tx.commit().await {
                Ok(()) => {
                    // Release in a separate transaction so a cleanup failure
                    // cannot roll back the operationally important `failed`
                    // state. Reservations are lease-bound as a final fallback.
                    if let Err(e) =
                        crate::db::usage_limits::release_recording_reservation(pool, tenant_id, id)
                            .await
                    {
                        tracing::warn!(?e, ?id, "mark_failed: release quota reservation failed");
                    }
                }
                Err(e) => tracing::warn!(?e, ?id, "mark_failed: tx commit failed"),
            }
        }
        Err(e) => {
            tracing::warn!(?e, ?id, "mark_failed: tx begin failed");
        }
    }
}

/// Enumerates segment files under `<recordings_dir>/aula/<tenant_simple>/*/<session_simple>/`.
/// Walks the course directory dimension because the sweep doesn't know the course_id.
/// Returns segments sorted by mtime ASC.
fn enumerate_session_segments(
    recordings_dir: &std::path::Path,
    tenant_id: uuid::Uuid,
    session_id: uuid::Uuid,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    let session_simple = session_id.simple().to_string();
    let tenant_simple = tenant_id.simple().to_string();
    let mut segments = Vec::new();
    let tenant_dir = recordings_dir.join("aula").join(&tenant_simple);
    if !tenant_dir.exists() {
        return Ok(segments);
    }
    for course_entry in std::fs::read_dir(&tenant_dir)? {
        let course_dir = course_entry?.path();
        if !course_dir.is_dir() {
            continue;
        }
        let session_dir = course_dir.join(&session_simple);
        if !session_dir.is_dir() {
            continue;
        }
        for seg_entry in std::fs::read_dir(&session_dir)? {
            let p = seg_entry?.path();
            if p.is_file() {
                segments.push(p);
            }
        }
    }
    segments.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
    });
    Ok(segments)
}

/// Runs one pass of the retention janitor. Each recording is pruned once it is
/// older than its tenant's configured `recording_retention_days`;
/// `default_retention_days` is the global SAFETY-CAP fallback applied only when
/// a tenant's value is NULL. For each prunable recording: best-effort S3 delete
/// → mark file_asset pruned → delete recording row. Returns count of recordings
/// deleted.
pub async fn run_retention_janitor(
    pool: &sqlx::PgPool,
    storage: &dyn S3Client,
    drive: Option<&crate::services::google_drive::GoogleDriveClient>,
    default_retention_days: i64,
    batch_limit: i64,
) -> Result<u64, RecorderError> {
    let pairs = db_rec::list_for_retention_prune(pool, default_retention_days, batch_limit)
        .await
        .map_err(|e| RecorderError::Io(format!("list_for_retention: {e}")))?;
    let mut count = 0u64;
    for (recording_id, file_asset_id, tenant_id) in pairs {
        // tenant_id is carried from the discovery query (under system context),
        // so no second per-row lookup is needed — that lookup was both an N+1
        // round-trip and itself RLS-filtered to zero rows under aulalite_app.

        if let Some(fid) = file_asset_id {
            // Fetch file_asset inside a tx with RLS context to get the object_key.
            let asset_opt: Option<crate::db::file_assets::FileAssetRow> = {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| RecorderError::Io(format!("tx begin: {e}")))?;
                let _ = sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
                    .bind(tenant_id.to_string())
                    .execute(&mut *tx)
                    .await;
                let result = sqlx::query_as::<_, crate::db::file_assets::FileAssetRow>(
                    "SELECT id, tenant_id, owner_user_id, bucket, object_key, content_type, size_bytes,
                            status, visibility, linked_entity_type, linked_entity_id, created_at
                       FROM file_assets WHERE id = $1"
                ).bind(fid).fetch_optional(&mut *tx).await.ok().flatten();
                let _ = tx.commit().await;
                result
            };
            if let Some(asset) = asset_opt {
                if crate::services::google_drive::is_drive_bucket(&asset.bucket) {
                    // Keep the rows until Drive confirms the file is gone:
                    // pruning them first would strand the file in the owner's
                    // Drive with nothing left pointing at it. The next pass
                    // retries.
                    let Some(drive) = drive else {
                        tracing::warn!(%recording_id, "recording is in Google Drive but Drive is not configured; not pruning it");
                        continue;
                    };
                    if let Err(e) = drive.delete_file(&asset.object_key).await {
                        tracing::warn!(error = %e, %recording_id, "Drive recording delete failed; retrying next pass");
                        continue;
                    }
                } else {
                    let _ = storage.delete_object(&asset.object_key).await;
                }
            }

            // Mark file_asset pruned (separate tx with tenant context).
            if let Ok(mut tx) = pool.begin().await {
                let _ = sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
                    .bind(tenant_id.to_string())
                    .execute(&mut *tx)
                    .await;
                let _ = sqlx::query("UPDATE file_assets SET status='pruned' WHERE id=$1")
                    .bind(fid)
                    .execute(&mut *tx)
                    .await;
                let _ = tx.commit().await;
            }
        }

        // Delete the recordings row (separate tx with tenant context).
        if let Ok(mut tx) = pool.begin().await {
            let _ = sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
                .bind(tenant_id.to_string())
                .execute(&mut *tx)
                .await;
            let _ = db_rec::delete_by_id(&mut tx, recording_id).await;
            let _ = tx.commit().await;
        }
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t() -> Uuid {
        Uuid::parse_str("9c2f4a8e-7b13-4f7c-91d2-b6a8e5c0d3e1").unwrap()
    }
    fn a() -> Uuid {
        Uuid::parse_str("4f1a2c8b-9d6e-4a7f-8c5b-3d2e1f9a0c8e").unwrap()
    }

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
    fn recording_files_are_named_after_the_course_and_class_time() {
        let at = chrono::Utc
            .with_ymd_and_hms(2026, 9, 29, 18, 23, 5)
            .unwrap();
        assert_eq!(
            recording_file_name("Audit Course", at),
            "Audit Course - 2026-09-29 18-23 UTC.mp4"
        );
        // Path separators and characters Windows rejects never reach the name;
        // a title that is nothing but those still names the file.
        assert_eq!(
            recording_file_name("Maths: Unit 1/2 <draft>?", at),
            "Maths- Unit 1-2 -draft-- - 2026-09-29 18-23 UTC.mp4"
        );
        assert_eq!(
            recording_file_name("  ..  ", at),
            "Class recording - 2026-09-29 18-23 UTC.mp4"
        );
    }

    #[test]
    fn concat_list_for_simple_segments() {
        let segs = vec![
            PathBuf::from("/recordings/aula/x/y/z/seg1.mp4"),
            PathBuf::from("/recordings/aula/x/y/z/seg2.mp4"),
        ];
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

    fn layout(video: bool, audio: bool) -> SegmentLayout {
        SegmentLayout {
            has_video: video,
            has_audio: audio,
            audio: audio.then_some((48_000, 2)),
            duration_seconds: 12.5,
        }
    }

    fn args_text(args: &[std::ffi::OsString]) -> String {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_complete_segment_is_only_reordered_never_reencoded() {
        let args = args_text(&normalize_segment_args(
            Path::new("/rec/seg.mp4"),
            &layout(true, true),
            true,
            true,
            (48_000, 2),
            Path::new("/tmp/part.mp4"),
        ));
        assert_eq!(
            args,
            "-y -i /rec/seg.mp4 -map 0:v:0 -c:v copy -map 0:a:0 -c:a copy -f mp4 /tmp/part.mp4"
        );
    }

    #[test]
    fn a_segment_without_audio_gets_matching_silence() {
        let args = args_text(&normalize_segment_args(
            Path::new("/rec/seg.mp4"),
            &layout(true, false),
            true,
            true,
            (48_000, 1),
            Path::new("/tmp/part.mp4"),
        ));
        assert!(args.contains("-map 0:v:0 -c:v copy"), "{args}");
        assert!(
            args.contains("-f lavfi -t 12.500 -i anullsrc=r=48000:cl=mono"),
            "{args}"
        );
        assert!(args.contains("-map 1:a:0 -c:a libopus"), "{args}");
    }

    #[test]
    fn a_segment_without_video_gets_a_black_picture_with_in_band_parameters() {
        let args = args_text(&normalize_segment_args(
            Path::new("/rec/seg.mp4"),
            &layout(false, true),
            true,
            true,
            (48_000, 2),
            Path::new("/tmp/part.mp4"),
        ));
        assert!(
            args.contains("-f lavfi -t 12.500 -i color=c=black"),
            "{args}"
        );
        assert!(args.contains("-map 1:v:0 -c:v libx264"), "{args}");
        assert!(args.contains("repeat-headers=1"), "{args}");
        // Video first, then the segment's own audio, copied.
        assert!(
            args.find("1:v:0").unwrap() < args.find("0:a:0 -c:a copy").unwrap(),
            "{args}"
        );
    }

    /// Joins real fMP4 files with real ffmpeg when it is installed (it is in
    /// the backend image and the test image); skipped otherwise.
    #[tokio::test]
    async fn segments_with_swapped_or_missing_tracks_join_into_the_full_class() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("skipping: ffmpeg is not installed");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, args: &[&str]| {
            let path = dir.path().join(name);
            let status = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y"])
                .args(args)
                .args(["-movflags", "frag_keyframe+empty_moov", "-f", "mp4"])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success(), "fixture {name}");
            path
        };
        let tone = |secs: &str| format!("sine=frequency=440:sample_rate=48000:duration={secs}");
        let picture = |secs: &str| format!("testsrc=size=320x240:rate=25:duration={secs}");
        // Part 1: audio track first. Part 2 (the teacher republished): video
        // first. Part 3: the camera never came back, audio only.
        let first = make(
            "a.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                &tone("3"),
                "-f",
                "lavfi",
                "-i",
                &picture("3"),
                "-map",
                "0:a",
                "-map",
                "1:v",
                "-c:v",
                "libx264",
                "-c:a",
                "libopus",
            ],
        );
        let second = make(
            "b.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                &tone("4"),
                "-f",
                "lavfi",
                "-i",
                &picture("4"),
                "-map",
                "1:v",
                "-map",
                "0:a",
                "-c:v",
                "libx264",
                "-c:a",
                "libopus",
            ],
        );
        let third = make(
            "c.mp4",
            &["-f", "lavfi", "-i", &tone("2"), "-c:a", "libopus"],
        );

        let recorder = RealFfmpegRecorder::new();
        let out = dir.path().join("joined.mp4");
        recorder
            .remux_to_mp4(&[first.clone(), second.clone()], &out)
            .await
            .unwrap();
        let joined = probe_layout(&out).await.unwrap();
        assert!(joined.has_video && joined.has_audio);
        assert!(
            (joined.duration_seconds - 7.0).abs() < 0.5,
            "swapped track order must not stretch the recording: {}s",
            joined.duration_seconds
        );

        let out = dir.path().join("joined-3.mp4");
        recorder
            .remux_to_mp4(&[first, second, third], &out)
            .await
            .unwrap();
        let joined = probe_layout(&out).await.unwrap();
        assert!(joined.has_video && joined.has_audio);
        assert!(
            (joined.duration_seconds - 9.0).abs() < 0.6,
            "an audio-only part is kept: {}s",
            joined.duration_seconds
        );
    }

    #[tokio::test]
    async fn mock_recorder_remux_writes_stub_file() {
        let recorder = MockRecorderTool::new();
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out.mp4");
        recorder
            .remux_to_mp4(&[PathBuf::from("seg1.mp4")], &out)
            .await
            .unwrap();
        assert!(out.exists());
        let contents = std::fs::read(&out).unwrap();
        assert!(!contents.is_empty(), "stub MP4 must be non-empty");
    }

    #[tokio::test]
    async fn mock_recorder_probe_returns_configured_duration() {
        let recorder = MockRecorderTool::new();
        recorder.set_duration_seconds(120);
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out.mp4");
        recorder
            .remux_to_mp4(&[PathBuf::from("seg1.mp4")], &out)
            .await
            .unwrap();
        let dur = recorder.probe_duration_seconds(&out).await.unwrap();
        assert_eq!(dur, 120);
    }

    #[tokio::test]
    async fn mock_recorder_records_calls() {
        let recorder = MockRecorderTool::new();
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out.mp4");
        let segs = vec![PathBuf::from("a.mp4"), PathBuf::from("b.mp4")];
        recorder.remux_to_mp4(&segs, &out).await.unwrap();
        let _ = recorder.probe_duration_seconds(&out).await.unwrap();
        let calls = recorder.calls();
        assert_eq!(calls.len(), 2);
        assert!(matches!(calls[0], RecorderCall::Remux { .. }));
        assert!(matches!(calls[1], RecorderCall::ProbeDuration { .. }));
    }
}
