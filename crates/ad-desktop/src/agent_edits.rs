//! ADR-0085 (step 6): the agent's edit tools. They take exactly the owner's
//! path: a repair is first a preview (computed and checked in the
//! background, shown to the owner like his own), then «Применить» publishes
//! it as one Undo step and one history line written for `agent:<name>`.
//! Undo, Redo and the repair queue are the owner's buttons. Saving over the
//! file stays the owner's «Сохранить».
//!
//! What AD declines (nothing to repair, a check refused the result, nothing
//! to undo) is an answer with `ok: false` and the reason; protocol problems
//! (busy, stale revision, unknown preview) are errors.
use crate::edits::{self, EditCandidate, EditKind};
use crate::{App, history};
use ad_agent::rpc::{Code, Error, Id};
use ad_agent::tools::{Call, envelope};
use serde_json::{Value, json};

/// Keyed answers kept for repeats.
const KEYS: usize = 64;

/// An agent edit running in the background; answered when it ends.
pub struct Pending {
    conn: u64,
    id: Id,
    tool: String,
    key: Option<String>,
    warnings: Vec<String>,
    finding: Option<usize>,
}

/// The repair preview an agent prepared.
pub struct Preview {
    pub id: String,
    pub document: u64,
    pub revision: u64,
    pub mesh: ad_document::MeshId,
    pub kind: ad_heal::RepairKind,
}

fn declined(reason: impl Into<String>) -> Value {
    json!({"ok": false, "reason": reason.into()})
}

impl App {
    /// The agent's name as a history actor (`agent:<name>`).
    fn agent_actor(&self) -> history::Actor {
        let name: String = self
            .agent_conn
            .as_ref()
            .map(|c| c.1.as_str())
            .unwrap_or("agent")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        history::Actor::agent(&name).unwrap_or_else(|| history::Actor::Agent("agent".into()))
    }
    fn agent_snapshot(&self) -> Option<(u64, u64)> {
        self.current
            .as_ref()
            .map(|a| (a.document().id().0, a.document().revision()))
    }
    /// Why AD cannot take an edit now, if it cannot.
    fn agent_edit_blocked(&self) -> Option<Error> {
        if self.parked.is_some() {
            return Some(Error::new(
                Code::NotAllowed,
                "Multi Compare shows models read-only; AD edits the Basic model (the owner closes Compare)",
            ));
        }
        if self.current.is_none() {
            return Some(Error::new(Code::UnknownDocument, "AD shows no model"));
        }
        let busy = |what: &str| Some(Error::new(Code::Busy, format!("{what}; ask again shortly")));
        if self.importing {
            return busy("a model is loading");
        }
        if self.saving {
            return busy("the model is being saved");
        }
        if self.agent_edit.is_some() {
            return busy("the previous agent edit is still running");
        }
        if self.editing {
            return busy("an edit is being prepared");
        }
        if self
            .queue
            .as_ref()
            .is_some_and(crate::queue::Queue::running)
        {
            return busy("the repair queue is running");
        }
        None
    }
    fn agent_key(&self, call: &Call) -> Option<String> {
        let client = self.agent_conn.as_ref().map_or("", |c| c.1.as_str());
        call.key.as_ref().map(|k| format!("{client}\u{1f}{k}"))
    }
    fn remember_key(&mut self, key: Option<String>, answer: &Value) {
        if let Some(key) = key {
            if self.agent_keys.len() >= KEYS {
                self.agent_keys.pop_front();
            }
            self.agent_keys.push_back((key, answer.clone()));
        }
    }

    /// An edit tool call; `None` when it answers later (it runs in the
    /// background).
    pub(crate) fn agent_edit_call(
        &mut self,
        conn: u64,
        id: &Id,
        call: Call,
    ) -> Option<Result<Value, Error>> {
        let key = self.agent_key(&call);
        if let Some(key) = key.as_ref()
            && let Some((_, answer)) = self.agent_keys.iter().find(|(k, _)| k == key)
        {
            let mut answer = answer.clone();
            if let Some(warnings) = answer.get_mut("warnings").and_then(Value::as_array_mut) {
                warnings.push(json!("this key was used before: the first answer is returned, nothing was applied again"));
            }
            eprintln!("agent_edit_repeat tool={}", call.tool);
            return Some(Ok(answer));
        }
        if let Some(error) = self.agent_edit_blocked() {
            return Some(Err(error));
        }
        let snapshot = self.agent_snapshot()?;
        if let Some(expected) = call.expected_revision
            && expected != snapshot.1
        {
            return Some(Err(Error::new(
                Code::StaleRevision,
                format!("the model is at revision {}, not {expected}", snapshot.1),
            )
            .with("revision", json!(snapshot.1))));
        }
        eprintln!(
            "agent_edit tool={} client={:?}",
            call.tool,
            self.agent_conn.as_ref().map(|c| &c.1)
        );
        match call.tool.as_str() {
            "repair_preview" => self.agent_preview_start(conn, id, call, key),
            "repair_apply" => Some(self.agent_apply(&call, key)),
            "repair_discard" => Some(self.agent_discard(&call)),
            "edit_undo" | "edit_redo" => self.agent_history_step(conn, id, call, key),
            "queue_apply" => Some(self.agent_queue_start(conn, &call)),
            other => Some(Err(Error::new(
                Code::UnknownTool,
                format!("{other:?} is not an edit AD has"),
            ))),
        }
    }

    fn agent_preview_start(
        &mut self,
        conn: u64,
        id: &Id,
        call: Call,
        key: Option<String>,
    ) -> Option<Result<Value, Error>> {
        let index = call.arguments.get("index").and_then(Value::as_u64)? as usize;
        let asset = self.current.as_ref()?;
        let document = asset.document();
        let report = match asset.diagnostics() {
            Ok(report) if report.matches(document) => report,
            _ => {
                return Some(Err(Error::new(
                    Code::NotScanned,
                    "the analysis of this revision is not ready",
                )));
            }
        };
        let Some(finding) = report.findings.get(index) else {
            return Some(Err(Error::new(
                Code::NotFound,
                format!(
                    "no finding {index}; this revision has {}",
                    report.findings.len()
                ),
            )));
        };
        let card = crate::diagnostic_ui::card(finding);
        let Some((kind, _)) = card.repair else {
            return Some(Ok(envelope(
                json!({
                    "ok": false,
                    "reason": format!("AD has no automatic repair for {}: it is for the Surgeon (full card: finding_card)", card.code),
                    "rule": card.code,
                    "surgeon": true,
                }),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            )));
        };
        if !kind.allowed_on(document) {
            let reason = document.require_editable().err().map_or_else(
                || "this repair is not allowed on this model".into(),
                |e| e.to_string(),
            );
            return Some(Ok(envelope(
                declined(reason),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            )));
        }
        if self.pending_preview.is_some() && self.agent_preview.is_none() {
            return Some(Err(Error::new(
                Code::Busy,
                "the owner has a repair preview open; ask the owner or wait",
            )));
        }
        let mesh = finding.mesh;
        self.pending_preview = None;
        self.agent_preview = None;
        self.edit_note = None;
        if !self.request_edit(EditKind::from_repair(mesh, kind)) {
            let reason = self
                .edit_note
                .take()
                .unwrap_or_else(|| "AD did not start the repair".into());
            return Some(Ok(envelope(
                declined(reason),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            )));
        }
        self.agent_edit = Some(Pending {
            conn,
            id: id.clone(),
            tool: call.tool,
            key,
            warnings: call.warnings,
            finding: Some(index),
        });
        None
    }

    fn agent_apply(&mut self, call: &Call, key: Option<String>) -> Result<Value, Error> {
        let wanted = call
            .arguments
            .get("preview")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(preview) = self.agent_preview.as_ref().filter(|p| p.id == wanted) else {
            return Err(Error::new(
                Code::NotFound,
                format!("no preview {wanted:?}; prepare one with repair_preview"),
            ));
        };
        let open = self
            .pending_preview
            .as_ref()
            .and_then(EditCandidate::info)
            .is_some_and(|i| i.mesh == preview.mesh && i.kind == preview.kind);
        if !open {
            self.agent_preview = None;
            return Err(Error::new(
                Code::NotFound,
                "that preview was closed (the owner applied or cancelled it, or another edit replaced it); prepare a new one",
            ));
        }
        let snapshot = self.agent_snapshot();
        if snapshot != Some((preview.document, preview.revision)) {
            self.agent_preview = None;
            return Err(Error::new(
                Code::StaleRevision,
                "the model changed since the preview; prepare a new one",
            )
            .with("revision", json!(snapshot.map(|s| s.1))));
        }
        let (mesh, kind) = (preview.mesh, preview.kind);
        self.agent_preview = None;
        self.last_publish = None;
        self.edit_actor = self.agent_actor();
        let applied = self.apply_preview();
        self.edit_actor = history::Actor::Owner;
        if let Err(error) = applied {
            return Err(Error::new(Code::Internal, error.to_string()));
        }
        let content = match self.last_publish.take() {
            Some(Ok(revision)) => {
                let left = self
                    .current
                    .as_ref()
                    .and_then(|a| a.diagnostics().as_ref().ok())
                    .map(|r| edits::findings_in_mesh(r, mesh, kind));
                eprintln!(
                    "agent_applied rule={} mesh={} revision={revision}",
                    edits::repair_label(kind),
                    mesh.0
                );
                json!({
                    "ok": true,
                    "revision": revision,
                    "rule": edits::repair_label(kind),
                    "primitive": mesh.0,
                    "left_in_primitive": left,
                    "history": self.agent_actor().key(),
                    "undo": "edit_undo reverts this step",
                })
            }
            Some(Err(reason)) => declined(reason),
            None => declined("AD did not publish the repair"),
        };
        let answer = envelope(content, self.agent_snapshot(), &call.warnings, &[]);
        if answer["content"]["ok"] == true {
            self.remember_key(key, &answer);
        }
        Ok(answer)
    }

    fn agent_discard(&mut self, call: &Call) -> Result<Value, Error> {
        let wanted = call
            .arguments
            .get("preview")
            .and_then(Value::as_str)
            .unwrap_or("");
        if self.agent_preview.as_ref().is_none_or(|p| p.id != wanted) {
            return Err(Error::new(
                Code::NotFound,
                format!("no open preview {wanted:?}"),
            ));
        }
        self.agent_preview = None;
        if self.pending_preview.take().is_some() {
            self.ui
                .set_status("Предпросмотр агента закрыт; модель не изменена", false);
        }
        Ok(envelope(
            json!({"ok": true}),
            self.agent_snapshot(),
            &call.warnings,
            &[],
        ))
    }

    fn agent_history_step(
        &mut self,
        conn: u64,
        id: &Id,
        call: Call,
        key: Option<String>,
    ) -> Option<Result<Value, Error>> {
        let undo = call.tool == "edit_undo";
        let possible = self.current.as_ref().is_some_and(|a| {
            if undo {
                a.session.can_undo()
            } else {
                a.session.can_redo()
            }
        });
        if !possible {
            return Some(Ok(envelope(
                declined(if undo {
                    "nothing to undo"
                } else {
                    "nothing to redo"
                }),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            )));
        }
        self.last_publish = None;
        self.edit_note = None;
        self.edit_actor = self.agent_actor();
        self.request_history(if undo { EditKind::Undo } else { EditKind::Redo });
        if !self.editing {
            self.edit_actor = history::Actor::Owner;
            let reason = self
                .edit_note
                .take()
                .unwrap_or_else(|| "AD did not start it".into());
            return Some(Ok(envelope(
                declined(reason),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            )));
        }
        self.agent_edit = Some(Pending {
            conn,
            id: id.clone(),
            tool: call.tool,
            key,
            warnings: call.warnings,
            finding: None,
        });
        None
    }

    fn agent_queue_start(&mut self, conn: u64, call: &Call) -> Result<Value, Error> {
        self.agent_preview = None;
        self.start_queue();
        if !self
            .queue
            .as_ref()
            .is_some_and(crate::queue::Queue::running)
        {
            return Ok(envelope(
                declined("AD did not start the repair queue"),
                self.agent_snapshot(),
                &call.warnings,
                &[],
            ));
        }
        self.agent_task_seq += 1;
        let task = format!("queue-{}", self.agent_task_seq);
        self.agent_queue = Some((conn, task.clone(), self.agent_actor()));
        eprintln!("agent_queue task={task}");
        Ok(envelope(
            json!({"task": task, "started": true, "note": "each step is a checked repair and its own Undo entry; task/finished brings the summary"}),
            self.agent_snapshot(),
            &call.warnings,
            &[],
        ))
    }

    /// Answers the agent's edit once it ended; `task/finished` for its queue.
    pub(crate) fn advance_agent_edits(&mut self) {
        if self.agent_edit.is_some() && !self.editing {
            let pending = self.agent_edit.take().expect("checked above");
            self.edit_actor = history::Actor::Owner;
            let snapshot = self.agent_snapshot();
            let mut uncertainty = Vec::new();
            let content = if pending.tool == "repair_preview" {
                match self.pending_preview.as_ref().and_then(EditCandidate::info) {
                    Some(info) => {
                        self.agent_preview_seq += 1;
                        let id = format!("p{}", self.agent_preview_seq);
                        if let Some((document, revision)) = snapshot {
                            self.agent_preview = Some(Preview {
                                id: id.clone(),
                                document,
                                revision,
                                mesh: info.mesh,
                                kind: info.kind,
                            });
                        }
                        if !info.complete {
                            uncertainty.push(
                                "the check after the repair is not complete (a limit was reached)"
                                    .into(),
                            );
                        }
                        json!({
                            "ok": true,
                            "preview": id,
                            "finding": pending.finding,
                            "rule": edits::repair_label(info.kind),
                            "primitive": info.mesh.0,
                            "triangles": {"before": info.before, "after": info.after},
                            "vertices": {"before": info.vertices_before, "after": info.vertices_after},
                            "normals_changed": info.changed_normals,
                            "boundary_edges": info.boundary_edges.map(|(b, a)| json!({"before": b, "after": a})),
                            "references": info.references,
                            "left_after": info.target_left,
                            "checked_completely": info.complete,
                            "appended_bytes_on_save": info.appended_bytes,
                            "next": "repair_apply with this preview id (the owner sees the same preview and may apply or cancel it)",
                        })
                    }
                    None => declined(
                        self.edit_note
                            .take()
                            .unwrap_or_else(|| "no preview was produced".into()),
                    ),
                }
            } else {
                match self.last_publish.take() {
                    Some(Ok(revision)) => {
                        json!({"ok": true, "revision": revision, "history": self.agent_actor().key()})
                    }
                    Some(Err(reason)) => declined(reason),
                    None => declined(
                        self.edit_note
                            .take()
                            .unwrap_or_else(|| "the step was not published".into()),
                    ),
                }
            };
            let answer = envelope(content, snapshot, &pending.warnings, &uncertainty);
            eprintln!(
                "agent_edit_done tool={} ok={}",
                pending.tool, answer["content"]["ok"]
            );
            if pending.tool != "repair_preview" && answer["content"]["ok"] == true {
                self.remember_key(pending.key.clone(), &answer);
            }
            if let Some(channel) = self.agent.as_ref() {
                channel.send(
                    pending.conn,
                    ad_agent::session::answer(&pending.id, Ok(answer)),
                );
            }
        }
        let queue_over =
            self.agent_queue.is_some() && self.queue.as_ref().is_none_or(|q| !q.running());
        if queue_over && let Some((conn, task, _)) = self.agent_queue.take() {
            let summary = self.queue.as_ref().map(|q| {
                json!({
                    "done": q.done.iter().map(|(m, k)| json!({"rule": edits::repair_label(*k), "primitive": m.0})).collect::<Vec<_>>(),
                    "skipped": q.skipped.iter().map(|(m, k, why)| json!({"rule": edits::repair_label(*k), "primitive": m.0, "reason": why})).collect::<Vec<_>>(),
                    "stopped": q.stop,
                })
            });
            eprintln!("agent_task_finished task={task} ok={}", summary.is_some());
            if let Some(channel) = self.agent.as_ref() {
                channel.send(
                    conn,
                    ad_agent::rpc::notification(
                        "task/finished",
                        json!({
                            "task": task,
                            "ok": summary.as_ref().is_some_and(|s| s["stopped"].is_null()),
                            "queue": summary,
                            "document": self.agent_snapshot().map(|s| s.0),
                            "revision": self.agent_snapshot().map(|s| s.1),
                        }),
                    ),
                );
            }
        }
    }

    /// `document/changed` to the connected agent when the shown model or its
    /// revision changes (by the owner or by an agent).
    pub(crate) fn announce_document_change(&mut self) {
        let Some(conn) = self.agent_conn.as_ref().map(|c| c.0) else {
            self.agent_seen = None;
            return;
        };
        let now = self.agent_snapshot();
        if now == self.agent_seen {
            return;
        }
        let first = self.agent_seen.is_none();
        self.agent_seen = now;
        if first {
            return;
        }
        if let (Some((document, revision)), Some(channel)) = (now, self.agent.as_ref()) {
            let name = self
                .current
                .as_ref()
                .map(|a| a.document().name().to_owned());
            channel.send(
                conn,
                ad_agent::rpc::notification(
                    "document/changed",
                    json!({"document": document, "revision": revision, "name": name}),
                ),
            );
        }
    }
}

/// A Surgeon handoff being written in the background.
pub struct HandoffJob {
    conn: u64,
    task: String,
    thread: std::thread::JoinHandle<ad_document::AssetResult<crate::handoff::Handed>>,
    cancel: ad_document::Cancellation,
}
impl HandoffJob {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl App {
    /// `surgeon_handoff`: starts writing the handoff folder; the answer is
    /// the task, `handoff/ready` and `task/finished` follow.
    pub(crate) fn agent_handoff_start(&mut self, conn: u64, call: &Call) -> Result<Value, Error> {
        use crate::handoff;
        if self.agent_handoff.is_some() {
            return Err(Error::new(
                Code::Busy,
                "a handoff is being written; wait for handoff/ready",
            ));
        }
        let Some(asset) = self.current.as_ref() else {
            return Err(Error::new(Code::UnknownDocument, "AD shows no model"));
        };
        let document = asset.document();
        if let Some(expected) = call.expected_revision
            && expected != document.revision()
        {
            return Err(Error::new(
                Code::StaleRevision,
                format!(
                    "the model is at revision {}, not {expected}",
                    document.revision()
                ),
            )
            .with("revision", json!(document.revision())));
        }
        let report = match asset.diagnostics() {
            Ok(report) if report.matches(document) => report,
            _ => {
                return Err(Error::new(
                    Code::NotScanned,
                    "the analysis of this revision is not ready",
                ));
            }
        };
        let mut warnings = call.warnings.clone();
        let findings = match call.arguments.get("findings").and_then(Value::as_array) {
            None => None,
            Some(list) => {
                let mut keys = Vec::new();
                for item in list {
                    let Some(index) = item.as_u64() else {
                        return Err(Error::new(
                            Code::InvalidParams,
                            "findings must be finding indices",
                        )
                        .with("argument", json!("findings")));
                    };
                    let Some(finding) = report.findings.get(index as usize) else {
                        return Err(Error::new(
                            Code::NotFound,
                            format!(
                                "no finding {index}; this revision has {}",
                                report.findings.len()
                            ),
                        ));
                    };
                    if handoff::repairable(finding, document) {
                        warnings.push(format!("finding {index} can be repaired in AD (repair_preview); it is handed over as asked"));
                    }
                    keys.push(crate::scan::FindingKey::of(finding));
                }
                Some(keys)
            }
        };
        let mut note = call
            .arguments
            .get("note")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if note.chars().count() > handoff::NOTE {
            note = note.chars().take(handoff::NOTE).collect();
            warnings.push(format!("note cut to {} characters", handoff::NOTE));
        }
        let pictures = call
            .arguments
            .get("pictures")
            .and_then(Value::as_u64)
            .unwrap_or(handoff::PICTURES) as usize;
        let Some(root) = crate::data_dir::root() else {
            return Err(Error::new(
                Code::Internal,
                "AD has no data folder to write the handoff to",
            ));
        };
        self.agent_task_seq += 1;
        let id = format!("{}-{}", crate::history::now(), self.agent_task_seq);
        let task = format!("handoff-{}", self.agent_task_seq);
        let folder = root.join("agent").join("handoff").join(&id);
        let (source_path, unsaved) = if self.parked.is_none() {
            (self.working_path.clone(), self.is_dirty())
        } else {
            (
                self.compare
                    .shown
                    .and_then(|s| self.compare.slots.get(s)?.as_ref()?.path.clone()),
                false,
            )
        };
        let input = handoff::Input {
            session: asset.session.clone(),
            scene: asset.snapshot().clone(),
            findings,
            note,
            agent: self.agent_actor().key(),
            id: id.clone(),
            folder: folder.clone(),
            source_path,
            unsaved,
            pictures,
            color: self.ui.focus_color,
            run: u64::from(std::process::id()),
        };
        let cancel = ad_document::Cancellation::default();
        let job_cancel = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("ad-handoff".into())
            .spawn(move || handoff::run(&input, &job_cancel))
            .map_err(|e| Error::new(Code::Internal, format!("the handoff did not start: {e}")))?;
        self.agent_handoff = Some(HandoffJob {
            conn,
            task: task.clone(),
            thread,
            cancel,
        });
        eprintln!("agent_handoff_started task={task} id={id}");
        Ok(envelope(
            json!({"task": task, "id": id, "folder": folder.display().to_string(), "started": true}),
            self.agent_snapshot(),
            &warnings,
            &[],
        ))
    }

    /// `handoff/ready` and `task/finished` once the folder is written.
    pub(crate) fn advance_agent_handoff(&mut self) {
        if !self
            .agent_handoff
            .as_ref()
            .is_some_and(|j| j.thread.is_finished())
        {
            return;
        }
        let Some(job) = self.agent_handoff.take() else {
            return;
        };
        let result = job.thread.join().unwrap_or_else(|_| {
            Err(ad_document::AssetError::new(
                ad_document::ErrorCode::Io,
                "the handoff job panicked",
            ))
        });
        let messages = match result {
            Ok(handed) => {
                eprintln!(
                    "agent_handoff_ready id={} findings={} pictures={} exported={} ms={}",
                    handed.id, handed.findings, handed.pictures, handed.exported, handed.millis
                );
                self.ui.set_status(
                    format!(
                        "Агент передал Хирургу находок: {} · {}",
                        handed.findings,
                        handed.folder.display()
                    ),
                    false,
                );
                let ready = json!({
                    "id": handed.id,
                    "to": "surgeon",
                    "folder": handed.folder.display().to_string(),
                    "manifest": handed.manifest.display().to_string(),
                    "findings": handed.findings,
                    "pictures": handed.pictures,
                    "model": handed.model,
                    "exported": handed.exported,
                });
                vec![
                    ad_agent::rpc::notification("handoff/ready", ready.clone()),
                    ad_agent::rpc::notification(
                        "task/finished",
                        json!({"task": job.task, "ok": true, "handoff": ready}),
                    ),
                ]
            }
            Err(error) => {
                eprintln!("agent_handoff_failed task={} error={error}", job.task);
                vec![ad_agent::rpc::notification(
                    "task/finished",
                    json!({"task": job.task, "ok": false, "reason": error.to_string()}),
                )]
            }
        };
        if let Some(channel) = self.agent.as_ref() {
            for message in messages {
                channel.send(job.conn, message);
            }
        }
    }
}

/// The Surgeon handoff tool (kind Handoff: «Передача Хирургу»).
pub fn handoff_tool() -> ad_agent::tools::Tool {
    ad_agent::tools::Tool {
        name: "surgeon_handoff".into(),
        title: "Передача Хирургу".into(),
        description: "Hands what AD cannot repair to the Surgeon (Blender): writes data\\agent\\handoff\\<id>\\ with manifest.json (ad.handoff/1), the ad.card/1 cards and their text, pictures of where each finding is, and the model as AD shows it (a verified copy; the owner's file is not touched). Answers at once with a task; handoff/ready (for ConHub to route) and task/finished follow.".into(),
        kind: ad_agent::tools::Kind::Handoff,
        input_schema: json!({
            "type": "object",
            "properties": {
                "findings": {"type": "array", "items": {"type": "integer", "minimum": 0}, "description": "Finding indices from findings_list; default: every finding AD cannot repair."},
                "note": {"type": "string", "description": "The agent's description of the problem for the Surgeon."},
                "pictures": {"type": "integer", "minimum": 0, "maximum": crate::handoff::MAX_PICTURES, "default": crate::handoff::PICTURES}
            }
        }),
    }
}

/// The edit tools for the registry (kind Edit: the owner's «Правки»).
pub fn tools() -> Vec<ad_agent::tools::Tool> {
    use ad_agent::tools::{Kind, Tool};
    let tool = |name: &str, title: &str, description: &str, schema: Value| Tool {
        name: name.into(),
        title: title.into(),
        description: description.into(),
        kind: Kind::Edit,
        input_schema: schema,
    };
    let preview = json!({
        "type": "object",
        "properties": {"preview": {"type": "string", "description": "The id repair_preview gave."}},
        "required": ["preview"]
    });
    vec![
        tool(
            "repair_preview",
            "Предпросмотр ремонта",
            "Computes and checks AD's own repair of one finding (index from findings_list) without changing the model; the owner sees the same preview. Answers when ready: the counts before/after, what is left, and a preview id. A finding AD cannot repair answers surgeon: true.",
            json!({
                "type": "object",
                "properties": {"index": {"type": "integer", "minimum": 0}},
                "required": ["index"]
            }),
        ),
        tool(
            "repair_apply",
            "Применить",
            "Publishes the agent's open preview exactly like the owner's «Применить»: one Undo step, one history line for agent:<name>. Refused if the model changed since the preview. Give key to make a repeat apply once. The file is not saved.",
            preview.clone(),
        ),
        tool(
            "repair_discard",
            "Отменить предпросмотр",
            "Closes the agent's open preview; the model is not changed.",
            preview,
        ),
        tool(
            "edit_undo",
            "Отменить правку",
            "The owner's Undo: reverts the last published step (whoever made it). Answers when done.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "edit_redo",
            "Повторить правку",
            "The owner's Redo. Answers when done.",
            json!({"type": "object", "properties": {}}),
        ),
        tool(
            "queue_apply",
            "Очередь ремонтов",
            "Runs AD's safe repair queue: every repairable finding, one checked step and one Undo entry each; refused steps are skipped with their reason. Answers at once with a task id; task/finished brings what was done and skipped.",
            json!({"type": "object", "properties": {}}),
        ),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn edit_tools_register_under_the_edit_switch() {
        let tools = super::tools();
        assert_eq!(tools.len(), 6);
        assert!(tools.iter().all(|t| t.kind == ad_agent::tools::Kind::Edit));
        let registry = crate::agent::registry();
        for t in &tools {
            assert!(registry.get(&t.name).is_some(), "{} registered", t.name);
        }
        assert_eq!(
            crate::agent::Switches::label(ad_agent::tools::Kind::Edit),
            "Правки"
        );
    }
}
