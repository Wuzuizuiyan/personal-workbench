//! Desktop-only capabilities alongside the shared domain.
pub use workbench_core::domain::{
    boards, decisions, event_stream, like_pattern, links, map_no_rows, milestones, overview, period,
    projects, push_like_clause, quick_notes, relations, report, search_limit_clause, validation,
    with_immediate_tx, with_read_snapshot, ListPage, ValidationError, SEARCH_LIMIT,
};

pub mod agent_dispatch;
pub mod agent_tasks;
pub mod agents;
pub mod messages;
pub mod model;
pub mod plugins;
pub mod secrets;
pub mod sessions;
pub mod settings;
pub mod skills;
pub mod todos;
