//! 权限模型（docs/design.md「权限模型」）：组织 owner/admin 看组织下全部项目与全部内容（含群组可见、已关闭），
//! 项目 admin 看本项目全部内容；普通成员 / viewer 不放宽；跨组织无权限；PAT 范围只收窄；/me/projects 给出 via_org
mod common;

use common::*;
use serde_json::{Value, json};

struct W {
    owner: C,
    oadmin: C,
    padmin: C,
    editor: C,
    viewer: C,
    member: C,
    gmember: C,
    outsider: C,
    org: String,
    proj: String,
    proj2: String,
    other_proj: String,
    other_page: String,
    open: String,
    org_page: String,
    grouped: String,
    closed: String,
    story: String,
    bug: String,
}

async fn world(h: &H) -> W {
    let owner = register(h, "owner@example.com").await;
    let oadmin = register(h, "oadmin@example.com").await;
    let padmin = register(h, "padmin@example.com").await;
    let editor = register(h, "editor@example.com").await;
    let viewer = register(h, "viewer@example.com").await;
    let member = register(h, "member@example.com").await;
    let gmember = register(h, "grouped@example.com").await;
    let outsider = register(h, "outsider@example.com").await;
    let org = create_org(h, &owner, "acme").await;
    join_org(h, &owner, &org, &oadmin, "admin").await;
    for u in [&padmin, &editor, &viewer, &member, &gmember] {
        join_org(h, &owner, &org, u, "member").await;
    }
    // 组织 admin 没有被单独加进 proj / proj2
    let proj = create_project(h, &owner, &org, "p").await;
    let proj2 = create_project(h, &owner, &org, "p2").await;
    add_project_member(h, &owner, &proj, &padmin, "admin").await;
    add_project_member(h, &owner, &proj, &editor, "editor").await;
    add_project_member(h, &owner, &proj, &viewer, "viewer").await;
    let grp = create_group(h, &owner, &org, "g").await;
    h.req(&owner, "POST", &format!("/api/groups/{grp}/members"), Some(json!({ "user_id": gmember.user_id }))).await.ok(201);

    let open = publish(h, &owner, &proj, "project", &[]).await;
    let org_page = publish(h, &owner, &proj, "org", &[]).await;
    let grouped_page = publish(h, &owner, &proj, "groups", &[&grp]).await;
    let closed = publish(h, &owner, &proj, "project", &[]).await;
    h.req(&owner, "POST", &format!("/api/pages/{closed}/close"), None).await.ok(200);
    let story = publish_with(h, &owner, json!({ "project_id": proj, "title": "需求", "kind": "openui", "page_type": "requirement", "visibility": "project",
        "story": { "body": "x" } })).await;
    let bug = s(&h.req(&owner, "POST", &format!("/api/projects/{proj}/bugs"), Some(json!({ "title": "b" }))).await.ok(201)["id"]);

    let other = create_org(h, &outsider, "other").await;
    let other_proj = create_project(h, &outsider, &other, "op").await;
    let other_page = publish(h, &outsider, &other_proj, "org", &[]).await;
    W { owner, oadmin, padmin, editor, viewer, member, gmember, outsider, org, proj, proj2, other_proj, other_page, open, org_page, grouped: grouped_page, closed, story, bug }
}

fn ids(v: &Value) -> Vec<String> {
    v["items"].as_array().unwrap().iter().map(|x| s(&x["id"])).collect()
}

async fn view(h: &H, c: &C, page: &str) -> u16 {
    h.req(c, "GET", &format!("/api/pages/{page}/view"), None).await.status
}

async fn listed(h: &H, c: &C, w: &W) -> Vec<String> {
    ids(&h.req(c, "GET", &format!("/api/pages?org_id={}&project_id={}", w.org, w.proj), None).await.ok(200))
}

#[tokio::test]
async fn org_admin_sees_every_project_and_all_content() {
    let h = H::new().await;
    let w = world(&h).await;

    // /me/projects：组织 admin 拿到组织下全部项目，role=admin、via_org=true；有单独角色的不标 via_org
    let mine = h.req(&w.oadmin, "GET", "/api/me/projects", None).await.ok(200);
    let mut got = ids(&mine);
    got.sort();
    let mut want = vec![w.proj.clone(), w.proj2.clone()];
    want.sort();
    assert_eq!(got, want);
    for p in mine["items"].as_array().unwrap() {
        assert_eq!((p["role"].clone(), p["via_org"].clone()), (json!("admin"), json!(true)));
    }
    let owner = h.req(&w.owner, "GET", "/api/me/projects", None).await.ok(200);
    assert!(owner["items"].as_array().unwrap().iter().all(|p| p["via_org"] == false), "建项目的 owner 是项目成员");
    let pa = h.req(&w.padmin, "GET", "/api/me/projects", None).await.ok(200);
    assert_eq!(ids(&pa), std::slice::from_ref(&w.proj));
    assert_eq!(pa["items"][0]["via_org"], false);
    // 组织普通成员没有项目角色：一个项目都没有
    assert!(ids(&h.req(&w.member, "GET", "/api/me/projects", None).await.ok(200)).is_empty());

    // 页面：组织 admin、项目 admin 都能看群组可见、已关闭页面（单页 + 列表）
    for c in [&w.oadmin, &w.padmin] {
        for p in [&w.open, &w.org_page, &w.grouped, &w.closed, &w.story] {
            assert_eq!(view(&h, c, p).await, 200, "{p}");
        }
        let l = listed(&h, c, &w).await;
        for p in [&w.open, &w.grouped, &w.closed, &w.story] {
            assert!(l.contains(p), "{p}");
        }
        assert_eq!(h.req(c, "GET", &format!("/api/stories/{}", w.story), None).await.status, 200);
        assert!(ids(&h.req(c, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.ok(200)).contains(&w.bug));
        // 统计：未关闭的非需求页面 open + org_page + grouped = 3，Bug 1
        let sum = h.req(c, "GET", &format!("/api/me/summary?org_id={}", w.org), None).await.ok(200);
        assert_eq!((sum["by_project"][&w.proj]["pages"].clone(), sum["by_project"][&w.proj]["bugs_open"].clone()), (json!(3), json!(1)));
        h.req(c, "GET", &format!("/api/me/stats?org_id={}&project_id={}", w.org, w.proj), None).await.ok(200);
    }
    // 组织 admin 也能关闭 / 重开（项目 admin 权限）
    h.req(&w.oadmin, "POST", &format!("/api/pages/{}/reopen", w.closed), None).await.ok(200);
    h.req(&w.oadmin, "POST", &format!("/api/pages/{}/close", w.closed), None).await.ok(200);
}

#[tokio::test]
async fn non_admins_not_widened() {
    let h = H::new().await;
    let w = world(&h).await;
    // viewer：群组可见、已关闭都看不到
    assert_eq!(view(&h, &w.viewer, &w.open).await, 200);
    for p in [&w.grouped, &w.closed] {
        assert_eq!(view(&h, &w.viewer, p).await, 404);
    }
    let l = listed(&h, &w.viewer, &w).await;
    assert!(l.contains(&w.open) && !l.contains(&w.grouped) && !l.contains(&w.closed));
    let sum = h.req(&w.viewer, "GET", &format!("/api/me/summary?org_id={}", w.org), None).await.ok(200);
    assert_eq!(sum["by_project"][&w.proj]["pages"], 2); // open + org_page
    // editor（非发布者）：群组可见能看（项目 editor 以上的现有规则），已关闭看不到
    assert_eq!(view(&h, &w.editor, &w.grouped).await, 200);
    assert_eq!(view(&h, &w.editor, &w.closed).await, 404);
    assert!(!listed(&h, &w.editor, &w).await.contains(&w.closed));
    // 组织普通成员（无项目角色）：项目可见 / 组织可见 / 群组可见 / 已关闭都看不到，项目 Bug 列表 404，统计里没有该项目
    for p in [&w.open, &w.org_page, &w.grouped, &w.closed, &w.story] {
        assert_eq!(view(&h, &w.member, p).await, 404, "{p}");
    }
    assert_eq!(h.req(&w.member, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.status, 404);
    let sum = h.req(&w.member, "GET", &format!("/api/me/summary?org_id={}", w.org), None).await.ok(200);
    assert!(sum["by_project"].get(&w.proj).is_none());
}

#[tokio::test]
async fn org_admin_has_nothing_in_other_org() {
    let h = H::new().await;
    let w = world(&h).await;
    assert_eq!(view(&h, &w.oadmin, &w.other_page).await, 404);
    assert_eq!(h.req(&w.oadmin, "GET", &format!("/api/projects/{}/bugs", w.other_proj), None).await.status, 404);
    assert!(!ids(&h.req(&w.oadmin, "GET", "/api/me/projects", None).await.ok(200)).contains(&w.other_proj));
    assert!(!ids(&h.req(&w.oadmin, "GET", "/api/pages", None).await.ok(200)).contains(&w.other_page));
    // 反过来：别的组织的 owner 在本组织也没有任何权限
    assert_eq!(view(&h, &w.outsider, &w.open).await, 404);
}

#[tokio::test]
async fn pat_scope_still_narrows_org_admin() {
    let h = H::new().await;
    let w = world(&h).await;
    // 限定到 proj2 的 PAT：看不到 proj 的页面 / Bug，/me/projects 只剩 proj2
    let (pat, _) = create_pat(&h, &w.oadmin, &["publish"], Some(&w.org), Some(&w.proj2)).await;
    assert_eq!(ids(&h.req(&pat, "GET", "/api/me/projects", None).await.ok(200)), std::slice::from_ref(&w.proj2));
    for p in [&w.open, &w.grouped, &w.closed] {
        assert_eq!(view(&h, &pat, p).await, 404);
        assert_eq!(h.req(&pat, "GET", &format!("/api/pages/{p}"), None).await.status, 404);
    }
    let scoped_page = publish(&h, &w.owner, &w.proj2, "project", &[]).await;
    h.req(&pat, "GET", &format!("/api/pages/{scoped_page}"), None).await.ok(200);
    assert_eq!(h.req(&pat, "GET", &format!("/api/projects/{}/bugs", w.proj), None).await.status, 404);
    assert!(listed(&h, &pat, &w).await.is_empty());
    // 限定到组织的 PAT：通过支持 PAT 的管理详情接口读群组可见、已关闭页面。
    // 浏览器 /view 接口仍只接受 cookie / anon，不因组织管理员身份放宽。
    let (pat, _) = create_pat(&h, &w.oadmin, &["publish"], Some(&w.org), None).await;
    for p in [&w.grouped, &w.closed] {
        h.req(&pat, "GET", &format!("/api/pages/{p}"), None).await.ok(200);
        assert_eq!(view(&h, &pat, p).await, 403);
    }
}

/// 2026-11-15 用户决定：单页与列表一致，非项目成员不可见；临时链接与 public 不受影响
#[tokio::test]
async fn non_project_members_blocked_on_single_page_but_share_links_work() {
    let h = H::new().await;
    let w = world(&h).await;
    // 组织普通成员打开组织可见页面：404（提交同权）；群组成员（无项目角色）打开群组可见页面：404
    for (c, p) in [(&w.member, &w.org_page), (&w.gmember, &w.grouped), (&w.gmember, &w.org_page)] {
        assert_eq!(view(&h, c, p).await, 404, "{p}");
        let r = h.req(c, "POST", &format!("/api/pages/{p}/responses"), Some(json!({ "data": {} }))).await;
        assert_eq!(r.status, 404);
    }
    // 有项目角色的照常：viewer 看组织可见页面
    assert_eq!(view(&h, &w.viewer, &w.org_page).await, 200);
    // public 不受影响
    let public = publish(&h, &w.owner, &w.proj, "public", &[]).await;
    assert_eq!(view(&h, &w.member, &public).await, 200);
    // 同样的人经临时链接仍能打开
    for p in [&w.org_page, &w.grouped] {
        let link = h.req(&w.owner, "POST", &format!("/api/pages/{p}/share-links"), Some(json!({ "expires_in": 3600 }))).await.ok(201);
        let token = s(&link["url"]).rsplit('/').next().unwrap().to_string();
        for c in [&w.member, &w.gmember] {
            h.req(c, "GET", &format!("/api/s/{token}"), None).await.ok(200);
        }
    }
}
