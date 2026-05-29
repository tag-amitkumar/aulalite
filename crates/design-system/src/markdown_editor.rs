// crates/design-system/src/markdown_editor.rs
use dioxus::prelude::*;
use pulldown_cmark::{html, CowStr, Event, Parser, Tag};

/// Render untrusted markdown to HTML with raw-HTML passthrough neutralized.
///
/// This is the security-critical boundary for the multi-tenant LMS: markdown is
/// user-authored, so we must not let raw inline/block HTML reach the DOM.
///
/// pulldown-cmark emits any literal HTML in the source as `Event::Html` (block)
/// and `Event::InlineHtml` (inline) passthrough events, which its HTML renderer
/// would write verbatim. We map those events to `Event::Text` of the same
/// content; the renderer HTML-escapes `Event::Text`, so `<script>` becomes the
/// visible string `&lt;script&gt;` instead of executing markup.
///
/// We also strip dangerous URL schemes (`javascript:` everywhere, and `data:`
/// on non-image links) from link/image targets so they cannot smuggle script
/// execution through anchor/`<img>` URLs.
pub(crate) fn render_markdown_safe(input: &str) -> String {
    let parser = Parser::new(input).map(neutralize_event);
    let mut out = String::new();
    html::push_html(&mut out, parser);
    out
}

fn neutralize_event(event: Event<'_>) -> Event<'_> {
    match event {
        // Raw HTML passthrough -> escaped text so it renders inert.
        Event::Html(html) => Event::Text(html),
        Event::InlineHtml(html) => Event::Text(html),
        // Sanitize URL schemes on links and images.
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: sanitize_url(dest_url, false),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: sanitize_url(dest_url, true),
            title,
            id,
        }),
        other => other,
    }
}

/// Returns the URL unchanged unless it uses a dangerous scheme, in which case it
/// is replaced with an inert placeholder (`about:blank`). `is_image` allows
/// `data:` URLs (commonly inline image payloads) while still blocking them for
/// regular links.
fn sanitize_url(url: CowStr<'_>, is_image: bool) -> CowStr<'_> {
    if is_dangerous_url(&url, is_image) {
        CowStr::Borrowed("about:blank")
    } else {
        url
    }
}

fn is_dangerous_url(url: &str, is_image: bool) -> bool {
    // Only the part before the first ':' can be a scheme. Ignore leading
    // ASCII whitespace and control chars that browsers strip when parsing.
    let trimmed: String = url
        .trim_start_matches(|c: char| c.is_whitespace() || c.is_control())
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ':')
        .collect();
    // No scheme delimiter -> treat as a relative/safe URL.
    if !url.contains(':') {
        return false;
    }
    let scheme = trimmed.to_ascii_lowercase();
    match scheme.as_str() {
        "javascript" | "vbscript" => true,
        "data" => !is_image,
        _ => false,
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct MarkdownEditorProps {
    pub value: String,
    pub on_change: EventHandler<String>,
    #[props(default = false)]
    pub disabled: bool,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Edit,
    Preview,
}

#[component]
pub fn MarkdownEditor(props: MarkdownEditorProps) -> Element {
    let mut mode = use_signal(|| Mode::Edit);
    let on_change = props.on_change.clone();

    let preview_html = render_markdown_safe(&props.value);

    rsx! {
        div { class: "ds-md-editor",
            div { class: "ds-md-tabs",
                button {
                    class: if matches!(*mode.read(), Mode::Edit) { "ds-tab ds-tab--active" } else { "ds-tab" },
                    onclick: move |_| mode.set(Mode::Edit),
                    "Edit"
                }
                button {
                    class: if matches!(*mode.read(), Mode::Preview) { "ds-tab ds-tab--active" } else { "ds-tab" },
                    onclick: move |_| mode.set(Mode::Preview),
                    "Preview"
                }
            }
            match *mode.read() {
                Mode::Edit => rsx! {
                    textarea {
                        class: "ds-md-textarea",
                        value: "{props.value}",
                        disabled: props.disabled,
                        oninput: move |evt| on_change.call(evt.value()),
                    }
                },
                Mode::Preview => rsx! {
                    div { class: "ds-md-preview", dangerous_inner_html: "{preview_html}" }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::render_markdown_safe;

    #[test]
    fn escapes_raw_block_and_inline_html() {
        let input =
            "<script>alert(1)</script>\n\nText with <img src=x onerror=alert(1)> inline.";
        let out = render_markdown_safe(input);

        // No live tags: the dangerous markup must be escaped, not passed through.
        assert!(
            !out.contains("<script>"),
            "raw <script> tag leaked into output: {out}"
        );
        assert!(
            !out.contains("<img"),
            "raw <img> tag leaked into output: {out}"
        );
        // The `onerror=` substring is allowed only as inert escaped text inside
        // an `&lt;img ...&gt;` sequence — never as a live attribute on a real
        // `<img` element (which the assertion above already rules out).

        // The content is still present, but escaped to visible text.
        assert!(
            out.contains("&lt;script&gt;"),
            "script tag should be escaped to text: {out}"
        );
        assert!(
            out.contains("&lt;img"),
            "img tag should be escaped to text: {out}"
        );
    }

    #[test]
    fn renders_normal_markdown() {
        let out = render_markdown_safe(
            "# Heading\n\n**bold** and [link](https://example.com)",
        );
        assert!(out.contains("<h1>"), "heading not rendered: {out}");
        assert!(out.contains("Heading"), "heading text missing: {out}");
        assert!(out.contains("<strong>bold</strong>"), "bold not rendered: {out}");
        assert!(
            out.contains("href=\"https://example.com\""),
            "link href not rendered: {out}"
        );
    }

    #[test]
    fn neutralizes_javascript_link_scheme() {
        let out = render_markdown_safe("[click](javascript:alert(1))");
        assert!(
            !out.contains("javascript:"),
            "javascript: scheme leaked into link href: {out}"
        );
        assert!(
            out.contains("href=\"about:blank\""),
            "dangerous link should be replaced with about:blank: {out}"
        );
    }

    #[test]
    fn neutralizes_data_link_but_allows_data_image() {
        // data: on a plain link is blocked.
        let link = render_markdown_safe("[x](data:text/html,<script>alert(1)</script>)");
        assert!(
            link.contains("about:blank"),
            "data: link should be neutralized: {link}"
        );

        // data: on an image is permitted (common inline image payload).
        let img = render_markdown_safe("![alt](data:image/png;base64,iVBORw0KGgo=)");
        assert!(
            img.contains("data:image/png;base64,iVBORw0KGgo="),
            "data: image URL should be preserved: {img}"
        );
    }
}
