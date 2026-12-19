//! No paths from a request reach the filesystem. Only administrator-selected
//! templates in a read-only configuration directory are eligible.
use anyhow::Result;
use rusqlite::Connection;

fn rules() -> Option<String> {
    let path = std::env::var_os("WORKBENCH_RULES")?;
    std::fs::read_to_string(path).ok()
}
pub fn render_index(_: &Connection) -> Result<String> {
    Ok(if rules().is_some() {
        "# 服务器工作流程\n\n- [任务创建规范](workbench://skill/任务创建规范)".into()
    } else {
        "# 服务器工作流程\n\n尚未启用模板".into()
    })
}
pub fn render_skill(_: &Connection, name: &str) -> Result<String> {
    if name != "任务创建规范" {
        return Err(crate::domain::validation("工作流程未启用"));
    }
    rules().ok_or_else(|| crate::domain::validation("工作流程未启用"))
}

pub struct Approved;

impl workbench_mcp::resources::SkillSource for Approved {
    fn index(&self, c: &Connection, project: Option<&str>) -> Result<String> {
        if let Some(id) = project {
            crate::domain::projects::get(c, id)?;
        }
        render_index(c)
    }

    fn read(&self, c: &Connection, project: Option<&str>, name: &str) -> Result<String> {
        if let Some(id) = project {
            crate::domain::projects::get(c, id)?;
        }
        render_skill(c, name)
    }
}
