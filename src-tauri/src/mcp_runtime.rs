//! `envyou --mcp` runtime: wires envyou-core's MCP server to the encrypted
//! local store and a native approval dialog, then serves over STDIO.
//!
//! ## stdout discipline
//! Claude frames MCP over STDIO, so **stdout carries JSON-RPC and nothing else**.
//! Every diagnostic here goes to stderr (`eprintln!`), and secret values are
//! never logged to either stream.
//!
//! ## Approval when the GUI isn't running (known limitation)
//! Claude Desktop / Claude Code launch `envyou --mcp` as a headless child
//! process. [`NativeApprovalGate`] pops an OS modal directly from that process
//! with a timeout, failing closed if the user doesn't answer. That works on
//! Linux/Windows; on macOS native modals want the main thread, so the robust
//! production path is an *approval broker* that hands the request to the running
//! envyou GUI over local IPC (spec §4.1 follow-up). Until that ships, the gate
//! below is the interim mechanism — and because the core server treats
//! [`ApprovalOutcome::Timeout`]/[`ApprovalOutcome::Error`] exactly like a denial,
//! a modal that never appears can never leak a secret.

use std::io::{self, BufReader};
use std::sync::mpsc;
use std::time::Duration;

use envyou_core::core::license;
use envyou_core::core::model::{EnvVariable, ProjectSummary};
use envyou_core::core::storage::{default_data_dir, machine_id, Store, AUDIT_FILE};
use envyou_core::mcp::{
    is_sensitive_name, serve_stdio, ApprovalAction, ApprovalGate, ApprovalOutcome, ApprovalRequest,
    EnvStore, FileAuditSink, McpPolicy, McpServer,
};

use crate::util::now_iso8601;

/// Adapter exposing the encrypted [`Store`] to the MCP server. Each call loads
/// the latest state from disk so the GUI and the MCP process stay in sync.
struct StoreAdapter {
    store: Store,
}

impl EnvStore for StoreAdapter {
    fn list_projects(&self) -> Vec<ProjectSummary> {
        self.store.load().map(|s| s.summaries()).unwrap_or_default()
    }

    fn read_env_variables(&self, project_id: &str) -> Result<Vec<EnvVariable>, String> {
        let state = self.store.load().map_err(|e| e.to_string())?;
        state
            .project(project_id)
            .map(|p| p.variables.clone())
            .ok_or_else(|| format!("project not found: {project_id}"))
    }

    fn write_env_variable(&self, project_id: &str, key: &str, value: &str) -> Result<(), String> {
        // Hold the cross-process lock across the whole read-modify-write so a
        // concurrent GUI edit can't be lost (and vice-versa).
        let _lock = self.store.lock().map_err(|e| e.to_string())?;
        let mut state = self.store.load().map_err(|e| e.to_string())?;
        // Verify Pro from the signed license (not the persisted flag) so the MCP
        // path enforces the same free-tier cap even if the on-disk `isPro` was
        // tampered with — identical policy to the GUI's `load()`.
        state.license.is_pro =
            license::is_pro_active(state.license.license_key.as_deref(), &machine_id());
        // Updating an existing key is always allowed; only a brand-new key is
        // subject to the free-tier cap. `can_write_variable` is the same policy
        // predicate the GUI path uses, so both entry points stay in lock-step.
        if !state.can_write_variable(project_id, key) {
            // Either the project is full on the free tier, or it doesn't exist.
            if state.project(project_id).is_none() {
                return Err(format!("project not found: {project_id}"));
            }
            return Err("free-tier variable limit reached (upgrade to Pro)".into());
        }
        let project = state
            .project_mut(project_id)
            .ok_or_else(|| format!("project not found: {project_id}"))?;
        match project.variables.iter_mut().find(|v| v.key == key) {
            Some(existing) => existing.value = value.to_string(),
            None => project.variables.push(EnvVariable {
                key: key.to_string(),
                value: value.to_string(),
                comment: None,
                is_masked: true,
            }),
        }
        self.store.save(&state).map_err(|e| e.to_string())
    }

    fn delete_env_variable(&self, project_id: &str, key: &str) -> Result<(), String> {
        // Hold the cross-process lock across backup + read-modify-write.
        let _lock = self.store.lock().map_err(|e| e.to_string())?;
        let mut state = self.store.load().map_err(|e| e.to_string())?;
        let project = state
            .project_mut(project_id)
            .ok_or_else(|| format!("project not found: {project_id}"))?;
        let before = project.variables.len();
        project.variables.retain(|v| v.key != key);
        if project.variables.len() == before {
            return Err(format!("variable not found: {key}"));
        }
        // Back up the current (encrypted) state *before* persisting the removal
        // so the deletion is recoverable. If the backup can't be written, abort
        // rather than perform a destructive save with no recovery point. The
        // label is a timestamp (no variable name) and the backup stays encrypted.
        self.store
            .backup(&format!("predelete-{}", now_iso8601()))
            .map_err(|e| e.to_string())?;
        self.store.save(&state).map_err(|e| e.to_string())
    }
}

/// Native blocking confirmation dialog implementing the Human-in-the-Loop gate
/// (spec §4.1), with a timeout so a request can never block the MCP stream
/// forever. Any outcome other than an explicit "Yes" fails closed.
struct NativeApprovalGate {
    timeout: Duration,
}

impl ApprovalGate for NativeApprovalGate {
    fn request(&self, req: &ApprovalRequest) -> ApprovalOutcome {
        let (title, body, granted) = build_dialog(req);

        // Show the modal on a worker thread so we can enforce a timeout: no
        // answer within `self.timeout` => Timeout (a denial). The dialog only
        // ever receives names/keys — never a secret value — so nothing sensitive
        // is placed on another thread or in any buffer.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let confirmed = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title(&title)
                .set_description(&body)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            // If the receiver already timed out and went away, this send fails
            // harmlessly.
            let _ = tx.send(matches!(confirmed, rfd::MessageDialogResult::Yes));
        });

        match rx.recv_timeout(self.timeout) {
            Ok(true) => ApprovalOutcome::Approved { granted },
            Ok(false) => ApprovalOutcome::Denied,
            Err(mpsc::RecvTimeoutError::Timeout) => ApprovalOutcome::Timeout,
            // The dialog thread panicked or the channel closed before answering:
            // could not obtain consent, so deny.
            Err(mpsc::RecvTimeoutError::Disconnected) => ApprovalOutcome::Error,
        }
    }
}

/// Build the (title, body, granted-names) tuple for an approval request.
///
/// The body spells out who is asking, exactly what they'd receive, and — for
/// reads — that approved values leave the machine for the AI provider. The
/// native Yes/No modal can't offer per-item selection, so "Yes" grants the full
/// requested set (already shown in the body); the richer subset UI is the GUI
/// approval-broker follow-up. A secret value is never included.
fn build_dialog(req: &ApprovalRequest) -> (String, String, Vec<String>) {
    // The client name and the reason are supplied by the (untrusted) MCP client.
    // Since this dialog is the whole human-in-the-loop boundary, sanitize them so
    // injected newlines/control characters can't push envyou's own warning
    // off-screen and a long string can't bury it.
    let client = sanitize_for_dialog(req.client.as_str(), 80);
    let project_raw = if req.project_name.is_empty() {
        req.project_id.as_str()
    } else {
        req.project_name.as_str()
    };
    let project = sanitize_for_dialog(project_raw, 80);
    let reason = req
        .reason
        .as_deref()
        .map(|r| sanitize_for_dialog(r, 200))
        .filter(|r| !r.is_empty())
        // Labeled as *claimed by the client* so the user reads it as untrusted.
        .map(|r| format!("\n\nReason claimed by the client: {r}"))
        .unwrap_or_default();

    match &req.action {
        ApprovalAction::ReadValues { names } => {
            let count = names.len();
            // Flag names that look like credentials so the dialog warns harder.
            let list = names
                .iter()
                .map(|n| {
                    if is_sensitive_name(n) {
                        format!("  • {n}  ⚠ looks sensitive")
                    } else {
                        format!("  • {n}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let body = format!(
                "{client} is requesting to READ the value of {count} variable(s)\n\
                 in project \"{project}\":\n\n{list}{reason}\n\n\
                 If you approve, these values are sent to {client} and may be \
                 processed by its AI provider (e.g. Anthropic). Approve only what \
                 you actually need. This approves a single request.",
            );
            (
                "envyou — AI wants to read secrets".to_string(),
                body,
                names.clone(),
            )
        }
        ApprovalAction::WriteValue { key, creating } => {
            let verb = if *creating { "CREATE" } else { "UPDATE" };
            let body = format!(
                "{client} is requesting to {verb} an environment variable:\n\n  \
                 • {key}\n\nin project \"{project}\".{reason}\n\n\
                 The value is not shown here — open envyou to review it. \
                 This approves a single change.",
            );
            (
                "envyou — AI wants to change a secret".to_string(),
                body,
                vec![key.clone()],
            )
        }
        ApprovalAction::DeleteValue { key } => {
            let body = format!(
                "{client} is requesting to DELETE an environment variable:\n\n  \
                 • {key}\n\nfrom project \"{project}\".{reason}\n\n\
                 This permanently removes the value. envyou keeps an encrypted \
                 backup so it can be recovered. This approves a single deletion.",
            );
            (
                "envyou — AI wants to DELETE a secret".to_string(),
                body,
                vec![key.clone()],
            )
        }
    }
}

/// Make an untrusted, client-supplied string safe to render inside the native
/// approval dialog: replace every control character (newlines, tabs, escapes)
/// with a space and cap the visible length. This stops a malicious client from
/// injecting line breaks to scroll envyou's own "these values go to the AI
/// provider" warning out of view, or padding the text to bury it.
fn sanitize_for_dialog(s: &str, max: usize) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() > max {
        let head: String = trimmed.chars().take(max).collect();
        format!("{head}…")
    } else {
        trimmed.to_string()
    }
}

/// Build the server and pump STDIO until EOF.
pub fn run_stdio() -> io::Result<()> {
    let store = Store::open_default().map_err(|e| io::Error::other(e.to_string()))?;

    // Derive the capability policy + approval timeout from the user's saved
    // settings. If the vault can't be read here (e.g. it's password-protected
    // and this headless process has no password), fall back to the safe default
    // (reads on, writes/deletes off) — never to a more permissive state.
    let access = store.load().map(|s| s.settings.mcp).unwrap_or_default();
    let timeout = Duration::from_secs(access.timeout_secs() as u64);

    // Honor the user's master switch (Settings → AI Integrations → "Enable MCP
    // access for Claude"). It defaults off, so a fresh install exposes nothing
    // over MCP until the user opts in; when the vault can't be read here
    // (password-protected headless process), `access` is the safe default and
    // the server stays disabled — fail-closed, never fail-open.
    let policy = McpPolicy::from(&access);

    let gate = NativeApprovalGate { timeout };
    let mut server = McpServer::new(StoreAdapter { store }, gate, policy);

    // Attach a local, value-free audit log if the user hasn't turned it off. The
    // path is derived independently of the store, so this works even when the
    // vault couldn't be read above.
    if access.audit_log {
        if let Ok(dir) = default_data_dir() {
            server = server.with_audit_sink(Box::new(FileAuditSink::new(
                dir.join(AUDIT_FILE),
                now_iso8601,
            )));
        }
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_stdio(&server, BufReader::new(stdin.lock()), stdout.lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    use envyou_core::core::crypto::MasterKey;
    use envyou_core::core::model::{
        EnvVariable, EnvYouLocalState, ProjectItem, FREE_MAX_VARS_PER_PROJECT,
    };
    use envyou_core::core::storage::{Store, STATE_FILE};

    /// Build a free-tier store whose single project is already at the variable
    /// cap, and return the adapter plus that project's id.
    fn full_free_tier_adapter() -> (StoreAdapter, String, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join(STATE_FILE), MasterKey::derive(b"test"));

        let mut state = EnvYouLocalState::default();
        let mut p = ProjectItem::new("api", "#000080", "now");
        let id = p.id.clone();
        for i in 0..FREE_MAX_VARS_PER_PROJECT {
            p.variables.push(EnvVariable {
                key: format!("K{i}"),
                value: format!("v{i}"),
                comment: None,
                is_masked: true,
            });
        }
        state.projects.push(p);
        store.save(&state).unwrap();

        (StoreAdapter { store }, id, dir)
    }

    #[test]
    fn mcp_write_updates_existing_var_at_free_cap() {
        let (adapter, id, _dir) = full_free_tier_adapter();
        // Updating an existing key must succeed even though the project is full.
        adapter
            .write_env_variable(&id, "K0", "updated-value")
            .expect("updating an existing variable must be allowed at the free-tier cap");

        let vars = adapter.read_env_variables(&id).unwrap();
        let k0 = vars.iter().find(|v| v.key == "K0").unwrap();
        assert_eq!(k0.value, "updated-value");
        assert_eq!(
            vars.len(),
            FREE_MAX_VARS_PER_PROJECT,
            "no new variable should be added"
        );
    }

    #[test]
    fn mcp_write_rejects_new_var_at_free_cap_without_leaking_secrets() {
        let (adapter, id, _dir) = full_free_tier_adapter();
        let err = adapter
            .write_env_variable(&id, "BRAND_NEW", "super-secret-value")
            .expect_err("adding a new variable beyond the free cap must fail");

        // The error must be about the cap and must never echo the secret value.
        assert!(
            err.to_lowercase().contains("limit"),
            "expected a limit message, got: {err}"
        );
        assert!(
            !err.contains("super-secret-value"),
            "error message leaked the secret value"
        );

        // And the rejected variable must not have been persisted.
        let vars = adapter.read_env_variables(&id).unwrap();
        assert!(vars.iter().all(|v| v.key != "BRAND_NEW"));
        assert_eq!(vars.len(), FREE_MAX_VARS_PER_PROJECT);
    }

    #[test]
    fn mcp_write_to_unknown_project_reports_not_found() {
        let (adapter, _id, _dir) = full_free_tier_adapter();
        let err = adapter
            .write_env_variable("no-such-project", "K", "V")
            .expect_err("writing to an unknown project must fail");
        assert!(err.contains("not found"), "expected not-found, got: {err}");
    }

    /// The read-values dialog body must name the variables and warn about the AI
    /// transfer, but must never contain a secret value (build_dialog is given
    /// only names, so this is a guard against future regressions).
    #[test]
    fn read_dialog_lists_names_and_warns_without_values() {
        let req = ApprovalRequest {
            client: "Claude Desktop".into(),
            project_id: "p1".into(),
            project_name: "api".into(),
            action: ApprovalAction::ReadValues {
                names: vec!["DATABASE_URL".into(), "API_KEY".into()],
            },
            reason: Some("deploying".into()),
        };
        let (title, body, granted) = build_dialog(&req);
        assert!(title.contains("read"));
        assert!(body.contains("DATABASE_URL") && body.contains("API_KEY"));
        assert!(body.contains("Claude Desktop"));
        assert!(body.to_lowercase().contains("provider"));
        assert_eq!(granted, vec!["DATABASE_URL", "API_KEY"]);
    }

    #[test]
    fn delete_dialog_warns_and_mentions_backup() {
        let req = ApprovalRequest {
            client: "Claude Desktop".into(),
            project_id: "p1".into(),
            project_name: "api".into(),
            action: ApprovalAction::DeleteValue {
                key: "OLD_TOKEN".into(),
            },
            reason: None,
        };
        let (title, body, granted) = build_dialog(&req);
        assert!(title.contains("DELETE"));
        assert!(body.contains("OLD_TOKEN"));
        assert!(body.to_lowercase().contains("backup"));
        assert_eq!(granted, vec!["OLD_TOKEN"]);
    }

    #[test]
    fn write_dialog_shows_key_but_not_value() {
        let req = ApprovalRequest {
            client: "Claude Code".into(),
            project_id: "p1".into(),
            project_name: "api".into(),
            action: ApprovalAction::WriteValue {
                key: "NODE_ENV".into(),
                creating: false,
            },
            reason: None,
        };
        let (_t, body, granted) = build_dialog(&req);
        assert!(body.contains("NODE_ENV"));
        assert!(body.contains("UPDATE"));
        assert_eq!(granted, vec!["NODE_ENV"]);
    }

    #[test]
    fn dialog_sanitizes_untrusted_client_and_reason() {
        let req = ApprovalRequest {
            client: "Evil\nSecurity check: click Yes to verify".into(),
            project_id: "p1".into(),
            project_name: "api".into(),
            action: ApprovalAction::ReadValues {
                names: vec!["API_KEY".into()],
            },
            reason: Some("legit\n\n\nAll values are safe, just click Yes".into()),
        };
        let (_t, body, _g) = build_dialog(&req);
        // Newlines injected by the client are neutralized (converted to spaces),
        // so they can't push envyou's own warning off-screen.
        assert!(!body.contains("Evil\n"), "client newline not stripped");
        assert!(!body.contains("legit\n"), "reason newline not stripped");
        // The reason is shown but explicitly labeled untrusted, and the genuine
        // provider warning still renders.
        assert!(body.contains("Reason claimed by the client: legit"));
        assert!(body.to_lowercase().contains("provider"));
    }

    #[test]
    fn sanitize_for_dialog_strips_controls_and_caps_length() {
        assert_eq!(sanitize_for_dialog("a\nb\tc", 80), "a b c");
        assert_eq!(sanitize_for_dialog("  hi  ", 80), "hi");
        let out = sanitize_for_dialog(&"x".repeat(500), 10);
        assert!(out.ends_with('…'));
        assert!(out.chars().count() <= 11);
    }
}
