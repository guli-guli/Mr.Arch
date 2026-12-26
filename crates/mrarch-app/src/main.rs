//! Native cross-platform GPU Studio binary entry point for **Mr.Arch** (`Projects · 2026.10`).
//!
//! Composes the full `mrarch-kernel` (`DocumentTessellator`), `mrarch-graph`
//! (`preset_courtyard_pavilion_graph`), `mrarch-ai` (`RhinoCommandExecutor` +
//! bilingual ZH/EN voice engine), and `mrarch-server` (`TeamworkClient`) into `StudioApp`.

use mrarch_ai::{parse_and_execute_voice, RhinoCommandExecutor};
use mrarch_app::{StudioApp, TeamworkStatus, TeamworkUiBridge};
use mrarch_core::{BimElement, CommandExecutor, DeltaReport, Document, ElementId, Op};
use mrarch_graph::preset_courtyard_pavilion_graph;
use mrarch_kernel::DocumentTessellator;
use mrarch_server::{SendRequest, TeamworkClient, TeamworkError};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// Unified command executor routing Rhino/CAD aliases first, falling back to
/// bilingual ZH/EN voice intents for natural-language utterances.
struct HybridCommandExecutor {
    rhino: RhinoCommandExecutor,
}

impl HybridCommandExecutor {
    fn new() -> Self {
        Self {
            rhino: RhinoCommandExecutor::new(),
        }
    }
}

impl CommandExecutor for HybridCommandExecutor {
    fn execute_text(&self, doc: &mut Document, input: &str) -> Result<DeltaReport, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("Empty command".into());
        }
        // Route utterances containing CJK characters directly to the bilingual voice engine
        if trimmed
            .chars()
            .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
        {
            let res = parse_and_execute_voice(doc, trimmed);
            if let Some(report) = res.delta_report {
                return Ok(report);
            }
            return Err(res
                .clarification_question
                .unwrap_or_else(|| format!("Unrecognized voice intent: {trimmed}")));
        }
        match self.rhino.execute_text(doc, trimmed) {
            Ok(report) => Ok(report),
            Err(rhino_err) => {
                let res = parse_and_execute_voice(doc, trimmed);
                if let Some(report) = res.delta_report {
                    Ok(report)
                } else {
                    Err(rhino_err)
                }
            }
        }
    }
}

fn slugify_project_id(raw: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "default".into()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn diff_documents_to_ops(base: &Document, target: &Document) -> Vec<Op> {
    let mut ops = Vec::new();

    for (sid, story) in &target.stories {
        if base.stories.get(sid) != Some(story) {
            ops.push(Op::AddStory {
                story: story.clone(),
            });
        }
    }

    let removed_ids: BTreeSet<ElementId> = base
        .elements
        .keys()
        .copied()
        .filter(|id| !target.elements.contains_key(id))
        .collect();
    for &id in &removed_ids {
        // Omit hosted openings when their host wall is also removed so server cascade stays clean.
        if let Some(BimElement::Opening { host_wall_id, .. }) = base.elements.get(&id) {
            if removed_ids.contains(host_wall_id) {
                continue;
            }
        }
        ops.push(Op::RemoveElement { id });
    }

    let mut added_non_openings = Vec::new();
    let mut added_openings = Vec::new();
    for (id, el) in &target.elements {
        if !base.elements.contains_key(id) {
            if matches!(el, BimElement::Opening { .. }) {
                added_openings.push(el.clone());
            } else {
                added_non_openings.push(el.clone());
            }
        }
    }
    for el in added_non_openings {
        ops.push(Op::AddElement { element: el });
    }
    for el in added_openings {
        ops.push(Op::AddElement { element: el });
    }

    for (id, el) in &target.elements {
        if let Some(old_el) = base.elements.get(id) {
            if old_el != el {
                ops.push(Op::UpdateElement {
                    element: el.clone(),
                });
            }
        }
    }

    ops
}

/// Live HTTP/1.1 `TeamworkClient` bridge with a snappy 2-second UI timeout.
#[derive(Default)]
struct LiveTeamworkBridge {
    client: Option<TeamworkClient>,
    server_url: String,
    project_id: Option<String>,
    baseline_doc: Option<Document>,
    active_users: Vec<String>,
    last_sync_revision: u64,
    last_message: String,
}

impl LiveTeamworkBridge {
    fn make_status(
        &self,
        username: &str,
        doc: &Document,
        message: impl Into<String>,
    ) -> TeamworkStatus {
        TeamworkStatus {
            connected: self.client.is_some() && self.project_id.is_some(),
            server_url: self.server_url.clone(),
            username: username.to_string(),
            project_id: self
                .project_id
                .clone()
                .or_else(|| doc.teamwork_project_id.clone()),
            active_users: self.active_users.clone(),
            reserved_count: doc.reservations.len(),
            last_sync_revision: self.last_sync_revision,
            message: message.into(),
        }
    }

    fn connected_session(&self) -> Result<(&TeamworkClient, &str), String> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| "Not connected to a Teamwork server; click Join first".to_string())?;
        let pid = self
            .project_id
            .as_deref()
            .ok_or_else(|| "No active Teamwork project; click Join first".to_string())?;
        Ok((client, pid))
    }
}

impl TeamworkUiBridge for LiveTeamworkBridge {
    fn join(
        &mut self,
        server_url: &str,
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        let client = TeamworkClient::new(server_url)
            .map_err(|e| e.to_string())?
            .with_timeout(Duration::from_secs(2));
        let pid = doc
            .teamwork_project_id
            .clone()
            .unwrap_or_else(|| slugify_project_id(&doc.metadata.project_name));

        let resp = match client.join(&pid, username) {
            Ok(joined) => joined,
            Err(TeamworkError::ProjectNotFound(_)) => {
                client
                    .publish_project_with_id(Some(&pid), doc)
                    .map_err(|e| e.to_string())?;
                client.join(&pid, username).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };

        let mut synced_doc = resp.document;
        synced_doc.reservations = resp.reservations;
        synced_doc.teamwork_project_id = Some(resp.project_id.clone());
        *doc = synced_doc.clone();

        self.server_url = server_url.to_string();
        self.project_id = Some(resp.project_id.clone());
        self.active_users = resp.active_users;
        self.last_sync_revision = resp.revision;
        self.baseline_doc = Some(synced_doc);
        self.client = Some(client);
        self.last_message = format!("Joined '{}' @ rev {}", resp.project_id, resp.revision);
        Ok(self.make_status(username, doc, self.last_message.clone()))
    }

    fn reserve(
        &mut self,
        element_ids: &[ElementId],
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        let (client, pid) = self.connected_session()?;
        let resp = client
            .reserve(pid, username, element_ids)
            .map_err(|e| e.to_string())?;
        doc.reservations = resp.reservations;
        self.last_message = format!(
            "Reserved {} element(s) ({} total locks)",
            resp.reserved_ids.len(),
            doc.reservations.len()
        );
        Ok(self.make_status(username, doc, self.last_message.clone()))
    }

    fn send_and_receive(
        &mut self,
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        let (client, pid) = self.connected_session()?;
        let baseline = self.baseline_doc.as_ref().unwrap_or(doc);
        let ops = diff_documents_to_ops(baseline, doc);
        let mut send_note = "Up to date".to_string();
        if !ops.is_empty() {
            let sent = client
                .send(
                    pid,
                    &SendRequest::new(username, baseline.revision, ops, false),
                )
                .map_err(|e| e.to_string())?;
            send_note = if sent.rebased {
                format!("Sent & rebased -> rev {}", sent.revision)
            } else {
                format!("Sent -> rev {}", sent.revision)
            };
        }
        let joined = client.join(pid, username).map_err(|e| e.to_string())?;
        let mut synced_doc = joined.document;
        synced_doc.reservations = joined.reservations;
        synced_doc.teamwork_project_id = Some(joined.project_id.clone());
        *doc = synced_doc.clone();

        self.active_users = joined.active_users;
        self.last_sync_revision = joined.revision;
        self.baseline_doc = Some(synced_doc);
        self.last_message = format!("{send_note} · Synced rev {}", joined.revision);
        Ok(self.make_status(username, doc, self.last_message.clone()))
    }

    fn release_all(
        &mut self,
        username: &str,
        doc: &mut Document,
    ) -> Result<TeamworkStatus, String> {
        let (client, pid) = self.connected_session()?;
        let resp = client
            .release(pid, username, &[])
            .map_err(|e| e.to_string())?;
        doc.reservations = resp.reservations;
        self.last_message = format!("Released {} lock(s)", resp.released_ids.len());
        Ok(self.make_status(username, doc, self.last_message.clone()))
    }

    fn status(&self, doc: &Document) -> TeamworkStatus {
        if self.client.is_some() && self.project_id.is_some() {
            self.make_status("", doc, self.last_message.clone())
        } else {
            TeamworkStatus::offline_from_doc(doc, &self.server_url, "")
        }
    }
}

fn build_default_pavilion_doc() -> Document {
    let mut doc = Document::new("Mist Courtyard Pavilion · 云栖庭院茶亭");
    let graph = preset_courtyard_pavilion_graph();
    let _ = graph.bake_to_document(&mut doc);
    doc
}

fn main() -> eframe::Result<()> {
    let initial_file = std::env::args().nth(1).map(PathBuf::from);
    let smoke_test = std::env::args().any(|a| a == "--smoke-check");
    if smoke_test {
        let doc = build_default_pavilion_doc();
        println!(
            "Mr.Arch Studio v0.2.0 OK: {} elements, GFA {:.2} m²",
            doc.elements.len(),
            doc.gross_floor_area_m2()
        );
        return Ok(());
    }

    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Mr.Arch Studio v0.2.0 · 岚·建筑设计")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 640.0]),
        depth_buffer: 24,
        multisampling: 4,
        ..Default::default()
    };

    eframe::run_native(
        "Mr.Arch Studio",
        native_options,
        Box::new(move |cc| {
            let doc = if initial_file.is_some() {
                Document::new("Mr.Arch Studio")
            } else {
                build_default_pavilion_doc()
            };
            let mut app = StudioApp::new_with_backends(
                doc,
                Box::new(DocumentTessellator),
                Box::new(HybridCommandExecutor::new()),
            );
            app.set_teamwork_bridge(Box::new(LiveTeamworkBridge::default()));
            app.attach_eframe_gl(cc);
            if let Some(path) = initial_file.as_deref() {
                app.open_initial_path(path);
            }
            Ok(Box::new(app))
        }),
    )
}
