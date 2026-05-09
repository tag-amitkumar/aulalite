//! Phase 1a feature crate: courses, modules, lessons, enrollment, schedule.
//! Real screens added in subsequent tasks.

pub mod api;
pub mod app_shell;
pub mod dashboard;
pub mod course_list;
pub mod course_create;
pub mod course_detail;
pub mod course_builder;
pub mod lesson_editor;
pub mod course_people;
pub mod invite_modal;
pub mod code_modal;
pub mod redeem_code;
pub mod accept_invite;
pub mod series_scheduler;
pub mod schedule_view;
pub mod error_messages;
pub mod file_asset_image;
pub use file_asset_image::FileAssetImage;
pub mod file_picker;
pub mod lesson_outline_view;
pub use lesson_outline_view::{LessonOutlineView, LessonView};
pub mod course_cover_editor;
pub use course_cover_editor::CourseCoverEditor;
pub mod lesson_video_editor;
pub use lesson_video_editor::LessonVideoEditor;
pub mod lesson_files_editor;
pub use lesson_files_editor::LessonFilesEditor;
pub mod live_room_broadcast;
pub mod live_room_socket;
pub mod live_room_lobby;
pub mod live_room_shell;
pub mod live_room_view;
pub use live_room_shell::{LiveRoomShell, CallerRole, SessionStatus};
pub mod live_room_whep;
pub mod live_room_whip;
pub mod live_room_audio_publisher;
