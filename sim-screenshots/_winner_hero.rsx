section { class: "auth-hero-visual",
    div { class: "auth-hero-copy",
        div { class: "auth-hero-brand",
            // mark svg is dark-emblem with a LIGHT cream "A" -> legible on dark
            img {
                class: "auth-hero-mark",
                src: "/assets/brand/aulalite-mark.svg",
                alt: "AulaLite",
            }
            // white serif wordmark drawn in CSS (no dark-on-dark svg)
            span { class: "auth-hero-wordmark", "Aula", span { class: "gold", "Lite" } }
        }
        p { class: "auth-hero-kicker", "Elite live learning" }
        h2 { "A workspace built for modern academies." }
        p { "Run courses, live rooms, assignments, and schedules with the polish students expect." }
        div { class: "auth-hero-meta",
            span { strong { "Live rooms" } " in every course" }
            span { strong { "Multi-tenant" } " by design" }
        }
    }
}