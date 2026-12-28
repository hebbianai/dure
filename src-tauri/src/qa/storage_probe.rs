use tauri::{Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const PROOF_ENV: &str = "DURE_QA_WEBVIEW_STORAGE_PROOF";

#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StoragePeerRole {
    Native,
    Js,
    Recreated,
    Isolated,
}

fn admit(proof: &str) -> Result<(), String> {
    if !cfg!(debug_assertions)
        || proof.is_empty()
        || proof.len() > 64
        || !proof.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || std::env::var(PROOF_ENV).ok().as_deref() != Some(proof)
    {
        return Err("WebView storage probe is not enabled for this run".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn storage_snapshot(
    window: WebviewWindow,
    proof: String,
) -> Result<Option<[u8; 16]>, String> {
    admit(&proof)?;
    #[cfg(target_os = "macos")]
    {
        use objc2::{msg_send, rc::Retained, runtime::AnyObject, sel};
        use objc2_foundation::NSUUID;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        window.with_webview(move |webview| {
            // Tauri schedules this closure on the main thread. Read public WK APIs
            // only; do not enumerate, read or modify any website data here.
            let observed = unsafe {
                let view = webview.inner().cast::<AnyObject>();
                let configuration: *mut AnyObject = msg_send![view, configuration];
                let store: *mut AnyObject = msg_send![configuration, websiteDataStore];
                let available: bool = msg_send![store, respondsToSelector: sel!(identifier)];
                if available {
                    let identifier: Option<Retained<NSUUID>> = msg_send![store, identifier];
                    Ok(identifier.map(|identifier| identifier.as_bytes()))
                } else {
                    Err("WKWebsiteDataStore identifier requires macOS 14 or later".to_string())
                }
            };
            let _ = sender.send(observed);
        }).map_err(|error| error.to_string())?;
        receiver.await.map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err("WKWebsiteDataStore probe requires macOS".into())
    }
}

fn storage_peer_config(
    config: &tauri::utils::config::Config,
    proof: &str,
    role: StoragePeerRole,
) -> Result<tauri::utils::config::WindowConfig, String> {
    let (label, query_role) = match role {
        StoragePeerRole::Native => ("win-storage-native", "native"),
        StoragePeerRole::Js => ("win-storage-js", "js"),
        StoragePeerRole::Recreated => ("win-storage-js", "recreated"),
        StoragePeerRole::Isolated => ("win-storage-js", "isolated"),
    };
    let mut window = crate::webview_storage::window_config(
        config,
        label,
        WebviewUrl::App(format!("src/qa/webviewStorage.html?proof={proof}&role={query_role}").into()),
    )?;
    if matches!(role, StoragePeerRole::Isolated) {
        let identifier = window
            .data_store_identifier
            .ok_or("No configured disposable store")?;
        window.data_store_identifier = Some(identifier.map(|byte| byte ^ 0xff));
    }
    Ok(window)
}

#[tauri::command]
pub(crate) async fn storage_peer<R: Runtime>(
    window: WebviewWindow<R>,
    proof: String,
    role: StoragePeerRole,
) -> Result<(), String> {
    admit(&proof)?;
    if window.label() != "main" {
        return Err("WebView storage peer may only be opened from main".into());
    }
    let app = window.app_handle();
    let config = storage_peer_config(app.config(), &proof, role)?;
    WebviewWindowBuilder::from_config(app, &config)
        .map_err(|error| error.to_string())?
        .visible(false)
        .focused(false)
        .focusable(false)
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{storage_peer_config, StoragePeerRole};
    use tauri::utils::config::{Config, WindowConfig};
    use tauri::WebviewUrl;

    #[test]
    fn storage_peer_config_derives_labels_urls_and_isolated_store_in_rust() {
        let identifier = [0x12_u8; 16];
        let mut config = Config::default();
        config.app.windows = vec![WindowConfig {
            label: "main".into(),
            data_store_identifier: Some(identifier),
            ..Default::default()
        }];

        let native = storage_peer_config(&config, "proof-1", StoragePeerRole::Native).unwrap();
        assert_eq!(native.label, "win-storage-native");
        assert_eq!(
            native.url,
            WebviewUrl::App("src/qa/webviewStorage.html?proof=proof-1&role=native".into())
        );
        assert_eq!(native.data_store_identifier, Some(identifier));

        let js = storage_peer_config(&config, "proof-1", StoragePeerRole::Js).unwrap();
        assert_eq!(js.label, "win-storage-js");
        assert_eq!(js.data_store_identifier, Some(identifier));

        let recreated =
            storage_peer_config(&config, "proof-1", StoragePeerRole::Recreated).unwrap();
        assert_eq!(recreated.label, "win-storage-js");
        assert_eq!(
            recreated.url,
            WebviewUrl::App("src/qa/webviewStorage.html?proof=proof-1&role=recreated".into())
        );
        assert_eq!(recreated.data_store_identifier, Some(identifier));

        let isolated = storage_peer_config(&config, "proof-1", StoragePeerRole::Isolated).unwrap();
        assert_eq!(isolated.label, "win-storage-js");
        assert_eq!(
            isolated.url,
            WebviewUrl::App("src/qa/webviewStorage.html?proof=proof-1&role=isolated".into())
        );
        assert_eq!(
            isolated.data_store_identifier,
            Some(identifier.map(|byte| byte ^ 0xff))
        );

        config.app.windows[0].data_store_identifier = None;
        assert!(storage_peer_config(&config, "proof-1", StoragePeerRole::Isolated).is_err());
    }
}
