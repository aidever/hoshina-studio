//! Operational audit events go to the service's log sink, not the data plane.
//! No raw request fields, tool results, target names or network errors enter it.
use crate::{error::Result, operations::access::Grant};
use axum::http::StatusCode;
use serde::Serialize;
use std::{io::Write, time::Instant};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Tool {
    StudioOverview,
    SourceList,
    SourceInspect,
    PublicationList,
    PublicationInspect,
    PublicationHistory,
    TemplateImpact,
    VpnStatus,
    VpnGroups,
    VpnDiagnostics,
    ChangePreview,
    ChangeRequest,
    ChangeStatus,
    ChangeCancel,
    ChangeApply,
    PublicationPatch,
    PublicationUndo,
    PublicationRestore,
    PublicationVersion,
    PublicationDiff,
    PublicationSimulate,
    Unknown,
}
impl Tool {
    pub fn named(value: &str) -> Self {
        match value {
            "studio_overview" => Self::StudioOverview,
            "source_list" => Self::SourceList,
            "source_inspect" => Self::SourceInspect,
            "publication_list" => Self::PublicationList,
            "publication_inspect" => Self::PublicationInspect,
            "publication_history" => Self::PublicationHistory,
            "template_impact" => Self::TemplateImpact,
            "vpn_status" => Self::VpnStatus,
            "vpn_groups" => Self::VpnGroups,
            "vpn_diagnostics" => Self::VpnDiagnostics,
            "change_preview" => Self::ChangePreview,
            "change_request" => Self::ChangeRequest,
            "change_status" => Self::ChangeStatus,
            "change_cancel" => Self::ChangeCancel,
            "change_apply" => Self::ChangeApply,
            "publication_patch" => Self::PublicationPatch,
            "publication_undo" => Self::PublicationUndo,
            "publication_restore" => Self::PublicationRestore,
            "publication_version" => Self::PublicationVersion,
            "publication_diff" => Self::PublicationDiff,
            "publication_simulate" => Self::PublicationSimulate,
            _ => Self::Unknown,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Ok,
    Denied,
    Unavailable,
    Invalid,
    Error,
    Interrupted,
}
#[derive(Serialize)]
struct Event<'a> {
    event: &'static str,
    timestamp: String,
    connection_id: &'a str,
    connection_epoch: i64,
    tool: Tool,
    outcome: &'a Outcome,
    duration_ms: u64,
}

pub(super) struct Call<'a> {
    // Only the stable, generated identity and generation are ever captured.
    connection_id: &'a str,
    epoch: i64,
    tool: Tool,
    started: Instant,
    outcome: Outcome,
}

impl<'a> Call<'a> {
    pub fn begin(g: &'a Grant, tool: Tool) -> Self {
        Self {
            connection_id: &g.id,
            epoch: g.epoch,
            tool,
            started: Instant::now(),
            outcome: Outcome::Interrupted,
        }
    }
    pub fn finish<T>(&mut self, result: &Result<T>) {
        self.outcome = match result {
            Ok(_) => Outcome::Ok,
            Err(e) => match e.0 {
                StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Outcome::Denied,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                    Outcome::Unavailable
                }
                s if s.is_client_error() => Outcome::Invalid,
                _ => Outcome::Error,
            },
        };
    }
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let event = Event {
            event: "mcp_tool_call",
            timestamp: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_default(),
            connection_id: self.connection_id,
            connection_epoch: self.epoch,
            tool: self.tool,
            outcome: &self.outcome,
            duration_ms: self.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        };
        if let Ok(line) = serde_json::to_string(&event) {
            // One line per dispatched call, also when a pending future drops.
            // A closed log sink must not panic or change a business outcome.
            let _ = writeln!(std::io::stdout().lock(), "{line}");
        }
    }
}
