// crates/features-courses/src/file_asset_image.rs
//! Renders an <img> for a file_asset. Fetches a fresh presigned GET URL on
//! every mount so we never store or cache short-lived URLs.

use dioxus::prelude::*;
use serde::Deserialize;

use crate::api::{fetch_json, ApiContext};

#[derive(Deserialize)]
struct UrlResponse {
    url: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct FileAssetImageProps {
    pub asset_id: String,
    #[props(default = "asset".to_string())]
    pub alt: String,
    #[props(default)]
    pub class: Option<String>,
}

#[component]
pub fn FileAssetImage(props: FileAssetImageProps) -> Element {
    let cx = use_context::<ApiContext>();
    let asset_id = props.asset_id.clone();

    let url_resource = use_resource(move || {
        let cx = cx.clone();
        let asset_id = asset_id.clone();
        async move {
            let path = format!("/v1/file-assets/{asset_id}/url");
            fetch_json::<UrlResponse>(&cx, "GET", &path, None::<&()>)
                .await
                .map(|r| r.url)
        }
    });

    let class_attr = props.class.clone().unwrap_or_default();
    let alt = props.alt.clone();

    match &*url_resource.read_unchecked() {
        Some(Ok(url)) => rsx! {
            img { class: "{class_attr}", src: "{url}", alt: "{alt}" }
        },
        Some(Err(_)) => rsx! {
            div { class: "ds-img-error {class_attr}", "image unavailable" }
        },
        None => rsx! {
            div { class: "ds-img-loading {class_attr}", "…" }
        },
    }
}
