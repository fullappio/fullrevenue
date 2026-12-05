//! What FullRevenue AI may do for one person in one project.
//!
//! Ported from `apps/server/src/services/assistant/access.ts` (PRD `prd/ai-assistant/PRD.md` §2):
//! the project's AI setting first, then the collaborator's role. Decided again on every turn, so
//! a changed setting or role applies to the next question. The Durable Object stores the setting
//! and role on its owner row (the Worker passes them in headers); this module is the pure check.

use crate::prompt::Role;
use crate::tools::ToolSpec;

/// `projects.ai_access`: read and write with approval, read only, or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAccess {
    ReadWrite,
    ReadOnly,
    Disabled,
}

impl AiAccess {
    /// Parse the database/header value. Unknown values fall back to `read_write`, exactly like
    /// the TypeScript's `(AI_ACCESS).includes(access) ? access : "read_write"`.
    pub fn from_db(value: &str) -> Self {
        match value.trim() {
            "read_only" => Self::ReadOnly,
            "disabled" => Self::Disabled,
            _ => Self::ReadWrite,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadWrite => "read_write",
            Self::ReadOnly => "read_only",
            Self::Disabled => "disabled",
        }
    }
}

/// The decision for one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssistantScope {
    pub access: AiAccess,
    /// The role string (`admin`, `developer`, `viewer`, or a custom role id).
    pub role: &'static str,
    pub can_read: bool,
    pub can_write: bool,
    /// Why writing (or everything) is off, in words the UI shows.
    pub reason: Option<&'static str>,
}

/// `assistantScope(access, role)`.
pub fn assistant_scope(access: AiAccess, role: &str) -> AssistantScope {
    let known = Role::from_db(role);
    let role = match known {
        Some(Role::Admin) => Role::Admin.as_str(),
        Some(Role::Developer) => Role::Developer.as_str(),
        Some(Role::Viewer) => Role::Viewer.as_str(),
        // A custom enterprise role keeps its id; it reads but cannot write.
        None => "custom",
    };
    match access {
        AiAccess::Disabled => AssistantScope {
            access,
            role,
            can_read: false,
            can_write: false,
            reason: Some("An admin turned FullRevenue AI off for this project."),
        },
        AiAccess::ReadOnly => AssistantScope {
            access,
            role,
            can_read: true,
            can_write: false,
            reason: Some("This project allows FullRevenue AI to read only."),
        },
        AiAccess::ReadWrite if known == Some(Role::Viewer) => AssistantScope {
            access,
            role,
            can_read: true,
            can_write: false,
            reason: Some("Your role (Viewer) can read only."),
        },
        AiAccess::ReadWrite if matches!(known, Some(Role::Admin | Role::Developer)) => {
            AssistantScope {
                access,
                role,
                can_read: true,
                can_write: true,
                reason: None,
            }
        }
        AiAccess::ReadWrite => AssistantScope {
            access,
            role,
            can_read: true,
            can_write: false,
            reason: Some("Your role can read only with FullRevenue AI."),
        },
    }
}

/// The tools this person may be offered: reads when the project allows the assistant, writes only
/// with `read_write` and a role that can write.
pub fn allowed_tools(tools: &[ToolSpec], scope: AssistantScope) -> Vec<&ToolSpec> {
    if !scope.can_read {
        return Vec::new();
    }
    tools
        .iter()
        .filter(|tool| !tool.write || scope.can_write)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_disabled_project_can_neither_read_nor_write() {
        let scope = assistant_scope(AiAccess::Disabled, "admin");
        assert!(!scope.can_read);
        assert!(!scope.can_write);
        assert_eq!(
            scope.reason,
            Some("An admin turned FullRevenue AI off for this project.")
        );
    }

    #[test]
    fn read_only_allows_reading_for_every_role_but_never_writes() {
        for role in ["admin", "developer", "viewer", "analyst"] {
            let scope = assistant_scope(AiAccess::ReadOnly, role);
            assert!(scope.can_read, "{role}");
            assert!(!scope.can_write, "{role}");
            assert_eq!(
                scope.reason,
                Some("This project allows FullRevenue AI to read only.")
            );
        }
    }

    #[test]
    fn viewers_read_only_and_admins_and_developers_write() {
        let viewer = assistant_scope(AiAccess::ReadWrite, "viewer");
        assert!(viewer.can_read);
        assert!(!viewer.can_write);
        assert_eq!(viewer.reason, Some("Your role (Viewer) can read only."));

        for role in ["admin", "developer"] {
            let scope = assistant_scope(AiAccess::ReadWrite, role);
            assert!(scope.can_read, "{role}");
            assert!(scope.can_write, "{role}");
            assert_eq!(scope.reason, None, "{role}");
        }
    }

    #[test]
    fn a_custom_role_reads_but_cannot_write() {
        let scope = assistant_scope(AiAccess::ReadWrite, "billing-manager");
        assert!(scope.can_read);
        assert!(!scope.can_write);
        assert_eq!(
            scope.reason,
            Some("Your role can read only with FullRevenue AI.")
        );
        assert_eq!(scope.role, "custom");
    }

    #[test]
    fn an_unknown_access_value_falls_back_to_read_write() {
        assert_eq!(AiAccess::from_db("nonsense"), AiAccess::ReadWrite);
        assert_eq!(AiAccess::from_db("read_only"), AiAccess::ReadOnly);
        assert_eq!(AiAccess::from_db("disabled"), AiAccess::Disabled);
        assert_eq!(AiAccess::ReadWrite.as_str(), "read_write");
    }

    #[test]
    fn tools_are_filtered_by_scope() {
        let tools = vec![
            ToolSpec::read("get-metrics", "Metrics", "r", json!({"type": "object"})),
            ToolSpec::write(
                "grant-customer-entitlement",
                "Grant",
                "w",
                json!({"type": "object"}),
            ),
        ];
        assert_eq!(
            allowed_tools(&tools, assistant_scope(AiAccess::Disabled, "admin")).len(),
            0
        );
        let read_only = allowed_tools(&tools, assistant_scope(AiAccess::ReadOnly, "admin"));
        assert_eq!(read_only.len(), 1);
        assert_eq!(read_only[0].name, "get-metrics");
        let write = allowed_tools(&tools, assistant_scope(AiAccess::ReadWrite, "developer"));
        assert_eq!(write.len(), 2);
    }
}
