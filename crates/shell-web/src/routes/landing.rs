use dioxus::prelude::*;

#[component]
pub fn Landing() -> Element {
    rsx! {
        div { class: "marketing-page",
            a { class: "marketing-skip", href: "#main", "Skip to content" }
            header { class: "marketing-nav",
                a { class: "marketing-brand", href: "/", aria_label: "AulaLite home",
                    img {
                        src: "/assets/brand/aulalite-mark.svg",
                        alt: "",
                        aria_hidden: "true",
                    }
                    span { "Aula", strong { "Lite" } }
                }
                nav { class: "marketing-nav__links", aria_label: "Public navigation",
                    a { href: "#platform", "Platform" }
                    a { href: "#live-class", "Live class" }
                    a { href: "#pricing", "Pricing" }
                }
                div { class: "marketing-nav__actions",
                    a { class: "marketing-link", href: "/login", "Sign in" }
                    a { class: "marketing-button marketing-button--small", href: "/signup", "Create your academy" }
                }
            }

            main { id: "main",
                section { class: "marketing-hero",
                    div { class: "marketing-hero__copy",
                        p { class: "marketing-eyebrow", "Live learning, beautifully operated" }
                        h1 { "Run your academy from the room where learning happens." }
                        p { class: "marketing-hero__lede",
                            "AulaLite brings live classes, courses, assignments, attendance, and academy operations into one calm workspace—built for tutors and growing learning teams."
                        }
                        div { class: "marketing-hero__actions",
                            a { class: "marketing-button", href: "/signup", "Create your academy" }
                            a { class: "marketing-button marketing-button--quiet", href: "#platform", "Explore the platform" }
                        }
                        ul { class: "marketing-proof", aria_label: "Product highlights",
                            li { "Live classroom built in" }
                            li { "50 seats from $49/month" }
                            li { "Your brand, your academy" }
                        }
                    }

                    div { class: "marketing-product", aria_label: "AulaLite live class preview",
                        div { class: "marketing-product__bar",
                            span { class: "marketing-product__brand", "AulaLite" }
                            span { class: "marketing-live-pill", span { aria_hidden: "true" } "Live · Algebra foundations" }
                            span { class: "marketing-product__time", "42:18" }
                        }
                        div { class: "marketing-product__body",
                            div { class: "marketing-stage",
                                div { class: "marketing-stage__teacher",
                                    span { class: "marketing-avatar marketing-avatar--large", "AM" }
                                    div {
                                        strong { "Aisha is teaching" }
                                        span { "Quadratic patterns" }
                                    }
                                }
                                div { class: "marketing-stage__lesson",
                                    span { class: "marketing-stage__kicker", "Today’s idea" }
                                    strong { "See the pattern before the formula." }
                                    div { class: "marketing-equation", "x² + 5x + 6 = (x + 2)(x + 3)" }
                                }
                                div { class: "marketing-stage__controls", aria_hidden: "true",
                                    span { "Mic" }
                                    span { "Camera" }
                                    span { "Share" }
                                    span { "Record" }
                                }
                            }
                            aside { class: "marketing-room-panel",
                                div { class: "marketing-room-panel__head",
                                    strong { "Room pulse" }
                                    span { "24 present" }
                                }
                                div { class: "marketing-health-row",
                                    span { class: "marketing-health-dot" }
                                    div { strong { "Everything is healthy" } span { "Stream, room and recording" } }
                                }
                                div { class: "marketing-chat",
                                    div { span { class: "marketing-avatar", "JL" } p { strong { "Jon" } "That factor trick makes sense now." } }
                                    div { span { class: "marketing-avatar marketing-avatar--gold", "SK" } p { strong { "Sara" } "Can we try one more?" } }
                                }
                                button { class: "marketing-handraise", r#type: "button", disabled: true, "2 hands raised" }
                            }
                        }
                    }
                }

                section { class: "marketing-trust", aria_label: "Who AulaLite is for",
                    p { "Designed for the teams who make learning personal" }
                    div {
                        span { "Independent tutors" }
                        span { "Coaching academies" }
                        span { "Language schools" }
                        span { "Training teams" }
                    }
                }

                section { class: "marketing-section", id: "platform",
                    div { class: "marketing-section__intro",
                        p { class: "marketing-eyebrow", "One connected academy" }
                        h2 { "Less admin around the class. More momentum inside it." }
                        p { "Every workflow shares the same students, schedule, content, and progress—so your team stops rebuilding context across disconnected tools." }
                    }
                    div { class: "marketing-feature-grid",
                        article { class: "marketing-feature marketing-feature--primary",
                            span { class: "marketing-feature__number", "01" }
                            h3 { "Teach live without leaving your LMS" }
                            p { "Go from schedule to classroom to recording in one flow, with chat, presence, hand raises, polls, screen share, and attendance already connected." }
                            a { href: "#live-class", "See the live-class workflow →" }
                        }
                        article { class: "marketing-feature",
                            span { class: "marketing-feature__number", "02" }
                            h3 { "Build courses that keep moving" }
                            p { "Organize lessons, files, quizzes, assignments, rubrics, discussions, prerequisites, and certificates around a clear learning path." }
                        }
                        article { class: "marketing-feature",
                            span { class: "marketing-feature__number", "03" }
                            h3 { "Know who needs attention" }
                            p { "See attendance, submissions, released grades, progress, and academy-level trends without stitching together exports." }
                        }
                        article { class: "marketing-feature",
                            span { class: "marketing-feature__number", "04" }
                            h3 { "Operate as one professional brand" }
                            p { "Invite staff, manage roles and seats, apply your visual identity, audit activity, and give parents a focused read-only view." }
                        }
                    }
                }

                section { class: "marketing-live-section", id: "live-class",
                    div { class: "marketing-live-section__copy",
                        p { class: "marketing-eyebrow", "The classroom is the headline" }
                        h2 { "Confident before class. In control during it. Useful after it." }
                        p { "AulaLite treats live teaching as a complete operating loop, not a video link pasted into a calendar." }
                        ol { class: "marketing-steps",
                            li { span { "1" } div { strong { "Prepare" } p { "Schedule a series, attach the lesson, and let learners see exactly what is next." } } }
                            li { span { "2" } div { strong { "Teach" } p { "Check devices, monitor room health, moderate participation, and record with clarity." } } }
                            li { span { "3" } div { strong { "Follow through" } p { "Publish the recording, reconcile attendance, assign practice, and review progress." } } }
                        }
                    }
                    div { class: "marketing-outcome-card",
                        p { "A calmer weekly rhythm" }
                        div { strong { "Monday" } span { "Plan the cohort" } }
                        div { strong { "Wednesday" } span { "Teach live" } }
                        div { strong { "Thursday" } span { "Grade and respond" } }
                        div { strong { "Friday" } span { "See progress at a glance" } }
                        blockquote { "“The class and everything around it finally feel like one product.”" }
                    }
                }

                section { class: "marketing-section marketing-pricing", id: "pricing",
                    div { class: "marketing-section__intro",
                        p { class: "marketing-eyebrow", "Simple academy pricing" }
                        h2 { "Start focused. Grow without changing systems." }
                        p { "One subscription covers your institution; teachers, learners, and parents sit inside the same workspace." }
                    }
                    div { class: "marketing-pricing-grid",
                        article { class: "marketing-price-card",
                            p { class: "marketing-price-card__name", "Starter" }
                            p { class: "marketing-price", span { "$49" } " / month" }
                            p { "For tutors and focused academies building a professional learning operation." }
                            ul {
                                li { "Up to 50 seats" }
                                li { "10,000 live-class minutes" }
                                li { "50 GB recording storage" }
                                li { "Courses, assignments, analytics, and branding" }
                            }
                            a { class: "marketing-button marketing-button--wide marketing-button--quiet", href: "/signup", "Start with Starter" }
                        }
                        article { class: "marketing-price-card marketing-price-card--featured",
                            span { class: "marketing-price-card__badge", "For growing academies" }
                            p { class: "marketing-price-card__name", "Pro" }
                            p { class: "marketing-price", span { "$149" } " / month" }
                            p { "For multi-teacher teams ready for more cohorts, live time, and recording capacity." }
                            ul {
                                li { "Up to 250 seats" }
                                li { "60,000 live-class minutes" }
                                li { "250 GB recording storage" }
                                li { "Full admin, integrations, SSO, and audit surfaces" }
                            }
                            a { class: "marketing-button marketing-button--wide", href: "/signup", "Choose Pro" }
                        }
                    }
                    p { class: "marketing-pricing__note", "Prices shown in USD. Usage safeguards help you avoid accidental overages." }
                }

                section { class: "marketing-cta",
                    p { class: "marketing-eyebrow", "Your next class can feel different" }
                    h2 { "Give your academy one place to teach, learn, and grow." }
                    p { "Create your workspace, invite your team, and shape AulaLite around the way you teach." }
                    div {
                        a { class: "marketing-button marketing-button--light", href: "/signup", "Create your academy" }
                        a { class: "marketing-link marketing-link--light", href: "/login", "Already use AulaLite? Sign in" }
                    }
                }
            }

            footer { class: "marketing-footer",
                div { class: "marketing-brand marketing-brand--footer",
                    img { src: "/assets/brand/aulalite-mark.svg", alt: "" }
                    span { "Aula", strong { "Lite" } }
                }
                p { "Live learning infrastructure for modern academies, by Elementors." }
                nav { aria_label: "Footer navigation",
                    a { href: "/login", "Sign in" }
                    a { href: "/signup", "Create account" }
                    a { href: "/privacy", "Privacy" }
                    a { href: "/terms", "Terms" }
                    a { href: "mailto:hello@elementors.guru", "Contact" }
                }
                small { "© 2026 Elementors. All rights reserved." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_renders_acquisition_and_pricing_paths() {
        let mut vdom = VirtualDom::new(Landing);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Run your academy"), "hero missing: {html}");
        assert!(html.contains("Create your academy"), "CTA missing: {html}");
        assert!(html.contains("$49"), "starter price missing: {html}");
        assert!(html.contains("$149"), "pro price missing: {html}");
        assert!(
            html.contains("href=\"/login\""),
            "login path missing: {html}"
        );
        assert!(
            html.contains("href=\"/signup\""),
            "signup path missing: {html}"
        );
    }
}
