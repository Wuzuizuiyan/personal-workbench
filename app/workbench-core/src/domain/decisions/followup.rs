//! Local follow-up facts are appended beside the synchronized decision.
//! Read live task attributes in the same statement as the decision. In
//! particular an old reference never reveals a task moved to another project.
use super::{get, resolve_action, spawned_task, ResolvedDecision, DECIDED, PENDING};
use crate::db::Context;
use crate::domain::model::{Decision, DecisionFollowup, DecisionHold};
use crate::domain::{todos, validation};
use anyhow::Result;
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

pub(super) const SELECT: &str = "SELECT * FROM (
    SELECT d.*, COALESCE(f.revision,0) AS followup_revision, f.kind AS followup_kind,
           f.reason,f.owner,f.trigger_condition,f.rule_ref,f.version,f.activation_evidence,f.evidence,
           t.id AS todo_id,t.title AS todo_title,t.status AS todo_status,
           CASE WHEN f.kind='task' THEN f.operation='resolve' AND t.id IS NOT NULL END AS action_unchanged
    FROM decisions d
    LEFT JOIN decision_followups f ON f.decision_id=d.id AND f.revision=(
        SELECT MAX(last.revision) FROM decision_followups last WHERE last.decision_id=d.id)
    LEFT JOIN todos t ON t.id=f.todo_id AND t.project_id IS d.project_id AND t.deleted=0
)";

pub(super) fn projection(
    r: &Row<'_>,
) -> rusqlite::Result<(Option<DecisionFollowup>, Option<DecisionHold>)> {
    let status: String = r.get("status")?;
    if status == PENDING {
        let hold = if let Some(reason) = r.get::<_, Option<String>>("reason")? {
            Some(DecisionHold {
                reason,
                owner: r.get("owner")?,
                trigger: r.get("trigger_condition")?,
            })
        } else {
            None
        };
        return Ok((None, hold));
    }
    let Some(kind) = r.get::<_, Option<String>>("followup_kind")? else {
        return Ok((None, None));
    };
    if status != DECIDED {
        return Ok((None, None));
    }
    let todo_status: Option<String> = r.get("todo_status")?;
    let version: Option<String> = r.get("version")?;
    let mut evidence: Option<String> = r.get("evidence")?;
    let state = match kind.as_str() {
        "record" => "recorded",
        "rule" if version.is_some() => "applying",
        "task" | "current" if matches!(todo_status.as_deref(), Some("doing" | "done")) => {
            "applying"
        }
        _ => "pending",
    };
    if state != "applying" || (kind == "task" && todo_status.as_deref() != Some("done")) {
        evidence = None;
    }
    let value = DecisionFollowup {
        kind,
        state: if evidence.is_some() {
            "verified"
        } else {
            state
        }
        .to_owned(),
        todo_id: r.get("todo_id")?,
        todo_title: r.get("todo_title")?,
        todo_status,
        action_unchanged: r.get("action_unchanged")?,
        rule_ref: r.get("rule_ref")?,
        version,
        activation_evidence: r.get("activation_evidence")?,
        evidence,
    };
    Ok((Some(value), None))
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FollowupInput {
    Record {},
    Current { todo_id: String },
    Task { todo_id: Option<String> },
    Rule { rule_ref: String },
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FollowupUpdate {
    Defer {
        expected_revision: i64,
        reason: String,
        owner: String,
        trigger: String,
    },
    Resume {
        expected_revision: i64,
    },
    Verify {
        expected_revision: i64,
        evidence: String,
        version: Option<String>,
    },
    // The MCP schema must never advertise desktop-only attestation.
    #[schemars(skip)]
    ActivateRule {
        expected_revision: i64,
        version: String,
        evidence: String,
    },
}

#[derive(Debug, Default)]
pub struct DecisionAction {
    pub resolution: Option<String>,
    pub spawn_todo: Option<bool>,
    pub todo_title: Option<String>,
    pub followup: Option<FollowupInput>,
    pub update: Option<FollowupUpdate>,
}

// Chosen by the host. There is no authority switch in the input DTO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryPoint {
    Mcp,
    MainWindow,
}

pub fn submit(
    ctx: &Context<'_>,
    id: &str,
    p: DecisionAction,
    caller: EntryPoint,
) -> Result<ResolvedDecision> {
    if let Some(update) = p.update {
        if p.resolution.is_some()
            || p.spawn_todo.is_some()
            || p.todo_title.is_some()
            || p.followup.is_some()
        {
            return Err(validation(
                "暂留、恢复或核实请单独提交 id 和 update，不可同时落定或派生任务",
            ));
        }
        if matches!(update, FollowupUpdate::ActivateRule { .. }) && caller != EntryPoint::MainWindow
        {
            return Err(validation("规则启用事实只能由本人在工作台主窗口核对登记"));
        }
        return ctx.write(|tx| apply_update(tx, id, update));
    }
    let spawn = p
        .spawn_todo
        .unwrap_or(caller == EntryPoint::Mcp && p.followup.is_none());
    resolve_action(
        ctx,
        id,
        p.resolution.as_deref().unwrap_or(""),
        spawn,
        p.todo_title.as_deref(),
        p.followup,
    )
}

fn required(value: &str, label: &str, max: usize) -> Result<String> {
    let s = value.trim();
    if s.is_empty() || s.contains('\0') || s.chars().nth(max).is_some() {
        return Err(validation(format!("{label}需填写 1 到 {max} 个字符")));
    }
    Ok(s.to_owned())
}

pub(super) struct Route {
    kind: &'static str,
    todo_id: Option<String>,
    rule_ref: Option<String>,
    request: Option<String>,
}

impl Route {
    pub(super) fn new(
        input: Option<FollowupInput>,
        spawn: bool,
        title: Option<&str>,
    ) -> Result<Self> {
        let request = input
            .as_ref()
            .map(|i| serde_json::to_string(&(i, spawn, title)))
            .transpose()?;
        let (kind, todo_id, rule_ref) = match input {
            None | Some(FollowupInput::Record {}) if !spawn => ("record", None, None),
            None | Some(FollowupInput::Task { todo_id: None }) if spawn => ("task", None, None),
            Some(FollowupInput::Task { todo_id: Some(id) }) if !spawn =>
                ("task", Some(required(&id, "已有行动编号", 128)?), None),
            Some(FollowupInput::Current { todo_id }) if !spawn =>
                ("current", Some(required(&todo_id, "当前工作编号", 128)?), None),
            Some(FollowupInput::Rule { rule_ref }) if !spawn =>
                ("rule", None, Some(required(&rule_ref, "规则或审校来源", 1000)?)),
            _ => return Err(validation("去向与派生参数不符。task 请指定已有 todo_id 或明确 spawn_todo=true，其他去向不能派生")),
        };
        Ok(Self {
            kind,
            todo_id,
            rule_ref,
            request,
        })
    }

    pub(super) fn explicit(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn validate_target(&self, c: &Connection, d: &Decision) -> Result<()> {
        if let Some(id) = &self.todo_id {
            let t = todos::get(c, id)?;
            if t.project_id != d.project_id {
                return Err(validation("关联行动须属于原决定的同一项目"));
            }
            if self.kind == "current" && t.done {
                return Err(validation("当前工作必须是尚未完成的待办"));
            }
        }
        Ok(())
    }

    pub(super) fn retry(
        &self,
        c: &Connection,
        d: Decision,
        resolution: &str,
        spawn: bool,
    ) -> Result<ResolvedDecision> {
        let conflict = || validation("该决定已落定，原结论或行动去向与请求不一致，请重新读取");
        let f = d.followup.as_ref().ok_or_else(conflict)?;
        let request: Option<String> = c.query_row(
            "SELECT request_json FROM decision_followups WHERE decision_id=? AND revision=?",
            params![d.id, d.followup_revision],
            |r| r.get(0),
        )?;
        if d.resolution.as_deref() != Some(resolution)
            || request != self.request
            || f.kind != self.kind
        {
            return Err(conflict());
        }
        let spawned_todo_id = if spawn {
            let original = spawned_task(c, &d.id)?.ok_or_else(conflict)?;
            if f.todo_id.as_ref() != Some(&original) {
                return Err(conflict());
            }
            Some(original)
        } else {
            if f.todo_id != self.todo_id || f.rule_ref != self.rule_ref {
                return Err(conflict());
            }
            None
        };
        Ok(ResolvedDecision {
            decision: d,
            spawned_todo_id,
        })
    }

    pub(super) fn record(&self, tx: &Context<'_>, id: &str, spawned: Option<&str>) -> Result<()> {
        tx.execute(
            "INSERT INTO decision_followups(decision_id,revision,operation,kind,todo_id,rule_ref,request_json,created_at)
             VALUES (?1,COALESCE((SELECT MAX(revision) FROM decision_followups WHERE decision_id=?1),0)+1,
                'resolve',?2,?3,?4,?5,?6)",
            params![id,self.kind,spawned.or(self.todo_id.as_deref()),self.rule_ref,self.request,tx.now_ts()],
        )?;
        Ok(())
    }
}

fn apply_update(tx: &Context<'_>, id: &str, op: FollowupUpdate) -> Result<ResolvedDecision> {
    let d = get(tx, id)?;
    let mut hold = None;
    let mut version = None;
    let mut activation = None;
    let mut evidence = None;
    let (action, expected, identical) = match op {
        FollowupUpdate::Defer {
            expected_revision,
            reason,
            owner,
            trigger,
        } => {
            super::ensure_pending(&d)?;
            hold = Some(DecisionHold {
                reason: required(&reason, "暂留理由", 1200)?,
                owner: required(&owner, "补充人", 200)?,
                trigger: required(&trigger, "再看条件", 1200)?,
            });
            ("defer", expected_revision, d.hold == hold)
        }
        FollowupUpdate::Resume { expected_revision } => {
            super::ensure_pending(&d)?;
            ("resume", expected_revision, d.hold.is_none())
        }
        FollowupUpdate::ActivateRule {
            expected_revision,
            version: raw,
            evidence: source,
        } => {
            let f = d
                .followup
                .as_ref()
                .filter(|f| f.kind == "rule")
                .ok_or_else(|| validation("仅已落定的规则修订可登记启用事实"))?;
            version = Some(required(&raw, "本人核对的已启用版本", 128)?);
            activation = Some(required(&source, "本人核实的启用来源", 1800)?);
            let same = f.version == version && f.activation_evidence == activation;
            if f.version.is_some() && !same {
                return Err(validation(
                    "该规则已有启用依据，请保留原记录并另行登记新的修订",
                ));
            }
            ("activate_rule", expected_revision, same)
        }
        FollowupUpdate::Verify {
            expected_revision,
            version: requested,
            evidence: source,
        } => {
            let f = d
                .followup
                .as_ref()
                .ok_or_else(|| validation("当前没有可核实的行动"))?;
            match f.kind.as_str() {
                "task" if f.todo_status.as_deref() == Some("done") && requested.is_none() => {}
                "current"
                    if matches!(f.todo_status.as_deref(), Some("doing" | "done"))
                        && requested.is_none() => {}
                "rule"
                    if f.version.is_some()
                        && f.version == requested
                        && f.activation_evidence.is_some() =>
                {
                    version = f.version.clone();
                    activation = f.activation_evidence.clone();
                }
                "rule" => {
                    return Err(validation(
                        "请先由本人核对规则已启用，再按相同版本提供复验依据",
                    ))
                }
                "record" => return Err(validation("仅留结论的决定无需核实行动")),
                _ => return Err(validation(
                    "请核对本项目的行动状态。独立任务须已完成，当前工作须已开始，任务无需规则版本",
                )),
            }
            evidence = Some(required(&source, "实际复验依据", 1800)?);
            let same = f.evidence == evidence;
            if f.evidence.is_some() && !same {
                return Err(validation("已有不同的复验记录，请保留原依据"));
            }
            ("verify", expected_revision, same)
        }
    };
    let rev = d.followup_revision;
    if identical && rev > 0 && (expected == rev || expected == rev - 1) {
        let matched: bool = tx.query_row(
            "SELECT operation=?3 FROM decision_followups WHERE decision_id=?1 AND revision=?2",
            params![id, rev, action],
            |r| r.get(0),
        )?;
        if matched {
            return Ok(ResolvedDecision {
                decision: d,
                spawned_todo_id: None,
            });
        }
    }
    if rev != expected || identical {
        return Err(validation("决定的去向或暂留状态已变化，请先核对最新版本"));
    }
    let f = d.followup.as_ref();
    tx.execute(
        "INSERT INTO decision_followups(decision_id,revision,operation,kind,todo_id,rule_ref,request_json,
             version,activation_evidence,evidence,reason,owner,trigger_condition,created_at)
         VALUES (?1,?2+1,?3,?4,?5,?6,
             (SELECT request_json FROM decision_followups WHERE decision_id=?1 AND revision=?2),
             ?7,?8,?9,?10,?11,?12,?13)",
        params![id, rev, action, f.map(|f| &f.kind), f.and_then(|f| f.todo_id.as_ref()),
            f.and_then(|f| f.rule_ref.as_ref()), version, activation, evidence,
            hold.as_ref().map(|h| &h.reason), hold.as_ref().map(|h| &h.owner),
            hold.as_ref().map(|h| &h.trigger), tx.now_ts()],
    )?;
    Ok(ResolvedDecision {
        decision: get(tx, id)?,
        spawned_todo_id: None,
    })
}
