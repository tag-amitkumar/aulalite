use dioxus::prelude::*;

// Decorative marketing artwork is inlined as `data:` SVG documents so the public
// landing page issues no third-party image request: visitor IPs never reach an
// external host, the page has no availability dependency on one, and the art is
// byte-identical on every load.
//
// The palette mirrors the `--marketing-*` custom properties declared on
// `.marketing-page` in `components.css` — ink `#0c1713`, green `#173d32` and
// `#245f4d`, cream `#f1eee5`, paper `#faf8f1`, accent `#d8ff78` / `#bde852`,
// coral `#ff9f76`, gold-on-dark `#e3c182` (the `--marketing-gold` token itself is
// `#8f6322`, a light-surface ink that would vanish on these dark grounds). The
// values are repeated literally rather than referenced because an `<img>`
// pointing at a `data:` URL renders an isolated document that cannot read the
// host page's custom properties. The marketing surface is theme-locked (nothing
// under `.marketing-page` reacts to `[data-ui-theme]`), so one palette is correct
// in both app themes; every frame these sit in is a dark green surface in light
// and dark alike.
//
// `#` is percent-encoded as `%23` (it would otherwise start a URL fragment) and
// `<` / `>` as `%3c` / `%3e`; no other character needs escaping here.

/// Hero headline inset. Banded left-to-right so the wide pill crop stays legible.
const HERO_INLINE_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 360 180'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='0' x2='1' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='360' height='180' fill='url(%23a)'/%3e%3ccircle cx='92' cy='96' r='78' fill='%23d8ff78' opacity='0.24'/%3e%3ccircle cx='236' cy='54' r='58' fill='%23ff9f76' opacity='0.26'/%3e%3cpath d='M 0 134 Q 90 76 180 118 T 360 92' fill='none' stroke='%23f1eee5' stroke-opacity='0.38' stroke-width='8'/%3e%3c/svg%3e";

/// Hero stage: concentric rings over a lime bloom, read as a room in focus.
const HERO_STAGE_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1600 1200'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='0' x2='0.65' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3cradialGradient id='b' cx='0.72' cy='0.22' r='0.66'%3e%3cstop offset='0' stop-color='%23d8ff78' stop-opacity='0.5'/%3e%3cstop offset='1' stop-color='%23d8ff78' stop-opacity='0'/%3e%3c/radialGradient%3e%3c/defs%3e%3crect width='1600' height='1200' fill='url(%23a)'/%3e%3crect width='1600' height='1200' fill='url(%23b)'/%3e%3ccircle cx='412' cy='906' r='318' fill='%23ff9f76' opacity='0.18'/%3e%3cg fill='none' stroke='%23f1eee5' stroke-opacity='0.22' stroke-width='6'%3e%3ccircle cx='812' cy='548' r='306'/%3e%3ccircle cx='812' cy='548' r='198'/%3e%3cpath d='M 132 1036 L 1468 1036'/%3e%3cpath d='M 132 286 L 706 286'/%3e%3c/g%3e%3crect x='692' y='428' width='240' height='240' rx='40' fill='%23d8ff78' opacity='0.3'/%3e%3c/svg%3e";

/// Course context: three stacked lesson cards, the last one carrying the accent.
const FEATURE_CONTEXT_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1200 800'%3e%3cdefs%3e%3clinearGradient id='a' x1='0.1' y1='0' x2='0.9' y2='1'%3e%3cstop offset='0' stop-color='%23173d32'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1200' height='800' fill='url(%23a)'/%3e%3ccircle cx='1014' cy='176' r='210' fill='%23bde852' opacity='0.2'/%3e%3crect x='168' y='250' width='620' height='120' rx='26' fill='%23f1eee5' opacity='0.14'/%3e%3crect x='208' y='400' width='620' height='120' rx='26' fill='%23f1eee5' opacity='0.2'/%3e%3crect x='248' y='550' width='620' height='120' rx='26' fill='%23d8ff78' opacity='0.34'/%3e%3cpath d='M 168 180 L 560 180' stroke='%23ff9f76' stroke-width='10' stroke-linecap='round'/%3e%3c/svg%3e";

/// Journey / Prepare: three schedule columns of unequal length.
const JOURNEY_PREPARE_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1000 1200'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='0' x2='0.4' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1000' height='1200' fill='url(%23a)'/%3e%3cg fill='%23f1eee5'%3e%3crect x='140' y='300' width='160' height='620' rx='80' opacity='0.16'/%3e%3crect x='420' y='180' width='160' height='740' rx='80' opacity='0.24'/%3e%3crect x='700' y='420' width='160' height='500' rx='80' opacity='0.12'/%3e%3c/g%3e%3ccircle cx='500' cy='1020' r='72' fill='%23d8ff78' opacity='0.55'/%3e%3c/svg%3e";

/// Journey / Teach: broadcast rings expanding from a single warm source.
const JOURNEY_TEACH_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1000 1200'%3e%3cdefs%3e%3clinearGradient id='a' x1='0.2' y1='0' x2='1' y2='1'%3e%3cstop offset='0' stop-color='%23173d32'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1000' height='1200' fill='url(%23a)'/%3e%3cg fill='none' stroke='%23d8ff78' stroke-opacity='0.42'%3e%3ccircle cx='500' cy='980' r='170' stroke-width='14'/%3e%3ccircle cx='500' cy='980' r='320' stroke-width='10'/%3e%3ccircle cx='500' cy='980' r='470' stroke-width='6'/%3e%3c/g%3e%3ccircle cx='500' cy='980' r='64' fill='%23ff9f76' opacity='0.8'/%3e%3c/svg%3e";

/// Journey / Respond: diagonal bands resolved by a single accent check stroke.
const JOURNEY_RESPOND_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1000 1200'%3e%3cdefs%3e%3clinearGradient id='a' x1='1' y1='0' x2='0' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1000' height='1200' fill='url(%23a)'/%3e%3cg stroke='%23f1eee5' stroke-opacity='0.18' stroke-width='58' stroke-linecap='round'%3e%3cpath d='M -60 460 L 420 -20'/%3e%3cpath d='M -60 760 L 720 -20'/%3e%3cpath d='M 140 1240 L 1060 320'/%3e%3c/g%3e%3cpath d='M 360 760 L 470 870 L 700 640' fill='none' stroke='%23d8ff78' stroke-opacity='0.85' stroke-width='42' stroke-linecap='round' stroke-linejoin='round'/%3e%3c/svg%3e";

/// Journey / Grow: rising columns under an accent trend line.
const JOURNEY_GROW_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1000 1200'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='1' x2='0.8' y2='0'%3e%3cstop offset='0' stop-color='%230c1713'/%3e%3cstop offset='1' stop-color='%23245f4d'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1000' height='1200' fill='url(%23a)'/%3e%3cg fill='%23f1eee5' opacity='0.2'%3e%3crect x='130' y='840' width='150' height='250' rx='36'/%3e%3crect x='340' y='680' width='150' height='410' rx='36'/%3e%3crect x='550' y='500' width='150' height='590' rx='36'/%3e%3crect x='760' y='300' width='150' height='790' rx='36'/%3e%3c/g%3e%3cpath d='M 150 880 Q 480 700 850 340' fill='none' stroke='%23d8ff78' stroke-opacity='0.9' stroke-width='20' stroke-linecap='round'/%3e%3ccircle cx='850' cy='340' r='58' fill='%23ff9f76' opacity='0.85'/%3e%3c/svg%3e";

/// Before the room opens: a calm horizon with one waiting marker off to the side.
const STACK_BEFORE_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1400 1000'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='0' x2='0.5' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3cradialGradient id='b' cx='0.28' cy='0.3' r='0.6'%3e%3cstop offset='0' stop-color='%23e3c182' stop-opacity='0.4'/%3e%3cstop offset='1' stop-color='%23e3c182' stop-opacity='0'/%3e%3c/radialGradient%3e%3c/defs%3e%3crect width='1400' height='1000' fill='url(%23a)'/%3e%3crect width='1400' height='1000' fill='url(%23b)'/%3e%3cg fill='none' stroke='%23f1eee5' stroke-opacity='0.24' stroke-width='7'%3e%3cellipse cx='700' cy='620' rx='520' ry='190'/%3e%3cellipse cx='700' cy='620' rx='300' ry='110'/%3e%3c/g%3e%3ccircle cx='700' cy='620' r='96' fill='%23f1eee5' opacity='0.16'/%3e%3ccircle cx='1220' cy='620' r='46' fill='%23d8ff78' opacity='0.75'/%3e%3c/svg%3e";

/// After the room closes: three offset waveforms, the recording left behind.
const STACK_AFTER_ART: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1400 1000'%3e%3cdefs%3e%3clinearGradient id='a' x1='1' y1='0' x2='0.2' y2='1'%3e%3cstop offset='0' stop-color='%23173d32'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='1400' height='1000' fill='url(%23a)'/%3e%3ccircle cx='230' cy='210' r='230' fill='%23ff9f76' opacity='0.22'/%3e%3cg fill='none' stroke-linecap='round' stroke-width='12'%3e%3cpath d='M 120 520 Q 400 300 700 520 T 1280 520' stroke='%23f1eee5' stroke-opacity='0.28'/%3e%3cpath d='M 120 640 Q 400 420 700 640 T 1280 640' stroke='%23d8ff78' stroke-opacity='0.6'/%3e%3cpath d='M 120 760 Q 400 540 700 760 T 1280 760' stroke='%23f1eee5' stroke-opacity='0.16'/%3e%3c/g%3e%3c/svg%3e";

/// Story medallion one — deep green with a lime crest.
const STORY_PORTRAIT_ONE: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 240'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='0' x2='1' y2='1'%3e%3cstop offset='0' stop-color='%23245f4d'/%3e%3cstop offset='1' stop-color='%23173d32'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='240' height='240' fill='url(%23a)'/%3e%3ccircle cx='120' cy='96' r='52' fill='%23d8ff78' opacity='0.42'/%3e%3cpath d='M 34 240 Q 120 140 206 240 Z' fill='%23f1eee5' opacity='0.24'/%3e%3c/svg%3e";

/// Story medallion two — darker ground with a coral crest.
const STORY_PORTRAIT_TWO: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 240'%3e%3cdefs%3e%3clinearGradient id='a' x1='1' y1='0' x2='0' y2='1'%3e%3cstop offset='0' stop-color='%23173d32'/%3e%3cstop offset='1' stop-color='%230c1713'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='240' height='240' fill='url(%23a)'/%3e%3ccircle cx='120' cy='104' r='56' fill='%23faf8f1' opacity='0.28'/%3e%3cpath d='M 22 240 Q 120 132 218 240 Z' fill='%23ff9f76' opacity='0.5'/%3e%3c/svg%3e";

/// Story medallion three — inverted ground with a gold crest.
const STORY_PORTRAIT_THREE: &str = "data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 240'%3e%3cdefs%3e%3clinearGradient id='a' x1='0' y1='1' x2='1' y2='0'%3e%3cstop offset='0' stop-color='%230c1713'/%3e%3cstop offset='1' stop-color='%23245f4d'/%3e%3c/linearGradient%3e%3c/defs%3e%3crect width='240' height='240' fill='url(%23a)'/%3e%3ccircle cx='120' cy='100' r='54' fill='%23e3c182' opacity='0.42'/%3e%3cpath d='M 28 240 Q 120 136 212 240 Z' fill='%23f1eee5' opacity='0.2'/%3e%3c/svg%3e";

#[component]
pub fn Landing() -> Element {
    let mut active_panel = use_signal(|| 0usize);
    let mut active_story = use_signal(|| 0usize);

    rsx! {
        div { class: "marketing-page",
            a { class: "marketing-skip", href: "#marketing-main", "Skip to content" }

            header { class: "marketing-nav-wrap",
                div { class: "marketing-nav",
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
                        a { class: "marketing-button marketing-button--small", href: "/signup", "Start your academy" }
                    }
                }
            }

            main { id: "marketing-main", class: "marketing-main", tabindex: "-1",
                section { class: "marketing-hero", aria_label: "AulaLite introduction",
                    div { class: "marketing-hero__glow marketing-hero__glow--one", aria_hidden: "true" }
                    div { class: "marketing-hero__glow marketing-hero__glow--two", aria_hidden: "true" }

                    div { class: "marketing-hero__copy",
                        h1 { class: "marketing-hero__headline max-w-6xl",
                            "Live learning, "
                            span { class: "marketing-hero__inline-image", aria_hidden: "true",
                                img {
                                    src: HERO_INLINE_ART,
                                    alt: "",
                                    width: "360",
                                    height: "180",
                                    loading: "eager",
                                }
                            }
                            " all in one rhythm."
                        }
                        p { class: "marketing-hero__lede",
                            "Run your academy from one composed workspace for live classes, courses, assignments, attendance, and the people behind every lesson."
                        }
                        div { class: "marketing-hero__actions",
                            a { class: "marketing-button marketing-button--accent", href: "/signup",
                                span { "Create your academy" }
                                span { class: "marketing-button__line", aria_hidden: "true" }
                            }
                            a { class: "marketing-button marketing-button--ghost", href: "#platform", "Explore the platform" }
                        }
                    }

                    figure { class: "marketing-hero__visual", "data-motion-image": "true",
                        div { class: "marketing-hero__image-frame",
                            img {
                                src: HERO_STAGE_ART,
                                alt: "",
                                width: "1600",
                                height: "1200",
                                loading: "eager",
                                "fetchpriority": "high",
                            }
                        }
                        figcaption { class: "marketing-hero__caption",
                            span { class: "marketing-live-dot", aria_hidden: "true" }
                            div {
                                strong { "Algebra foundations" }
                                span { "Live room is ready" }
                            }
                            span { class: "marketing-hero__caption-time", "09:30" }
                        }
                        div { class: "marketing-hero__note",
                            span { "Room health" }
                            strong { "Clear, steady, recording" }
                        }
                    }
                }

                section { class: "marketing-trust", aria_label: "Teams that AulaLite supports",
                    p { "Built around the human scale of teaching" }
                    div {
                        span { "Independent tutors" }
                        span { "Coaching academies" }
                        span { "Language schools" }
                        span { "Training teams" }
                    }
                }

                section { class: "marketing-section marketing-platform", id: "platform",
                    div { class: "marketing-section__intro marketing-section__intro--wide",
                        h2 { "One academy. No hand-offs." }
                        p { "The class, the course, and the follow-through share the same context. Your team spends less time rebuilding it and more time moving learners forward." }
                    }

                    div { class: "marketing-feature-grid",
                        a { class: "marketing-feature marketing-feature--primary", href: "#live-class",
                            div { class: "marketing-feature__copy",
                                p { class: "marketing-feature__signal", "Live class, built in" }
                                h3 { "The room is the operating system." }
                                p { "Schedule, teach, moderate, record, and reconcile attendance without sending learners through another tab." }
                                span { class: "marketing-text-link", "See the teaching loop" }
                            }
                            div { class: "marketing-room-mini", aria_hidden: "true",
                                div { class: "marketing-room-mini__top",
                                    span { "AulaLite" }
                                    span { "Live now" }
                                }
                                div { class: "marketing-room-mini__stage",
                                    p { "See the pattern before the formula." }
                                    strong { "x² + 5x + 6" }
                                }
                                div { class: "marketing-room-mini__people",
                                    span { "AM" }
                                    span { "JL" }
                                    span { "SK" }
                                    small { "24 present" }
                                }
                            }
                        }

                        article { class: "marketing-feature marketing-feature--image", "data-motion-image": "true",
                            img {
                                src: FEATURE_CONTEXT_ART,
                                alt: "",
                                width: "1200",
                                height: "800",
                                loading: "lazy",
                            }
                            div { class: "marketing-feature__overlay" }
                            div { class: "marketing-feature__copy",
                                p { class: "marketing-feature__signal", "Courses keep their context" }
                                h3 { "Every lesson knows what comes next." }
                            }
                        }

                        article { class: "marketing-feature marketing-feature--accent",
                            div { class: "marketing-feature__copy",
                                p { class: "marketing-feature__signal", "Progress you can act on" }
                                h3 { "Notice the learner before the number." }
                                p { "Attendance, submissions, feedback, and progress become one readable story." }
                            }
                            div { class: "marketing-progress-orbit", aria_hidden: "true",
                                span { class: "marketing-progress-orbit__ring" }
                                span { class: "marketing-progress-orbit__value", "82%" }
                                span { class: "marketing-progress-orbit__note", "On track" }
                            }
                        }
                    }
                }

                section { class: "marketing-section marketing-journey", aria_label: "AulaLite workflow",
                    div { class: "marketing-section__intro",
                        h2 { "From first invite to Friday follow-through." }
                        p { "A connected week has fewer loose ends. Move through the full teaching rhythm without losing the thread." }
                    }

                    div { class: "marketing-accordion", "data-accordion": "true",
                        article {
                            class: if *active_panel.read() == 0 { "marketing-accordion__panel is-active" } else { "marketing-accordion__panel" },
                            "data-accordion-panel": "true",
                            img {
                                src: JOURNEY_PREPARE_ART,
                                alt: "",
                                width: "1000",
                                height: "1200",
                                loading: "lazy",
                            }
                            div { class: "marketing-accordion__wash" }
                            button {
                                class: "marketing-accordion__trigger",
                                r#type: "button",
                                aria_expanded: if *active_panel.read() == 0 { "true" } else { "false" },
                                aria_controls: "marketing-accordion-prepare",
                                onclick: move |_| active_panel.set(0),
                                "Prepare"
                            }
                            div {
                                id: "marketing-accordion-prepare",
                                class: "marketing-accordion__content",
                                role: "region",
                                aria_hidden: if *active_panel.read() == 0 { "false" } else { "true" },
                                h3 { "Start with a room that already knows the lesson." }
                                p { "Schedule the cohort, attach the material, and let learners see what is next." }
                            }
                        }
                        article {
                            class: if *active_panel.read() == 1 { "marketing-accordion__panel is-active" } else { "marketing-accordion__panel" },
                            "data-accordion-panel": "true",
                            img {
                                src: JOURNEY_TEACH_ART,
                                alt: "",
                                width: "1000",
                                height: "1200",
                                loading: "lazy",
                            }
                            div { class: "marketing-accordion__wash" }
                            button {
                                class: "marketing-accordion__trigger",
                                r#type: "button",
                                aria_expanded: if *active_panel.read() == 1 { "true" } else { "false" },
                                aria_controls: "marketing-accordion-teach",
                                onclick: move |_| active_panel.set(1),
                                "Teach"
                            }
                            div {
                                id: "marketing-accordion-teach",
                                class: "marketing-accordion__content",
                                role: "region",
                                aria_hidden: if *active_panel.read() == 1 { "false" } else { "true" },
                                h3 { "Stay present while the platform handles the pulse." }
                                p { "Monitor room health, participation, chat, polls, and recording in one composed view." }
                            }
                        }
                        article {
                            class: if *active_panel.read() == 2 { "marketing-accordion__panel is-active" } else { "marketing-accordion__panel" },
                            "data-accordion-panel": "true",
                            img {
                                src: JOURNEY_RESPOND_ART,
                                alt: "",
                                width: "1000",
                                height: "1200",
                                loading: "lazy",
                            }
                            div { class: "marketing-accordion__wash" }
                            button {
                                class: "marketing-accordion__trigger",
                                r#type: "button",
                                aria_expanded: if *active_panel.read() == 2 { "true" } else { "false" },
                                aria_controls: "marketing-accordion-respond",
                                onclick: move |_| active_panel.set(2),
                                "Respond"
                            }
                            div {
                                id: "marketing-accordion-respond",
                                class: "marketing-accordion__content",
                                role: "region",
                                aria_hidden: if *active_panel.read() == 2 { "false" } else { "true" },
                                h3 { "Turn the class into the next useful action." }
                                p { "Publish the recording, assign practice, grade with context, and respond while it is fresh." }
                            }
                        }
                        article {
                            class: if *active_panel.read() == 3 { "marketing-accordion__panel is-active" } else { "marketing-accordion__panel" },
                            "data-accordion-panel": "true",
                            img {
                                src: JOURNEY_GROW_ART,
                                alt: "",
                                width: "1000",
                                height: "1200",
                                loading: "lazy",
                            }
                            div { class: "marketing-accordion__wash" }
                            button {
                                class: "marketing-accordion__trigger",
                                r#type: "button",
                                aria_expanded: if *active_panel.read() == 3 { "true" } else { "false" },
                                aria_controls: "marketing-accordion-grow",
                                onclick: move |_| active_panel.set(3),
                                "Grow"
                            }
                            div {
                                id: "marketing-accordion-grow",
                                class: "marketing-accordion__content",
                                role: "region",
                                aria_hidden: if *active_panel.read() == 3 { "false" } else { "true" },
                                h3 { "See where care creates momentum." }
                                p { "Read academy trends, strengthen cohorts, and expand without changing systems." }
                            }
                        }
                    }
                }

                section { class: "marketing-live-section", id: "live-class",
                    div { class: "marketing-live-section__intro",
                        h2 { "A better class leaves a useful trail." }
                        p { "AulaLite treats live teaching as a complete loop. Each moment arrives with context and leaves the next person ready." }
                    }

                    div { class: "marketing-stack", "data-card-stack": "true",
                        article { class: "marketing-stack-card marketing-stack-card--prepare",
                            div { class: "marketing-stack-card__copy",
                                p { "Before the room opens" }
                                h3 { "The plan is already in the room." }
                                span { "Series scheduling, lesson context, invitations, and device checks arrive together." }
                            }
                            figure { class: "marketing-stack-card__visual", "data-motion-image": "true",
                                img {
                                    src: STACK_BEFORE_ART,
                                    alt: "",
                                    width: "1400",
                                    height: "1000",
                                    loading: "lazy",
                                }
                                figcaption { "Next class · Wednesday, 6:00 PM" }
                            }
                        }
                        article { class: "marketing-stack-card marketing-stack-card--live",
                            div { class: "marketing-stack-card__copy",
                                p { "While everyone is together" }
                                h3 { "Control without leaving the teaching moment." }
                                span { "Presence, hand raises, polls, chat, stream health, and recording stay within reach." }
                            }
                            div { class: "marketing-stack-card__console", role: "group", aria_label: "Live room health preview",
                                div { class: "marketing-console__head",
                                    span { class: "marketing-live-dot", aria_hidden: "true" }
                                    strong { "Room is healthy" }
                                    small { "24 present" }
                                }
                                div { class: "marketing-console__meter",
                                    span { style: "--meter-width: 94%" }
                                }
                                div { class: "marketing-console__rows",
                                    div { span { "Stream" } strong { "Excellent" } }
                                    div { span { "Recording" } strong { "Active" } }
                                    div { span { "Participation" } strong { "High" } }
                                }
                            }
                        }
                        article { class: "marketing-stack-card marketing-stack-card--follow",
                            div { class: "marketing-stack-card__copy",
                                p { "After the room closes" }
                                h3 { "Nothing valuable disappears with the call." }
                                span { "Recording, attendance, assignments, notes, and progress continue the same learning story." }
                            }
                            figure { class: "marketing-stack-card__visual marketing-stack-card__visual--warm", "data-motion-image": "true",
                                img {
                                    src: STACK_AFTER_ART,
                                    alt: "",
                                    width: "1400",
                                    height: "1000",
                                    loading: "lazy",
                                }
                                figcaption { "Recording published · Practice assigned" }
                            }
                        }
                    }
                }

                section { class: "marketing-section marketing-testimonials", aria_label: "Customer stories",
                    div { class: "marketing-testimonials__shell", "data-carousel": "true",
                        div { class: "marketing-testimonials__portraits", aria_hidden: "true",
                            img { src: STORY_PORTRAIT_ONE, alt: "", width: "240", height: "240", loading: "lazy" }
                            img { src: STORY_PORTRAIT_TWO, alt: "", width: "240", height: "240", loading: "lazy" }
                            img { src: STORY_PORTRAIT_THREE, alt: "", width: "240", height: "240", loading: "lazy" }
                        }
                        div { class: "marketing-testimonials__content",
                            div { class: "marketing-quote-stage",
                                match *active_story.read() {
                                    0 => rsx! {
                                        blockquote { class: "marketing-quote is-active", "data-carousel-slide": "true",
                                            p { "The class and everything around it finally feel like one product. Our teachers are calmer because the next step is always visible." }
                                            footer { strong { "Maya Laurent" } span { "Director, Northline Languages" } }
                                        }
                                    },
                                    1 => rsx! {
                                        blockquote { class: "marketing-quote is-active", "data-carousel-slide": "true",
                                            p { "We stopped stitching together attendance, recordings, and assignments. That alone gave our small team an afternoon back every week." }
                                            footer { strong { "Daniel Okafor" } span { "Founder, Fieldwork Academy" } }
                                        }
                                    },
                                    _ => rsx! {
                                        blockquote { class: "marketing-quote is-active", "data-carousel-slide": "true",
                                            p { "AulaLite feels designed around teaching, not around software administration. Learners notice the difference immediately." }
                                            footer { strong { "Sara Kim" } span { "Learning Lead, Common Ground" } }
                                        }
                                    },
                                }
                            }
                            div { class: "marketing-carousel__controls",
                                button {
                                    r#type: "button",
                                    aria_label: "Previous story",
                                    onclick: move |_| {
                                        let current = *active_story.read();
                                        active_story.set((current + 2) % 3);
                                    },
                                    "Prev"
                                }
                                span { aria_live: "polite", "{*active_story.read() + 1} / 3" }
                                button {
                                    r#type: "button",
                                    aria_label: "Next story",
                                    onclick: move |_| {
                                        let current = *active_story.read();
                                        active_story.set((current + 1) % 3);
                                    },
                                    "Next"
                                }
                            }
                        }
                    }
                }

                section { class: "marketing-section marketing-pricing", id: "pricing",
                    div { class: "marketing-section__intro marketing-section__intro--wide",
                        h2 { "Choose the pace. Keep the whole academy." }
                        p { "One subscription covers your institution. Teachers, learners, and parents work from the same calm, branded home." }
                    }
                    div { class: "marketing-pricing-grid",
                        article { class: "marketing-price-card",
                            div { class: "marketing-price-card__head",
                                p { class: "marketing-price-card__name", "Starter" }
                                p { class: "marketing-price", span { "$49" } " / month" }
                            }
                            p { "For tutors and focused academies building a professional learning operation." }
                            ul {
                                li { "Up to 50 seats" }
                                li { "10,000 live-class minutes" }
                                li { "50 GB recording storage" }
                                li { "Courses, assignments, analytics, and branding" }
                            }
                            a { class: "marketing-button marketing-button--wide marketing-button--ghost-dark", href: "/signup", "Start with Starter" }
                        }
                        article { class: "marketing-price-card marketing-price-card--featured",
                            div { class: "marketing-price-card__head",
                                p { class: "marketing-price-card__name", "Pro" }
                                p { class: "marketing-price", span { "$149" } " / month" }
                            }
                            p { "For multi-teacher teams ready for more cohorts, live time, and recording capacity." }
                            ul {
                                li { "Up to 250 seats" }
                                li { "60,000 live-class minutes" }
                                li { "250 GB recording storage" }
                                li { "Full admin, integrations, SSO, and audit surfaces" }
                            }
                            a { class: "marketing-button marketing-button--wide marketing-button--accent", href: "/signup", "Choose Pro" }
                        }
                    }
                    p { class: "marketing-pricing__note", "Prices shown in USD. Usage safeguards help prevent accidental overages." }
                }

                section { class: "marketing-cta",
                    div { class: "marketing-cta__glow", aria_hidden: "true" }
                    h2 { "Make the next class feel like one clear thought." }
                    p { "Create your workspace, invite your team, and shape AulaLite around the way you teach." }
                    div { class: "marketing-cta__actions",
                        a { class: "marketing-button marketing-button--accent", href: "/signup", "Create your academy" }
                        a { class: "marketing-link marketing-link--light", href: "/login", "Already use AulaLite? Sign in" }
                    }
                }
            }

            footer { class: "marketing-footer",
                div { class: "marketing-footer__brand",
                    div { class: "marketing-brand marketing-brand--footer",
                        img { src: "/assets/brand/aulalite-mark.svg", alt: "" }
                        span { "Aula", strong { "Lite" } }
                    }
                    p { "Live learning infrastructure for modern academies, by Elementors." }
                }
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
        assert!(html.contains("Live learning"), "hero missing: {html}");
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

    #[test]
    fn landing_art_is_self_hosted_and_needs_no_third_party_request() {
        let mut vdom = VirtualDom::new(Landing);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        // No image on the public page may reach a third party: every `src` is
        // either an inline document or an asset this deployment serves itself.
        for (index, _) in html.match_indices("src=\"") {
            let value = &html[index + 5..];
            assert!(
                value.starts_with("data:image/svg+xml,") || value.starts_with("/assets/"),
                "off-origin image source on the marketing page: {html}"
            );
        }
        assert_eq!(
            html.matches("src=\"data:image/svg+xml,").count(),
            12,
            "all twelve decorative visuals must be inline SVG: {html}"
        );
    }

    #[test]
    fn decorative_art_is_percent_encoded_for_a_data_url() {
        for art in [
            HERO_INLINE_ART,
            HERO_STAGE_ART,
            FEATURE_CONTEXT_ART,
            JOURNEY_PREPARE_ART,
            JOURNEY_TEACH_ART,
            JOURNEY_RESPOND_ART,
            JOURNEY_GROW_ART,
            STACK_BEFORE_ART,
            STACK_AFTER_ART,
            STORY_PORTRAIT_ONE,
            STORY_PORTRAIT_TWO,
            STORY_PORTRAIT_THREE,
        ] {
            assert!(
                art.starts_with("data:image/svg+xml,%3csvg "),
                "bad prefix: {art}"
            );
            assert!(art.ends_with("%3c/svg%3e"), "bad suffix: {art}");

            // A literal `#` would truncate the URL at the fragment marker, and a
            // literal `<`/`>`/`&`/`"` would not survive HTML attribute encoding.
            for forbidden in ['#', '<', '>', '&', '"'] {
                assert!(
                    !art.contains(forbidden),
                    "`{forbidden}` must be percent-encoded: {art}"
                );
            }

            // Every `%` must begin one of the three escapes this module emits.
            let known = art.matches("%23").count()
                + art.matches("%3c").count()
                + art.matches("%3e").count();
            assert_eq!(
                art.matches('%').count(),
                known,
                "unexpected percent escape in: {art}"
            );
        }
    }
}
