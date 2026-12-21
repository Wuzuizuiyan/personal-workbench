-- Preserve all existing dates and completion facts. There is no safe way to
-- infer the planned period from either the due date or the event timestamps.
CREATE TABLE phases(
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL, goal TEXT NOT NULL, exit_criteria TEXT NOT NULL,
    start_date TEXT, end_date TEXT, due_date TEXT,
    version INTEGER NOT NULL CHECK(version>0), updated_at TEXT NOT NULL,
    CHECK(start_date IS NULL OR end_date IS NULL OR start_date<=end_date)
);
CREATE INDEX phases_project ON phases(project_id);

CREATE TABLE milestones(
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    phase_id TEXT REFERENCES phases(id),
    title TEXT NOT NULL, acceptance TEXT NOT NULL, owner_id TEXT NOT NULL REFERENCES members(id),
    target_date TEXT, result TEXT NOT NULL DEFAULT '', done_at TEXT,
    version INTEGER NOT NULL CHECK(version>0), updated_at TEXT NOT NULL,
    CHECK((done_at IS NULL) = (result=''))
);
CREATE INDEX milestones_project ON milestones(project_id);
ALTER TABLE projects ADD COLUMN current_phase_id TEXT REFERENCES phases(id);
ALTER TABLE tasks ADD COLUMN planned_start TEXT;
ALTER TABLE tasks ADD COLUMN planned_end TEXT;
ALTER TABLE tasks ADD COLUMN milestone_id TEXT REFERENCES milestones(id);
