//! Whether a window's WebView draws a CSS backdrop blur.
//!
//! Menus, dialogs and tooltips paint part of their own colour and leave the
//! rest to a `backdrop-filter` blur. WebKitGTK draws that filter only while
//! it composites with GL. Where it can't (no GL for the display, a renderer
//! switched off by its environment) it leaves the filter out, and CSS says
//! nothing: `CSS.supports` is true either way. Its acceleration policy reads
//! `Never` there, whatever the app set, so that is what the page is told.

/// Asked by a Linux page only: the other WebViews draw the filter in
/// software too.
#[tauri::command]
pub async fn webview_draws_backdrop_blur(window: tauri::WebviewWindow) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebViewExt};
        let (sender, receiver) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |webview| {
                let policy = webview
                    .inner()
                    .settings()
                    .map(|settings| settings.hardware_acceleration_policy());
                let drawn = policy.is_some_and(|it| it != HardwareAccelerationPolicy::Never);
                let _ = sender.send(drawn);
            })
            .map_err(|error| error.to_string())?;
        receiver.await.map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        Ok(true)
    }
}
