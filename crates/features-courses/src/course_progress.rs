//! Student-facing course progress surfaces (learning-suite Cycle 2): the
//! progress-aware course outline (kinetics `CourseOutline`), the course
//! progress card, and the dashboard "resume learning" strip.

use crate::api::{CourseProgressDto, ModuleWithLessonsDto, MyCourseProgressDto};
use design_system::kinetics_ui::{
    CourseLesson, CourseModule, CourseOutline, CourseProgressCard, LessonState, ResumeLearning,
};
use dioxus::prelude::*;

/// Map the course outline + the caller's completions onto the kinetics
/// outline vocabulary. The first incomplete lesson (in module order) becomes
/// `Current`; completed lessons are `Completed`; the rest stay `Available`
/// (no prerequisite gating yet, so `Locked` is unused).
pub fn to_outline_modules(
    modules: &[ModuleWithLessonsDto],
    completed_lesson_ids: &[String],
) -> Vec<CourseModule> {
    let mut current_marked = false;
    modules
        .iter()
        .map(|m| CourseModule {
            id: m.id.clone(),
            title: m.title.clone(),
            lessons: m
                .lessons
                .iter()
                .map(|l| {
                    let state = if completed_lesson_ids.contains(&l.id) {
                        LessonState::Completed
                    } else if !current_marked {
                        current_marked = true;
                        LessonState::Current
                    } else {
                        LessonState::Available
                    };
                    CourseLesson {
                        id: l.id.clone(),
                        title: l.title.clone(),
                        duration: lesson_type_label(&l.r#type).to_string(),
                        state,
                    }
                })
                .collect(),
        })
        .collect()
}

fn lesson_type_label(lesson_type: &str) -> &'static str {
    match lesson_type {
        "rich_text" => "Reading",
        "video" => "Video",
        "live_session" => "Live session",
        "file_bundle" => "Materials",
        _ => "Lesson",
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct StudentCourseOutlineProps {
    pub modules: Vec<ModuleWithLessonsDto>,
    pub progress: CourseProgressDto,
    pub on_select: EventHandler<String>,
}

/// Progress-aware outline for enrolled students: a course progress card on
/// top of the kinetics outline tree. Selecting a lesson bubbles its id up.
#[component]
pub fn StudentCourseOutline(props: StudentCourseOutlineProps) -> Element {
    let outline = to_outline_modules(&props.modules, &props.progress.completed_lesson_ids);
    rsx! {
        div { class: "student-outline",
            CourseProgressCard {
                title: "Your progress".to_string(),
                completed: props.progress.completed.max(0) as usize,
                total: props.progress.total.max(0) as usize,
            }
            CourseOutline {
                label: "Course outline".to_string(),
                modules: outline,
                on_select: props.on_select,
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct ResumeLearningStripProps {
    pub progress: Vec<MyCourseProgressDto>,
    /// Called with `(course_slug, lesson_id)` when the learner hits resume.
    pub on_resume: EventHandler<(String, String)>,
}

/// Dashboard strip: "pick up where you left off" for the most recently
/// active course that still has an incomplete lesson. Renders nothing when
/// there is nothing to resume (all done, or no enrollments).
#[component]
pub fn ResumeLearningStrip(props: ResumeLearningStripProps) -> Element {
    // `/v1/me/progress` is ordered by recent activity; pick the first course
    // with a resume point.
    let target = props
        .progress
        .iter()
        .find(|p| p.resume_lesson_id.is_some() && p.total > 0)
        .cloned();
    let Some(course) = target else {
        return rsx! {};
    };
    let lesson_title = course.resume_lesson_title.clone().unwrap_or_default();
    let lesson_id = course.resume_lesson_id.clone().unwrap_or_default();
    let slug = course.slug.clone();
    let fraction = if course.total > 0 {
        course.completed as f32 / course.total as f32
    } else {
        0.0
    };
    rsx! {
        div { class: "resume-learning-strip",
            ResumeLearning {
                course: course.title.clone(),
                lesson: lesson_title,
                progress: fraction,
                on_resume: move |_| props.on_resume.call((slug.clone(), lesson_id.clone())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::LessonSummaryDto;

    fn lesson(id: &str, title: &str) -> LessonSummaryDto {
        LessonSummaryDto {
            id: id.into(),
            course_id: "c".into(),
            module_id: "m".into(),
            r#type: "rich_text".into(),
            title: title.into(),
            body_md: None,
            video_asset_id: None,
            live_session_id: None,
            sort_order: 0,
        }
    }

    fn module(id: &str, lessons: Vec<LessonSummaryDto>) -> ModuleWithLessonsDto {
        ModuleWithLessonsDto {
            id: id.into(),
            course_id: "c".into(),
            title: format!("Module {id}"),
            sort_order: 0,
            lessons,
        }
    }

    #[test]
    fn outline_marks_completed_then_first_incomplete_as_current() {
        let modules = vec![
            module("m1", vec![lesson("l1", "One"), lesson("l2", "Two")]),
            module("m2", vec![lesson("l3", "Three")]),
        ];
        let completed = vec!["l1".to_string()];

        let outline = to_outline_modules(&modules, &completed);

        assert_eq!(outline[0].lessons[0].state, LessonState::Completed);
        assert_eq!(outline[0].lessons[1].state, LessonState::Current);
        assert_eq!(outline[1].lessons[0].state, LessonState::Available);
    }

    #[test]
    fn outline_with_no_completions_marks_first_lesson_current() {
        let modules = vec![module("m1", vec![lesson("l1", "One"), lesson("l2", "Two")])];
        let outline = to_outline_modules(&modules, &[]);
        assert_eq!(outline[0].lessons[0].state, LessonState::Current);
        assert_eq!(outline[0].lessons[1].state, LessonState::Available);
    }

    #[test]
    fn resume_strip_picks_first_course_with_a_resume_point() {
        fn app() -> Element {
            rsx! {
                ResumeLearningStrip {
                    progress: vec![
                        MyCourseProgressDto {
                            course_id: "c1".into(),
                            slug: "done".into(),
                            title: "Finished course".into(),
                            completed: 3,
                            total: 3,
                            last_activity_at: None,
                            resume_lesson_id: None,
                            resume_lesson_title: None,
                        },
                        MyCourseProgressDto {
                            course_id: "c2".into(),
                            slug: "algebra".into(),
                            title: "Algebra".into(),
                            completed: 1,
                            total: 4,
                            last_activity_at: None,
                            resume_lesson_id: Some("l2".into()),
                            resume_lesson_title: Some("Linear equations".into()),
                        },
                    ],
                    on_resume: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Algebra"), "{html}");
        assert!(html.contains("Linear equations"));
        assert!(!html.contains("Finished course"));
    }

    #[test]
    fn resume_strip_renders_nothing_when_all_complete() {
        fn app() -> Element {
            rsx! {
                ResumeLearningStrip {
                    progress: vec![MyCourseProgressDto {
                        course_id: "c1".into(),
                        slug: "done".into(),
                        title: "Finished".into(),
                        completed: 2,
                        total: 2,
                        last_activity_at: None,
                        resume_lesson_id: None,
                        resume_lesson_title: None,
                    }],
                    on_resume: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(!html.contains("Finished"), "{html}");
    }
}
