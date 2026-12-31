//! A local edit never calls the network. For public status only, record
//! intent before sending and consult a read-only receipt on reconnect.
use super::{changed, invalid, private, Client, Result, Session};
use private::Change;
use serde_json::Value;
use std::collections::HashSet;

// Validate before HTTP serialization. A renderer accidentally spreading a
// personal row into a public change must fail locally, not at the server.
pub(super) fn public_change(data: &Value) -> Result<()> {
    validate_change(data, false)
}
fn valid_id(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (1..=160).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
    })
}
pub(super) fn validate_change(data: &Value, agent: bool) -> Result<()> {
    let rejected = || super::err("input", "请核对团队操作及公开字段，不要附带个人记录");
    let fields: &[&str] = match data["op"].as_str() {
        Some("project_create") if !agent => &["title", "goal", "stage", "exit_criteria"],
        Some("project_update") => &[
            "project_id",
            "expected_version",
            "title",
            "goal",
            "stage",
            "exit_criteria",
            "reason",
        ],
        Some("board_create") => &[
            "project_id",
            "name",
            "color",
            "sort_order",
            "manual_progress",
        ],
        Some("board_update") => &[
            "board_id",
            "expected_version",
            "name",
            "color",
            "sort_order",
            "manual_progress",
        ],
        Some("board_delete") => &["board_id", "expected_version"],
        Some("phase_create") => &[
            "project_id",
            "title",
            "goal",
            "exit_criteria",
            "start_date",
            "end_date",
            "due_date",
        ],
        Some("phase_update") => &[
            "phase_id",
            "expected_version",
            "reason",
            "title",
            "goal",
            "exit_criteria",
            "start_date",
            "end_date",
            "due_date",
        ],
        Some("phase_activate") => &["phase_id", "expected_version", "project_version", "reason"],
        Some("milestone_create") => &[
            "project_id",
            "phase_id",
            "title",
            "owner_id",
            "acceptance",
            "target_date",
        ],
        Some("milestone_update") => &[
            "milestone_id",
            "expected_version",
            "phase_id",
            "title",
            "owner_id",
            "acceptance",
            "target_date",
        ],
        Some("milestone_finish") => &["milestone_id", "expected_version", "result"],
        Some("milestone_reopen") => &["milestone_id", "expected_version", "reason"],
        Some("task_create" | "task_batch_create") => &[
            "project_id",
            "title",
            "purpose",
            "acceptance",
            if data["op"] == "task_batch_create" {
                "assignee_ids"
            } else {
                "assignee_id"
            },
            "board_id",
            "depends_on",
            "due_date",
            "planned_start",
            "planned_end",
            "milestone_id",
        ],
        Some("task_update") => &[
            "task_id",
            "expected_version",
            "title",
            "purpose",
            "acceptance",
            "status",
            "depends_on",
            "board_id",
            "blocked_reason",
            "help_needed",
            "progress",
            "result",
            "due_date",
            "planned_start",
            "planned_end",
            "milestone_id",
        ],
        Some("assign") => &["task_id", "expected_version", "assignee_id"],
        Some("claim") => &["task_id", "expected_version"],
        Some("material_create") => &[
            "project_id",
            "task_id",
            "kind",
            "title",
            "body",
            "url",
            "scenario",
            "inputs",
            "outputs",
            "upload_id",
        ],
        Some("material_update") => &[
            "material_id",
            "expected_version",
            "title",
            "body",
            "url",
            "scenario",
            "inputs",
            "outputs",
            "upload_id",
            "flagged",
        ],
        Some("decision_apply") => &[
            "project_id",
            "project_version",
            "material_id",
            "expected_version",
            "exit_criteria",
            "tasks",
        ],
        Some("workflow_use") => &["material_id", "material_version", "task_id"],
        Some("workflow_outcome") => &["use_id", "outcome"],
        _ => return Err(rejected()),
    };
    if data["request_id"]
        .as_str()
        .is_none_or(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return Err(rejected());
    }
    let required: &[&str] = match data["op"].as_str() {
        Some("task_batch_create") => &[
            "project_id",
            "title",
            "purpose",
            "acceptance",
            "assignee_ids",
        ],
        Some("task_create") => &["project_id", "title", "purpose", "acceptance"],
        Some("task_update" | "claim") => &["task_id", "expected_version"],
        Some("assign") => &["task_id", "expected_version", "assignee_id"],
        Some("project_update") => &["project_id", "expected_version", "reason"],
        Some("board_create") => &["project_id", "name"],
        Some("board_update" | "board_delete") => &["board_id", "expected_version"],
        Some("phase_create") => &["project_id", "title", "goal", "exit_criteria"],
        Some("phase_update") => &["phase_id", "expected_version", "reason"],
        Some("phase_activate") => &["phase_id", "expected_version", "project_version", "reason"],
        Some("milestone_create") => &["project_id", "title", "owner_id", "acceptance"],
        Some("milestone_update") => &["milestone_id", "expected_version"],
        Some("milestone_finish") => &["milestone_id", "expected_version", "result"],
        Some("milestone_reopen") => &["milestone_id", "expected_version", "reason"],
        Some("decision_apply") => &[
            "project_id",
            "project_version",
            "material_id",
            "expected_version",
            "tasks",
        ],
        _ => &[],
    };
    if required.iter().any(|key| {
        data.get(*key).is_none() || data[*key].as_str().is_some_and(|s| s.trim().is_empty())
    }) {
        return Err(rejected());
    }
    for (start, end) in [("planned_start", "planned_end"), ("start_date", "end_date")] {
        if let (Some(s), Some(e)) = (data[start].as_str(), data[end].as_str()) {
            if s > e {
                return Err(rejected());
            }
        }
    }
    for (k, v) in data.as_object().ok_or_else(rejected)? {
        let key = k.as_str();
        if matches!(key, "op" | "request_id") {
            continue;
        }
        let valid = match key {
            "flagged" => v.is_boolean(),
            "task_id" if data["op"] == "material_create" => v.is_null() || valid_id(v),
            "tasks" => v.as_array().is_some_and(|items| {
                items.len() <= 32
                    && items.iter().all(|task| {
                        task.as_object().is_some_and(|obj| obj.len() == 3)
                            && valid_id(&task["task_id"])
                            && task["expected_version"].as_i64().is_some_and(|n| n > 0)
                            && task["acceptance"].is_string()
                    })
            }),
            "expected_version" | "material_version" | "project_version" => {
                v.as_i64().is_some_and(|version| version > 0)
            }
            "planned_start" | "planned_end" | "due_date" | "target_date" | "start_date"
            | "end_date" => {
                v.is_null()
                    || v.as_str().is_some_and(|s| {
                        s.len() == 10
                            && !s.starts_with("0000")
                            && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                                .is_ok_and(|d| d.to_string() == s)
                    })
            }
            "phase_id" if data["op"] == "milestone_create" || data["op"] == "milestone_update" => {
                v.is_null() || valid_id(v)
            }
            "milestone_id" | "board_id"
                if matches!(
                    data["op"].as_str(),
                    Some("task_create" | "task_batch_create" | "task_update")
                ) =>
            {
                v.is_null() || valid_id(v)
            }
            "assignee_id" => v.is_null() || valid_id(v),
            "assignee_ids" | "depends_on" => v.as_array().is_some_and(|items| {
                let mut seen = HashSet::new();
                let size = if key == "assignee_ids" {
                    1..=64
                } else {
                    0..=256
                };
                size.contains(&items.len())
                    && items.iter().all(|x| valid_id(x) && seen.insert(x.as_str()))
            }),
            "name" => v.as_str().is_some_and(|s| {
                !s.trim().is_empty() && s.chars().count() <= 80 && !s.chars().any(char::is_control)
            }),
            "sort_order" => v.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            "manual_progress" => v.is_null() || v.as_i64().is_some_and(|n| (0..=100).contains(&n)),
            "color" => v.as_str().is_some_and(|s| {
                s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
            }),
            "status" => matches!(v.as_str(), Some("todo" | "doing" | "done")),
            key if key.ends_with("_id") => valid_id(v),
            _ => v.is_string(),
        };
        let file =
            agent && fields.contains(&"upload_id") && matches!(key, "filename" | "content_base64");
        if !valid || (agent && key == "upload_id") || (!file && !fields.contains(&key)) {
            return Err(rejected());
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn all_scoped_team_changes_share_the_public_validator() {
    use serde_json::json;
    // Real public inputs go through *both* client paths. Server role, project,
    // version, retry and revocation checks remain in team-server.
    let mut changes = vec![
        json!({"op":"project_update","project_id":"p","expected_version":1,"reason":"说明","title":"名称"}),
        json!({"op":"task_create","project_id":"p","title":"名称","purpose":"目的","acceptance":"验收","due_date":"2025-01-01"}),
        json!({"op":"task_batch_create","project_id":"p","title":"名称","purpose":"目的","acceptance":"验收","assignee_ids":["one","two"]}),
        json!({"op":"task_update","task_id":"t","expected_version":1,"status":"doing","progress":"进度","planned_start":"2025-01-01","planned_end":"2025-01-02"}),
        json!({"op":"claim","task_id":"t","expected_version":1}),
        json!({"op":"assign","task_id":"t","expected_version":1,"assignee_id":null}),
        json!({"op":"board_create","project_id":"p","name":"板块"}),
        json!({"op":"board_update","board_id":"b","expected_version":1,"manual_progress":null}),
        json!({"op":"board_delete","board_id":"b","expected_version":1}),
        json!({"op":"phase_create","project_id":"p","title":"阶段","goal":"测试","exit_criteria":"通过"}),
        json!({"op":"phase_update","phase_id":"s","expected_version":1,"reason":"更改","title":"调整"}),
        json!({"op":"phase_activate","phase_id":"s","expected_version":1,"project_version":1,"reason":"切换"}),
        json!({"op":"milestone_create","project_id":"p","title":"里程碑","owner_id":"owner","acceptance":"验收"}),
        json!({"op":"milestone_update","milestone_id":"m","expected_version":1,"target_date":"2025-01-02"}),
        json!({"op":"milestone_finish","milestone_id":"m","expected_version":1,"result":"结果"}),
        json!({"op":"milestone_reopen","milestone_id":"m","expected_version":1,"reason":"重开"}),
        json!({"op":"material_create","project_id":"p","title":"资料","kind":"resource","body":"内容"}),
        json!({"op":"material_update","material_id":"f","expected_version":1,"flagged":true}),
        json!({"op":"decision_apply","project_id":"p","project_version":1,"material_id":"m","expected_version":1,
            "tasks":[{"task_id":"t","expected_version":1,"acceptance":"验收"}]}),
        json!({"op":"workflow_use","task_id":"t","material_id":"m","material_version":1}),
        json!({"op":"workflow_outcome","use_id":"u","outcome":"结果"}),
    ];
    for change in &mut changes {
        change["request_id"] = json!(uuid::Uuid::new_v4().to_string());
        for agent in [false, true] {
            assert!(validate_change(change, agent).is_ok(), "{agent}: {change}");
            let mut extra = change.clone();
            extra["private"] = json!({"note":"私有内容"});
            assert!(validate_change(&extra, agent).is_err());
            extra.as_object_mut().unwrap().remove("private");
            extra.as_object_mut().unwrap().remove("request_id");
            assert!(validate_change(&extra, agent).is_err());
        }
    }
    let create = json!({"op":"project_create","title":"新项目","request_id":uuid::Uuid::new_v4().to_string()});
    assert!(public_change(&create).is_ok());
    assert!(validate_change(&create, true).is_err());
}

impl Client {
    pub(super) fn local<T>(
        &self,
        epoch: &str,
        work: impl FnOnce(&rusqlite::Transaction<'_>, &Session) -> Result<T>,
    ) -> Result<T> {
        // No await while holding a vault guard. Check the OS identity again
        // before releasing the response, including after a busy SQLite lock.
        let mut vault = self.lock()?;
        let s = Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
        let root = self.private_dir.as_deref().ok_or_else(private::error)?;
        let result = private::transaction(root, &s, work)?;
        Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
        Ok(result)
    }
    pub(super) async fn refresh_personal(&self, epoch: &str) -> Result<Value> {
        let queued = self.local(epoch, private::outstanding)?;
        let mut confirmed = HashSet::new();
        // A matching status alone cannot prove who delivered the change.
        for q in queued {
            if q.state == "sent" {
                continue;
            }
            let receipt = self.member(epoch, "receipt", Some(&q.body())).await;
            let data = match receipt {
                Ok(r) => r,
                Err(e) if e.code == "conflict" => {
                    self.local(epoch, |tx, _| private::set_state(tx, &q, "conflict"))?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            match data["found"].as_bool() {
                Some(true) => {
                    q.check_receipt(&data["receipt"])?;
                    confirmed.insert(q.id);
                }
                Some(false) => {}
                None => return Err(invalid()),
            }
        }
        let data = self.member(epoch, "snapshot", None).await?;
        self.local(epoch, |tx, s| private::refresh(tx, s, &data, &confirmed))?;
        Ok(data)
    }
    pub(super) async fn deliver(&self, epoch: &str, q: &Change) -> Result<()> {
        let reply = self.member(epoch, "change", Some(&q.body())).await;
        match reply {
            Ok(receipt) => {
                q.check_receipt(&receipt)?;
                self.local(epoch, |tx, _| private::set_state(tx, q, "sent"))
            }
            Err(e) if matches!(e.code, "offline" | "unavailable") => Ok(()),
            Err(e) if e.code == "forbidden" => {
                self.forget(epoch)?;
                Err(e)
            }
            Err(e) if matches!(e.code, "conflict" | "input" | "missing") => {
                self.local(epoch, |tx, _| private::set_state(tx, q, "conflict"))?;
                Err(e)
            }
            Err(e) => Err(e),
        }
    }
    pub(super) async fn retry_personal(
        &self,
        epoch: &str,
        p: &str,
        t: &str,
        id: &str,
    ) -> Result<Value> {
        let load = || {
            self.local(epoch, |tx, s| {
                let q = private::lookup(tx, s, p, t, id)?;
                if q.epoch != private::epoch(s) {
                    return Err(changed());
                }
                if q.state == "discarded" {
                    return Err(private::conflict());
                }
                Ok(q)
            })
        };
        load()?;
        self.refresh_personal(epoch).await?;
        let q = load()?;
        match q.state.as_str() {
            "pending" => self.deliver(epoch, &q).await?,
            "confirmed" => {}
            _ => return Err(private::conflict()),
        }
        self.local(epoch, private::view)
    }
}
