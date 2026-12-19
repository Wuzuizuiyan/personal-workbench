//! Pairing and incremental pull reason over the same typed relationships.
//! Index only the keys needed for conflict detection, not full record bodies.
use super::super::records::{base, collect, Key, Record};
use crate::domain::{decisions, relations::Reference};
use anyhow::{Context, Result};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Plan {
    pub related: BTreeMap<Key, &'static str>,
    // Never-published tombstones with an absent foreign key target have no
    // server-side deletion to carry out. Keep them private across re-pairing.
    pub private: BTreeSet<Key>,
    pub children: BTreeMap<String, String>,
    pub uncertain_origin: bool,
}

impl Plan {
    pub fn child(&self, key: &Key) -> Option<&str> {
        if key.0 == "decisions" {
            self.children.get(&key.1).map(String::as_str)
        } else {
            None
        }
    }
}

struct Local {
    deleted: bool,
    unconfirmed: bool,
    decided: bool,
}

#[derive(Default)]
struct Index {
    items: BTreeMap<Key, Local>,
    dependents: BTreeMap<Key, Vec<(Key, Reference)>>,
    conversions: BTreeMap<String, Vec<Key>>,
}

impl Index {
    fn build(rows: &[Record], snapshot: bool) -> Result<Self> {
        let mut index = Self::default();
        for row in rows {
            let key = row.key()?;
            let deleted = row.row["deleted"] == 1;
            let is_decision = row.kind == "decisions" && !deleted;
            if is_decision {
                if let Some(note) = row.row["source_note_id"].as_str() {
                    index
                        .conversions
                        .entry(note.to_owned())
                        .or_default()
                        .push(key.clone());
                }
            }
            for (parent, role) in row.parents() {
                index
                    .dependents
                    .entry(parent)
                    .or_default()
                    .push((key.clone(), role));
            }
            index.items.insert(
                key,
                Local {
                    deleted,
                    unconfirmed: snapshot || row.rev == 0,
                    decided: is_decision && row.row["status"] == "decided",
                },
            );
        }
        Ok(index)
    }

    fn unpublished(&self, key: &Key, remote: &BTreeSet<Key>) -> bool {
        !remote.contains(key) && self.items.get(key).is_some_and(|m| m.unconfirmed)
    }

    /// A published tombstone still satisfies SQL foreign keys. Both incoming
    /// deletions and rollback to a deleted baseline affect only live children
    /// that require this owner.
    fn active_children(&self, parent: &Key) -> impl Iterator<Item = &Key> {
        self.dependents
            .get(parent)
            .into_iter()
            .flatten()
            .filter_map(|(child, role)| {
                (*role == Reference::Owner && !self.items[child].deleted).then_some(child)
            })
    }

    fn plan(&self, c: &Connection, rows: &[Record]) -> Result<Plan> {
        let mut plan = Plan::default();
        if self.items.is_empty() || rows.is_empty() {
            return Ok(plan);
        }
        let mut remote = BTreeSet::new();
        for row in rows {
            let key = row.key()?;
            if row.row["deleted"] == 1 {
                for child in self.active_children(&key) {
                    plan.related.insert(child.clone(), "上下级记录同时变化");
                }
            } else {
                for (parent, role) in row.parents() {
                    if role == Reference::Owner
                        && self.items.get(&parent).is_some_and(|m| m.deleted)
                    {
                        plan.related.insert(parent, "上下级记录同时变化");
                    }
                }
                if row.kind == "decisions" {
                    if let Some(peers) = row.row["source_note_id"]
                        .as_str()
                        .and_then(|n| self.conversions.get(n))
                    {
                        for peer in peers.iter().filter(|p| *p != &key) {
                            plan.related
                                .insert(peer.clone(), "同一随手记已在另一端转化");
                        }
                    }
                }
            }
            remote.insert(key);
        }
        self.expand_quarantine(c, &mut plan, &remote)?;
        self.attach_tasks(c, &mut plan, &remote)?;
        Ok(plan)
    }

    /// Follow deletions in both directions until the entire affected set is held.
    /// Restoring a child's baseline can reintroduce an owner the local edit removed.
    fn expand_quarantine(
        &self,
        c: &Connection,
        plan: &mut Plan,
        remote: &BTreeSet<Key>,
    ) -> Result<()> {
        let mut queue: Vec<_> = plan.related.keys().cloned().collect();
        while let Some(key) = queue.pop() {
            // The incoming row supersedes the temporary baseline. Its owners
            // were already checked against local deletions in the first pass.
            if remote.contains(&key) {
                continue;
            }
            if self.items[&key].unconfirmed {
                self.hold_unpublished_dependents(&key, plan, remote, &mut queue);
                continue;
            }

            let confirmed = base(c, &key.0, &key.1)?.context("缺少已确认的关联记录")?;
            if confirmed.row["deleted"] == 1 {
                // A user may have restored this owner, then created new children
                // before the restore was sent. Preserve those edits as well.
                for child in self.active_children(&key) {
                    if !plan.related.contains_key(child) {
                        plan.related.insert(child.clone(), "上下级记录同时变化");
                        queue.push(child.clone());
                    }
                }
                continue;
            }
            for (owner, role) in confirmed.parents() {
                if role == Reference::Owner
                    && self.items.get(&owner).is_some_and(|item| item.deleted)
                    && !plan.related.contains_key(&owner)
                    && !plan.private.contains(&owner)
                {
                    plan.related
                        .insert(owner.clone(), "原归属仍被已确认的记录使用");
                    queue.push(owner);
                }
            }
        }
        Ok(())
    }

    fn hold_unpublished_dependents(
        &self,
        parent: &Key,
        plan: &mut Plan,
        remote: &BTreeSet<Key>,
        queue: &mut Vec<Key>,
    ) {
        // A never-uploaded parent cannot satisfy a foreign key on the server,
        // even when the dependent is deleted or holds a historical reference.
        let Some(children) = self.dependents.get(parent) else {
            return;
        };
        for (key, _) in children {
            if plan.related.contains_key(key) || plan.private.contains(key) {
                continue;
            }
            if self.unpublished(key, remote) && self.items[key].deleted {
                plan.private.insert(key.clone());
            } else {
                plan.related.insert(key.clone(), "关联记录仅保留在本机");
            }
            queue.push(key.clone());
        }
    }

    fn attach_tasks(&self, c: &Connection, plan: &mut Plan, remote: &BTreeSet<Key>) -> Result<()> {
        let decisions: BTreeSet<_> = remote
            .iter()
            .chain(plan.related.keys())
            .filter(|k| self.items.get(*k).is_some_and(|m| m.decided))
            .map(|k| k.1.clone())
            .collect();
        for id in decisions {
            let Some(tid) = decisions::spawned_task(c, &id)? else {
                // Protocol v1 cannot infer old links from titles or notes.
                plan.uncertain_origin = true;
                continue;
            };
            let child = ("todos".to_owned(), tid.clone());
            if self.unpublished(&child, remote) {
                plan.related.remove(&child);
                plan.private.remove(&child);
                plan.children.insert(id, tid);
            }
        }
        Ok(())
    }
}

pub(super) fn pairing_plan(c: &Connection, local: &[Record], remote: &[Record]) -> Result<Plan> {
    Index::build(local, true)?.plan(c, remote)
}

// A page is replayed under one write lock. Other processes cannot change the
// dirty set mid-page. Rebuild only after replay actually touches a dirty row.
#[derive(Default)]
pub(super) struct Pending {
    index: Option<Index>,
    #[cfg(test)]
    loads: usize,
}

impl Pending {
    pub fn plan(&mut self, c: &Connection, rows: &[Record]) -> Result<Plan> {
        let index = match &self.index {
            Some(index) => index,
            None => {
                #[cfg(test)]
                {
                    self.loads += 1;
                }
                let fresh = if super::pending(c)? == 0 {
                    Index::default()
                } else {
                    Index::build(&collect(c, true)?, false)?
                };
                self.index.insert(fresh)
            }
        };
        index.plan(c, rows)
    }

    pub fn invalidate(&mut self) {
        self.index = None;
    }
}

#[cfg(test)]
#[test]
fn unrelated_page_reuses_one_pending_index() {
    use super::{apply_rows, capture, count_conflicts, db, pending, with_immediate_tx};
    use serde_json::json;
    use std::time::Instant;
    for count in [0, 1, 10_000] {
        let c = db::test_conn();
        c.execute_batch(
            "INSERT INTO sync_state(id,workspace,epoch,device,phase)
             VALUES(1,'w','e','d','ready');",
        )
        .unwrap();
        c.execute(
            "WITH RECURSIVE ids(i) AS (SELECT 1 WHERE ?1>0 UNION ALL SELECT i+1 FROM ids WHERE i<?1)
             INSERT INTO quick_notes(id,date,content,created_at,updated_at)
             SELECT 'n-'||i,'2026-10-01','local','t','t' FROM ids",
            [count],
        ).unwrap();
        let now = Instant::now();
        let mut index = Pending::default();
        with_immediate_tx(&c, |tx| {
            capture(tx, false)?;
            for seq in 1..=100 {
                let r = Record {
                    kind: "quick_notes".into(),
                    rev: seq,
                    row: json!({"id":format!("remote-{seq}"),"date":"2026-10-01","board_id":null,
                        "project_id":null,"content":"remote","created_at":"t","updated_at":"t","deleted":0}),
                };
                apply_rows(tx, &[r], false, &mut index)?;
            }
            capture(tx, true)
        }).unwrap();
        println!(
            "dirty={count} events=100 index_loads={} elapsed={:?}",
            index.loads,
            now.elapsed()
        );
        assert_eq!(index.loads, 1);
        assert_eq!(pending(&c).unwrap(), count);
        assert_eq!(count_conflicts(&c).unwrap(), 0);
        assert_eq!(collect(&c, false).unwrap().len(), count as usize + 100);
    }
}
