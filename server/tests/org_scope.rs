//! 列表 / 聚合接口按 org_id（及 project_id）收窄：同属组织 A、B 的用户带 org_id=A 时看不到 B 的数据；PAT 范围只会再收窄
mod common;

use common::*;
use serde_json::{Value, json};

fn ids(v: &Value, f: impl Fn(&Value) -> String) -> Vec<String> {
    v["items"].as_array().unwrap().iter().map(f).collect()
}

#[tokio::test]
async fn lists_scoped_to_org() {
    let h = H::new().await;
    let u = register(&h, "u@example.com").await;
    let oa = create_org(&h, &u, "org-a").await;
    let ob = create_org(&h, &u, "org-b").await;
    let pa = create_project(&h, &u, &oa, "app").await;
    let pa2 = create_project(&h, &u, &oa, "app2").await;
    let pb = create_project(&h, &u, &ob, "app").await;
    let page_a = publish(&h, &u, &pa, "org", &[]).await;
    let page_a2 = publish(&h, &u, &pa2, "org", &[]).await;
    let page_b = publish(&h, &u, &pb, "org", &[]).await;
    let bug = async |p: &str| s(&h.req(&u, "POST", &format!("/api/projects/{p}/bugs"), Some(json!({ "title": "b", "assignee_ids": [u.user_id] }))).await.ok(201)["id"]);
    let bug_a = bug(&pa).await;
    let bug_b = bug(&pb).await;
    let get = async |c: &C, path: String| h.req(c, "GET", &path, None).await.ok(200);

    // /pages：不带 org_id 时跨我所属的全部组织（老客户端 / MCP 行为不变）；带了只剩该组织
    let all = get(&u, "/api/pages?page_type=general".into()).await;
    assert!(ids(&all, |p| s(&p["id"])).contains(&page_b));
    let a = get(&u, format!("/api/pages?page_type=general&org_id={oa}")).await;
    let mut got = ids(&a, |p| s(&p["id"]));
    got.sort();
    let mut want = vec![page_a.clone(), page_a2.clone()];
    want.sort();
    assert_eq!(got, want);
    assert!(ids(&a, |p| s(&p["org_id"])).iter().all(|o| *o == oa));
    // 搜索（Ctrl K）同样收窄；org 与 project 一起给时取交集
    let q = get(&u, format!("/api/pages?q=页面&org_id={oa}")).await;
    assert!(!ids(&q, |p| s(&p["id"])).contains(&page_b));
    // 未按 page_type 过滤时，统一事项模型也会返回这个项目的 Bug。
    let mut project_pages = ids(&get(&u, format!("/api/pages?org_id={oa}&project_id={pa}")).await, |p| s(&p["id"]));
    project_pages.sort();
    let mut expected = vec![page_a, bug_a.clone()];
    expected.sort();
    assert_eq!(project_pages, expected);
    assert!(ids(&get(&u, format!("/api/pages?org_id={oa}&project_id={pb}")).await, |p| s(&p["id"])).is_empty());

    // /activity
    let act = get(&u, format!("/api/activity?org_id={oa}")).await;
    assert!(!act["items"].as_array().unwrap().is_empty());
    assert!(ids(&act, |e| s(&e["page"]["project"]["id"])).iter().all(|p| *p == pa || *p == pa2));

    // /me/bugs：各 scope 都只剩该组织；project_id 再收窄
    for scope in ["assigned", "reported", "open"] {
        let all = get(&u, format!("/api/me/bugs?scope={scope}")).await;
        assert!(ids(&all, |b| s(&b["id"])).contains(&bug_b), "{scope}");
        assert_eq!(ids(&get(&u, format!("/api/me/bugs?scope={scope}&org_id={oa}")).await, |b| s(&b["id"])), std::slice::from_ref(&bug_a), "{scope}");
    }
    assert!(ids(&get(&u, format!("/api/me/bugs?org_id={oa}&project_id={pa2}")).await, |b| s(&b["id"])).is_empty());
    assert!(ids(&get(&u, format!("/api/me/bugs?org_id={oa}&project_id={pb}")).await, |b| s(&b["id"])).is_empty());

    // /me/bugs/summary
    let sum = get(&u, "/api/me/bugs/summary".into()).await;
    assert_eq!(sum["assigned_open"], 2);
    let sum = get(&u, format!("/api/me/bugs/summary?org_id={oa}")).await;
    assert_eq!((sum["assigned_open"].clone(), sum["reported_open"].clone()), (json!(1), json!(1)));
    let mut keys: Vec<_> = sum["by_project"].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    let mut want = vec![pa.clone(), pa2.clone()];
    want.sort();
    assert_eq!(keys, want);
    let sum = get(&u, format!("/api/me/bugs/summary?org_id={oa}&project_id={pa2}")).await;
    assert_eq!(sum["assigned_open"], 0);

    // PAT 限定组织 A：查询参数指向 B 只会得到空，不会越过 PAT 范围
    let (pat, _) = create_pat(&h, &u, &["publish"], Some(&oa), None).await;
    assert!(ids(&get(&pat, format!("/api/pages?org_id={ob}")).await, |p| s(&p["id"])).is_empty());
    assert!(ids(&get(&pat, format!("/api/me/bugs?scope=open&org_id={ob}")).await, |b| s(&b["id"])).is_empty());
    assert_eq!(get(&pat, format!("/api/me/bugs/summary?org_id={ob}")).await["assigned_open"], 0);
    assert!(get(&pat, format!("/api/activity?org_id={ob}")).await["items"].as_array().unwrap().is_empty());
}
