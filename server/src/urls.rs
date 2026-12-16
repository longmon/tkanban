//! 统一前端页面与外链 URL 构造（`/{org}/{project}/{id}` 等规范路径）。

use uuid::Uuid;

fn base_trim(base: &str) -> &str {
    base.trim_end_matches('/')
}

/// 工作区主页：`{base}/{org_slug}`
#[must_use]
pub fn org_url(base: &str, org_slug: &str) -> String {
    format!("{}/{org_slug}", base_trim(base))
}

/// 工作区管理页：`{base}/{org_slug}/manage`
#[must_use]
pub fn org_manage_url(base: &str, org_slug: &str) -> String {
    format!("{}/{org_slug}/manage", base_trim(base))
}

/// 群组详情页：`{base}/{org_slug}/groups/{group_id}`
#[must_use]
pub fn group_url(base: &str, org_slug: &str, group_id: Uuid) -> String {
    format!("{}/{org_slug}/groups/{group_id}", base_trim(base))
}

/// 项目主页：`{base}/{org_slug}/{project_slug}`
#[must_use]
pub fn project_url(base: &str, org_slug: &str, project_slug: &str) -> String {
    format!("{}/{org_slug}/{project_slug}", base_trim(base))
}

/// 页面 / 需求 / BUG 极简详情：`{base}/{org_slug}/{project_slug}/{page_id}`
#[must_use]
pub fn page_url(base: &str, org_slug: &str, project_slug: &str, page_id: Uuid) -> String {
    format!("{}/{org_slug}/{project_slug}/{page_id}", base_trim(base))
}

/// 临时链接管理页：`{base}/{org_slug}/{project_slug}/{page_id}/links`
#[must_use]
pub fn page_links_url(base: &str, org_slug: &str, project_slug: &str, page_id: Uuid) -> String {
    format!("{}/{org_slug}/{project_slug}/{page_id}/links", base_trim(base))
}

/// 知识库详情：项目级 `{base}/{org_slug}/{project_slug}/kb/{kb_id}`；组织级 `{base}/{org_slug}/kb/{kb_id}`
#[must_use]
pub fn kb_url(base: &str, org_slug: &str, project_slug: Option<&str>, kb_id: Uuid) -> String {
    match project_slug {
        Some(ps) => format!("{}/{org_slug}/{ps}/kb/{kb_id}", base_trim(base)),
        None => format!("{}/{org_slug}/kb/{kb_id}", base_trim(base)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_canonical_urls_and_trims_trailing_slashes() {
        let gid = Uuid::from_u128(1);
        let pid = Uuid::from_u128(2);
        let kid = Uuid::from_u128(3);

        for base in ["https://kanban.test", "https://kanban.test/", "https://kanban.test///"] {
            assert_eq!(org_url(base, "acme"), "https://kanban.test/acme");
            assert_eq!(org_manage_url(base, "acme"), "https://kanban.test/acme/manage");
            assert_eq!(group_url(base, "acme", gid), format!("https://kanban.test/acme/groups/{gid}"));
            assert_eq!(project_url(base, "acme", "web"), "https://kanban.test/acme/web");
            assert_eq!(page_url(base, "acme", "web", pid), format!("https://kanban.test/acme/web/{pid}"));
            assert_eq!(page_links_url(base, "acme", "web", pid), format!("https://kanban.test/acme/web/{pid}/links"));
            assert_eq!(kb_url(base, "acme", Some("web"), kid), format!("https://kanban.test/acme/web/kb/{kid}"));
            assert_eq!(kb_url(base, "acme", None, kid), format!("https://kanban.test/acme/kb/{kid}"));
        }

        assert_eq!(org_url("", "acme"), "/acme");
        assert_eq!(org_manage_url("/", "acme"), "/acme/manage");
        assert_eq!(page_url("", "acme", "web", pid), format!("/acme/web/{pid}"));
        assert_eq!(kb_url("", "acme", None, kid), format!("/acme/kb/{kid}"));
    }
}
