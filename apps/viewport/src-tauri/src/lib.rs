fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// Resolves a daemon address/URL into a normalized WebSocket `/ws` endpoint.
pub fn resolve_daemon_ws_url(raw_addr: Option<&str>) -> String {
    const DEFAULT_WS_URL: &str = "ws://127.0.0.1:8765/ws";
    const SCHEME_MAP: [(&str, &str); 4] = [
        ("ws://", "ws://"),
        ("wss://", "wss://"),
        ("http://", "ws://"),
        ("https://", "wss://"),
    ];

    let trimmed = raw_addr.map(str::trim).filter(|s| !s.is_empty());
    let Some(trimmed) = trimmed else {
        return DEFAULT_WS_URL.to_string();
    };

    let (scheme, rest) = SCHEME_MAP
        .iter()
        .find_map(|(prefix, mapped)| {
            strip_prefix_ignore_ascii_case(trimmed, prefix).map(|rest| (*mapped, rest))
        })
        .unwrap_or(("ws://", trimmed));

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };

    if authority.is_empty() {
        return DEFAULT_WS_URL.to_string();
    }

    if path.trim_matches('/').is_empty() {
        format!("{scheme}{authority}/ws")
    } else {
        format!("{scheme}{authority}{path}")
    }
}

mod commands {
    /// Tauri v2 IPC command returning the WebSocket URL for the CAD Engine Daemon.
    #[tauri::command]
    pub fn get_daemon_url() -> String {
        let raw = std::env::var("CAD_DAEMON_ADDR").ok();
        super::resolve_daemon_ws_url(raw.as_deref())
    }
}

pub use commands::get_daemon_url;

/// Initializes and runs the Tauri v2 desktop viewport application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![commands::get_daemon_url])
        .run(tauri::generate_context!())
        .expect("error while running cad-engine Viewport");
}

#[cfg(test)]
mod tests {
    use super::resolve_daemon_ws_url;

    #[test]
    fn resolve_daemon_ws_url_handles_defaults_and_schemes() {
        assert_eq!(resolve_daemon_ws_url(None), "ws://127.0.0.1:8765/ws");
        assert_eq!(resolve_daemon_ws_url(Some("")), "ws://127.0.0.1:8765/ws");
        assert_eq!(resolve_daemon_ws_url(Some("   ")), "ws://127.0.0.1:8765/ws");
        assert_eq!(
            resolve_daemon_ws_url(Some("127.0.0.1:9000")),
            "ws://127.0.0.1:9000/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("127.0.0.1:9000/")),
            "ws://127.0.0.1:9000/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("127.0.0.1:9000/ws")),
            "ws://127.0.0.1:9000/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("ws://localhost:8765")),
            "ws://localhost:8765/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("ws://localhost:8765/")),
            "ws://localhost:8765/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("wss://cad.local:8443/custom")),
            "wss://cad.local:8443/custom"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("http://127.0.0.1:8765")),
            "ws://127.0.0.1:8765/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("https://cad.local:8443/")),
            "wss://cad.local:8443/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("HTTP://127.0.0.1:8765/api/ws")),
            "ws://127.0.0.1:8765/api/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("WS://localhost:8765")),
            "ws://localhost:8765/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("ws://")),
            "ws://127.0.0.1:8765/ws"
        );
        assert_eq!(
            resolve_daemon_ws_url(Some("https://cad.local:8443/custom")),
            "wss://cad.local:8443/custom"
        );
    }
}
