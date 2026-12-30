CREATE TABLE team_boards(
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),
    color TEXT NOT NULL,
    sort_order INTEGER NOT NULL CHECK(sort_order BETWEEN -2147483648 AND 2147483647),
    manual_progress INTEGER CHECK(manual_progress BETWEEN 0 AND 100),
    version INTEGER NOT NULL CHECK(version>0),
    deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
    created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE INDEX boards_project_order ON team_boards(project_id,sort_order);
ALTER TABLE tasks ADD COLUMN board_id TEXT REFERENCES team_boards(id);
