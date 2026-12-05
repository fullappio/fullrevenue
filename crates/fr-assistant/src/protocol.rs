//! The pure parts of the assistant's HTTP/WebSocket contract.
//!
//! Kept out of `crate::agent` (which only compiles for wasm32, because `#[durable_object]`
//! expands to wasm-bindgen bindings) so `cargo test -p fr-assistant` proves the routing and
//! upgrade detection without workerd.

/// `Upgrade: websocket`, case-insensitive per RFC 7230.
pub fn is_websocket_upgrade(upgrade: Option<String>) -> bool {
    upgrade
        .as_deref()
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
}

/// Whether `path` is `suffix` at the object root or under the Worker's
/// `/agents/assistant/{id}` mount. The Worker forwards the original URL (rewriting it would break
/// the WebSocket handshake, which must keep the request it received), so the object strips its own
/// mount prefix by suffix.
fn ends_with_path(path: &str, suffix: &str) -> bool {
    path == suffix || path.ends_with(suffix)
}

/// `/messages`: the stored chat (`GET`) and an explicit append (`POST`).
pub fn is_messages_path(path: &str) -> bool {
    ends_with_path(path, "/messages")
}

/// `/chat`: one turn, streamed as AI SDK UI chunks over SSE.
pub fn is_chat_path(path: &str) -> bool {
    ends_with_path(path, "/chat")
}

/// `/approve`: answer a write card and continue the turn.
pub fn is_approve_path(path: &str) -> bool {
    ends_with_path(path, "/approve")
}

/// `/approvals`: the approval cards, for the dashboard and tests.
pub fn is_approvals_path(path: &str) -> bool {
    ends_with_path(path, "/approvals")
}

/// `/usage`: today's counters and the caps, for the settings tab and tests.
pub fn is_usage_path(path: &str) -> bool {
    ends_with_path(path, "/usage")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_upgrade_header_is_matched_case_insensitively() {
        assert!(is_websocket_upgrade(Some("websocket".into())));
        assert!(is_websocket_upgrade(Some("WebSocket".into())));
        assert!(!is_websocket_upgrade(Some("h2c".into())));
        assert!(!is_websocket_upgrade(None));
    }

    #[test]
    fn every_route_is_reachable_at_the_root_and_under_the_worker_prefix() {
        for (matcher, path) in [
            (is_messages_path as fn(&str) -> bool, "/messages"),
            (is_chat_path as fn(&str) -> bool, "/chat"),
            (is_approve_path as fn(&str) -> bool, "/approve"),
            (is_approvals_path as fn(&str) -> bool, "/approvals"),
            (is_usage_path as fn(&str) -> bool, "/usage"),
        ] {
            assert!(matcher(path), "{path}");
            assert!(
                matcher(&format!("/agents/assistant/abc-123{path}")),
                "{path} under the mount"
            );
            assert!(!matcher(&format!("{path}/extra")), "{path}/extra");
            assert!(!matcher(&format!("{}x", &path[1..])), "{}x", &path[1..]);
            assert!(!matcher("/"), "/");
        }
    }

    #[test]
    fn approvals_and_approve_do_not_match_each_other() {
        assert!(!is_approve_path("/approvals"));
        assert!(!is_approvals_path("/approve"));
        assert!(!is_approvals_path("/agents/assistant/abc/approve"));
    }
}
