//! The M80 optional trackers (`docs/milestones/M80.md` T2): "optional
//! Linear/Jira connectors with user tokens" — read-only title/state
//! fetches over the user-configured endpoints, **off by default** (A2:
//! nothing is constructed, nothing dials out, until the config section
//! carries a token).
//!
//! Both connectors reuse the [`ForgeHttp`] transport (M73 timeouts,
//! request budget, typed error taxonomy — no second HTTP stack) and map
//! their payloads onto [`ForgeIssue`], the same shape the forge `issue()`
//! verb answers. Untrusted response bodies are data (INV-11); unknown
//! state vocabulary degrades to a typed `Protocol` error instead of a
//! guess (INV-15).

use crate::forge::{ForgeError, ForgeIssue, ForgeIssueState};
use crate::forge_github::ForgeConfig;
use crate::forge_http::{ForgeHttp, TokenHeader};
use crate::vault::{CredentialSource, ResolvedCredential};
use reqwest::Method;
use serde_json::json;

/// The read-only connector seam one external tracker answers (M80 T2).
pub trait IssueConnector: Send + Sync {
    /// Fetches the issue's title and open/closed state for one key.
    ///
    /// # Errors
    ///
    /// Returns the typed [`ForgeError`] taxonomy when the endpoint
    /// refuses, times out or answers an unexpected shape.
    fn fetch(
        &self,
        key: &str,
    ) -> impl std::future::Future<Output = Result<ForgeIssue, ForgeError>> + Send;
}

/// The Linear connector (M80 T2): GraphQL over the configured base, the
/// user's token rides `Authorization: Bearer`. `key` is the Linear issue
/// identifier (`ABC-123`).
pub struct LinearConnector {
    http: ForgeHttp,
}

impl LinearConnector {
    /// A connector for `base` (e.g. `https://api.linear.app`) with the
    /// user's token. Off unless the config supplies both.
    #[must_use]
    pub fn new(base: &str, token: &str) -> Self {
        Self {
            http: ForgeHttp::new(
                base,
                &ForgeConfig::default(),
                Some(ResolvedCredential {
                    token: token.to_string(),
                    source: CredentialSource::EnvVar("LINEAR_TOKEN"),
                }),
                TokenHeader::Bearer,
            ),
        }
    }
}

impl IssueConnector for LinearConnector {
    async fn fetch(&self, key: &str) -> Result<ForgeIssue, ForgeError> {
        let body = self
            .http
            .mutate(
                Method::POST,
                "/graphql",
                json!({
                    "query": "query Issue($id: String!) { issue(id: $id) { title state { name } url } }",
                    "variables": { "id": key }
                }),
            )
            .await?;
        let issue = body
            .get("data")
            .and_then(|data| data.get("issue"))
            .ok_or_else(|| ForgeError::NotFound(format!("linear issue {key}")))?;
        let title = issue
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("linear issue missing title".to_string()))?;
        let state_name = issue
            .get("state")
            .and_then(|state| state.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        // Linear state names are workspace-configured; the plan's two
        // families map onto the open/closed vocabulary, everything else
        // stays an honest protocol error (INV-15).
        let state = match state_name {
            "Backlog" | "Todo" | "In Progress" | "Started" | "Unstarted" | "Triage" => {
                ForgeIssueState::Open
            }
            "Done" | "Canceled" | "Cancelled" | "Completed" => ForgeIssueState::Closed,
            other => {
                return Err(ForgeError::Protocol(format!(
                    "unknown linear state '{other}'"
                )));
            }
        };
        Ok(ForgeIssue {
            number: 0,
            title: title.to_string(),
            html_url: issue
                .get("url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            state,
        })
    }
}

/// The Jira connector (M80 T2): REST `GET /rest/api/2/issue/{key}` with
/// the user's token riding `Authorization: Bearer`.
pub struct JiraConnector {
    http: ForgeHttp,
}

impl JiraConnector {
    /// A connector for `base` (e.g. `https://acme.atlassian.net`) with the
    /// user's token. Off unless the config supplies both.
    #[must_use]
    pub fn new(base: &str, token: &str) -> Self {
        Self {
            http: ForgeHttp::new(
                base,
                &ForgeConfig::default(),
                Some(ResolvedCredential {
                    token: token.to_string(),
                    source: CredentialSource::EnvVar("JIRA_TOKEN"),
                }),
                TokenHeader::Bearer,
            ),
        }
    }
}

impl IssueConnector for JiraConnector {
    async fn fetch(&self, key: &str) -> Result<ForgeIssue, ForgeError> {
        let body = self.http.get(&format!("/rest/api/2/issue/{key}")).await?;
        let fields = body
            .get("fields")
            .ok_or_else(|| ForgeError::NotFound(format!("jira issue {key}")))?;
        let title = fields
            .get("summary")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| ForgeError::Protocol("jira issue missing summary".to_string()))?;
        let state_name = fields
            .get("status")
            .and_then(|status| status.get("name"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        // Jira statuses are workspace-configured; the plan's open/closed
        // vocabulary answers for the common families and everything else
        // degrades typed (INV-15).
        let state = match state_name {
            "Open" | "To Do" | "In Progress" | "Reopened" | "Selected for Development" => {
                ForgeIssueState::Open
            }
            "Closed" | "Done" | "Resolved" => ForgeIssueState::Closed,
            other => {
                return Err(ForgeError::Protocol(format!(
                    "unknown jira state '{other}'"
                )));
            }
        };
        Ok(ForgeIssue {
            number: 0,
            title: title.to_string(),
            html_url: body
                .get("self")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            state,
        })
    }
}
