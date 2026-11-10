// crates/features-courses/src/course_create.rs
use crate::error_messages::humanize_error;
use design_system::{
    Button, ButtonVariant, Card, FormError, Input, PageHeader, PageHeaderVariant, Select,
    SelectOption, Spinner,
};
use dioxus::prelude::*;

/// Select value meaning "create a new subject with the typed name".
const NEW_SUBJECT: &str = "__new__";

/// Everything the create form collects. The route turns it into API calls:
/// it creates `new_subject` first (when set) and sends `status: published`
/// when `publish` is true.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CourseCreateInput {
    pub title: String,
    pub description: String,
    /// An existing subject of the organization.
    pub subject_id: Option<String>,
    /// A subject to create first, when "New subject…" was chosen.
    pub new_subject: Option<String>,
    /// Organization admins only: an active teacher to assign.
    pub teacher_user_id: Option<String>,
    /// "Publish course" (true) or "Save as draft" (false).
    pub publish: bool,
}

#[derive(Props, Clone, PartialEq)]
pub struct CourseCreateProps {
    pub on_created: EventHandler<String>,
    pub create_fn: EventHandler<(CourseCreateInput, EventHandler<Result<String, String>>)>,
    /// (id, name) of the organization's subjects.
    #[props(default)]
    pub subjects: Vec<(String, String)>,
    /// (user id, label) of the organization's active teachers.
    #[props(default)]
    pub teachers: Vec<(String, String)>,
    /// Only organization admins assign teachers.
    #[props(default)]
    pub show_teacher_picker: bool,
}

#[component]
pub fn CourseCreate(props: CourseCreateProps) -> Element {
    let mut title = use_signal(String::new);
    let mut description = use_signal(String::new);
    let mut subject_choice = use_signal(String::new);
    let mut new_subject = use_signal(String::new);
    let mut teacher_choice = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut submitting = use_signal(|| false);
    let on_created = props.on_created;
    let create_fn = props.create_fn;

    let mut do_submit = move |publish: bool| {
        let t = title.read().clone();
        if t.trim().is_empty() {
            error.set(Some("Title is required".into()));
            return;
        }
        let choice = subject_choice.read().clone();
        let (subject_id, new_subject_name) = if choice == NEW_SUBJECT {
            let name = new_subject.read().trim().to_string();
            if name.is_empty() {
                error.set(Some("Enter the new subject's name".into()));
                return;
            }
            (None, Some(name))
        } else if choice.is_empty() {
            (None, None)
        } else {
            (Some(choice), None)
        };
        let teacher = teacher_choice.read().clone();
        let input = CourseCreateInput {
            title: t,
            description: description.read().clone(),
            subject_id,
            new_subject: new_subject_name,
            teacher_user_id: (!teacher.is_empty()).then_some(teacher),
            publish,
        };
        submitting.set(true);
        error.set(None);
        let oc = on_created;
        let mut error = error;
        let mut submitting = submitting;
        let inner: EventHandler<Result<String, String>> =
            EventHandler::new(move |res: Result<String, String>| match res {
                Ok(slug) => {
                    submitting.set(false);
                    oc.call(slug);
                }
                Err(msg) => {
                    submitting.set(false);
                    error.set(Some(humanize_error(&msg).to_string()));
                }
            });
        create_fn.call((input, inner));
    };
    let mut submit_form = do_submit;
    let mut submit_draft = do_submit;

    let mut subject_options = vec![SelectOption {
        value: String::new(),
        label: "No subject".to_string(),
    }];
    subject_options.extend(props.subjects.iter().map(|(id, name)| SelectOption {
        value: id.clone(),
        label: name.clone(),
    }));
    subject_options.push(SelectOption {
        value: NEW_SUBJECT.to_string(),
        label: "New subject…".to_string(),
    });
    let mut teacher_options = vec![SelectOption {
        value: String::new(),
        label: "Assign later".to_string(),
    }];
    teacher_options.extend(props.teachers.iter().map(|(id, label)| SelectOption {
        value: id.clone(),
        label: label.clone(),
    }));
    let creating_subject = *subject_choice.read() == NEW_SUBJECT;

    rsx! {
        div { class: "course-create-page motion-page",
            Card {
                PageHeader {
                    kicker: "Catalog".to_string(),
                    title: "New Course".to_string(),
                    variant: PageHeaderVariant::Hero,
                }
                // Enter in a field saves a draft; publishing is always explicit.
                form { onsubmit: move |e| { e.prevent_default(); submit_form(false); },
                    div { class: "field",
                        label { "Title" }
                        Input {
                            value: title.read().clone(),
                            placeholder: "e.g. Intro to Calculus".to_string(),
                            input_type: "text".to_string(),
                            disabled: *submitting.read(),
                            on_input: move |v| title.set(v),
                        }
                    }
                    div { class: "field",
                        label { "Description" }
                        Input {
                            value: description.read().clone(),
                            placeholder: "What's the course about?".to_string(),
                            input_type: "text".to_string(),
                            disabled: *submitting.read(),
                            on_input: move |v| description.set(v),
                        }
                    }
                    div { class: "field",
                        label { r#for: "course-subject", "Subject" }
                        Select {
                            id: "course-subject".to_string(),
                            value: subject_choice.read().clone(),
                            options: subject_options,
                            disabled: *submitting.read(),
                            on_change: move |v: String| subject_choice.set(v),
                        }
                    }
                    if creating_subject {
                        div { class: "field",
                            label { "New subject name" }
                            Input {
                                value: new_subject.read().clone(),
                                placeholder: "e.g. Physics".to_string(),
                                input_type: "text".to_string(),
                                disabled: *submitting.read(),
                                on_input: move |v| new_subject.set(v),
                            }
                        }
                    }
                    if props.show_teacher_picker {
                        div { class: "field",
                            label { r#for: "course-teacher", "Assign a teacher" }
                            Select {
                                id: "course-teacher".to_string(),
                                value: teacher_choice.read().clone(),
                                options: teacher_options,
                                disabled: *submitting.read(),
                                on_change: move |v: String| teacher_choice.set(v),
                            }
                        }
                    }
                    FormError { message: error.read().clone() }
                    div { class: "actions",
                        if *submitting.read() {
                            Spinner {}
                        } else {
                            Button {
                                label: "Save as draft".to_string(),
                                variant: ButtonVariant::Secondary,
                                button_type: "button".to_string(),
                                on_click: move |_| submit_draft(false),
                            }
                            Button {
                                label: "Publish course".to_string(),
                                variant: ButtonVariant::Primary,
                                button_type: "button".to_string(),
                                on_click: move |_| do_submit(true),
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_form(show_teacher_picker: bool) -> String {
        #[derive(Props, Clone, PartialEq)]
        struct HarnessProps {
            show_teacher_picker: bool,
        }
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            rsx! {
                CourseCreate {
                    on_created: |_| {},
                    create_fn: |_| {},
                    subjects: vec![("subject-1".to_string(), "Physics".to_string())],
                    teachers: vec![("teacher-1".to_string(), "Tara Teacher".to_string())],
                    show_teacher_picker: props.show_teacher_picker,
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(
            Harness,
            HarnessProps {
                show_teacher_picker,
            },
        );
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    #[test]
    fn course_create_shows_subject_and_both_actions() {
        let html = render_form(true);
        assert!(html.contains("Subject"), "{html}");
        assert!(html.contains("Physics"), "{html}");
        assert!(html.contains("New subject"), "{html}");
        assert!(html.contains("Save as draft"), "{html}");
        assert!(html.contains("Publish course"), "{html}");
        assert!(html.contains("Assign a teacher"), "{html}");
        assert!(html.contains("Tara Teacher"), "{html}");
    }

    #[test]
    fn teacher_picker_is_only_for_organization_admins() {
        let html = render_form(false);
        assert!(!html.contains("Assign a teacher"), "{html}");
        assert!(html.contains("Save as draft"), "{html}");
    }
}
