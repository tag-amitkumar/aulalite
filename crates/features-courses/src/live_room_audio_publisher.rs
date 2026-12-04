// crates/features-courses/src/live_room_audio_publisher.rs
//! Audio-only WHIP publisher used when a student is promoted via hand-raise.

/// Publish the promoted student's microphone.
///
/// `ice_servers` is the list the backend issued on join. An empty list keeps
/// the previous behaviour exactly (browser-wide registry, else public STUN).
#[cfg(target_arch = "wasm32")]
pub async fn publish_audio(
    publish_url: &str,
    password: &str,
    ice_servers: &[crate::live_room_whip::IceServerConfig],
) -> Result<crate::live_room_whip::WhipPublisher, String> {
    let win = web_sys::window().ok_or_else(|| "no window".to_string())?;
    let nav = win.navigator();
    let media = nav
        .media_devices()
        .map_err(|e| format!("media_devices: {e:?}"))?;
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_audio(&wasm_bindgen::JsValue::TRUE);
    constraints.set_video(&wasm_bindgen::JsValue::FALSE);
    // Bounded + humanized: a promoted student whose mic is held by another app
    // (or who leaves the permission prompt open) gets a message instead of a
    // promotion that silently never produces audio.
    let stream = crate::live_room_devices::get_user_media_with_timeout(
        &media,
        &constraints,
        crate::live_room_devices::DEFAULT_GET_USER_MEDIA_TIMEOUT_MS,
    )
    .await?;
    // `live_room_whip::publish` reads the browser-wide ICE registry, so install
    // the session's list first. Only when it is non-empty: an empty list must
    // not clobber whatever the view already installed at mount.
    if !ice_servers.is_empty() {
        crate::live_room_whip::set_ice_servers(ice_servers.to_vec());
    }
    crate::live_room_whip::publish(publish_url, password, &stream).await
}

/// Native (WebView) counterpart. `ice_servers` rides directly on the bridge
/// request; an empty list leaves the WebView on its STUN-only defaults.
#[cfg(not(target_arch = "wasm32"))]
pub async fn publish_audio(
    url: &str,
    password: &str,
    ice_servers: &[crate::live_room_whip::IceServerConfig],
) -> Result<crate::live_room_whip::WhipPublisher, String> {
    crate::live_room_native::publish(crate::live_room_native::PublishRequest {
        key: "student-audio".into(),
        url: url.into(),
        password: password.into(),
        element_id: None,
        camera_id: String::new(),
        mic_id: String::new(),
        facing_mode: None,
        screen: false,
        audio_only: true,
        ice_servers: crate::live_room_native::map_ice_servers(ice_servers),
    })
    .await?;
    Ok(crate::live_room_whip::WhipPublisher::native(
        "student-audio",
        None,
    ))
}
