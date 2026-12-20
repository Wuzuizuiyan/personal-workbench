-- All DDL runs in the same write transaction as the version check.
ALTER TABLE tasks ADD COLUMN completed_via TEXT CHECK(completed_via IN ('member','ai'));
UPDATE tasks SET completed_via='member' WHERE status='done' AND done_at IS NOT NULL AND completed_by IS NOT NULL;
CREATE TABLE delegations(
 id TEXT PRIMARY KEY NOT NULL,member_id TEXT NOT NULL REFERENCES members(id),
 project_id TEXT NOT NULL REFERENCES projects(id),label TEXT NOT NULL,scopes_json TEXT NOT NULL,
 expires_at INTEGER NOT NULL,token_hash BLOB NOT NULL UNIQUE,
 parent_hash BLOB REFERENCES sessions(token_hash) ON DELETE SET NULL,
 revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN(0,1))
);
CREATE INDEX grants_by_member ON delegations(member_id);
CREATE INDEX grants_by_session ON delegations(parent_hash);
CREATE TABLE agent_receipts(
 delegation_id TEXT NOT NULL REFERENCES delegations(id),request_id TEXT NOT NULL,
 payload_hash BLOB NOT NULL,response TEXT NOT NULL,PRIMARY KEY(delegation_id,request_id)
);
ALTER TABLE events RENAME TO events_v2;
CREATE TABLE events(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),
 task_id TEXT REFERENCES tasks(id),actor_id TEXT NOT NULL REFERENCES members(id),
 actor_name TEXT NOT NULL,via TEXT NOT NULL CHECK(via IN ('member','ai')),
 kind TEXT NOT NULL,summary TEXT NOT NULL,at TEXT NOT NULL,delegation_id TEXT REFERENCES delegations(id),
 CHECK((via='ai')=(delegation_id IS NOT NULL))
);
INSERT INTO events(seq,id,project_id,task_id,actor_id,actor_name,via,kind,summary,at)
 SELECT seq,id,project_id,task_id,actor_id,actor_name,via,kind,summary,at FROM events_v2;
DROP TABLE events_v2;
CREATE INDEX events_by_project ON events(project_id,seq);
CREATE TABLE materials(
 id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),task_id TEXT REFERENCES tasks(id),
 kind TEXT NOT NULL CHECK(kind IN ('resource','decision','result','handoff','workflow','attachment')),
 author_id TEXT NOT NULL REFERENCES members(id),version INTEGER NOT NULL CHECK(version>0)
);
CREATE INDEX materials_by_project ON materials(project_id);
CREATE TABLE material_versions(
 material_id TEXT NOT NULL REFERENCES materials(id),version INTEGER NOT NULL CHECK(version>0),
 title TEXT NOT NULL,body TEXT NOT NULL,url TEXT NOT NULL,scenario TEXT NOT NULL,inputs TEXT NOT NULL,outputs TEXT NOT NULL,
 flagged INTEGER NOT NULL CHECK(flagged IN(0,1)),filename TEXT NOT NULL,size INTEGER NOT NULL,sha256 TEXT NOT NULL,
 content BLOB,actor_id TEXT NOT NULL REFERENCES members(id),actor_name TEXT NOT NULL,
 via TEXT NOT NULL CHECK(via IN('member','ai')),updated_at TEXT NOT NULL,
 PRIMARY KEY(material_id,version),
 CHECK((content IS NULL AND size=0 AND filename='' AND sha256='') OR
       (content IS NOT NULL AND size=length(content) AND size BETWEEN 1 AND 4194304 AND filename<>'' AND length(sha256)=64))
);
CREATE TABLE workflow_uses(
 id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),task_id TEXT NOT NULL REFERENCES tasks(id),
 material_id TEXT NOT NULL,material_version INTEGER NOT NULL,
 actor_id TEXT NOT NULL REFERENCES members(id),actor_name TEXT NOT NULL,via TEXT NOT NULL CHECK(via IN ('member','ai')),at TEXT NOT NULL,
 outcome TEXT NOT NULL DEFAULT '',outcome_via TEXT CHECK(outcome_via IN ('member','ai')),outcome_actor_name TEXT,outcome_at TEXT,
 FOREIGN KEY(material_id,material_version) REFERENCES material_versions(material_id,version)
);
CREATE INDEX uses_by_project ON workflow_uses(project_id);
