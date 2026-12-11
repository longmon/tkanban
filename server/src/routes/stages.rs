//! 每条事项的阶段调整、切换、关联归类及发布时追加阶段。
use std::collections::HashSet;

use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    bug_map,
    item_types::clean_stage_names,
    requirements::{self, Who},
};
use crate::{
    AppState, im,
    auth::{Actor, Caller},
    authz::PUBLISH,
    error::{AppError, AppResult, JsonBody, P},
    util::{new_id, text_field},
};

type J = AppResult<Json<Value>>;

async fn writable(st: &AppState, c: &Caller, id: Uuid) -> AppResult<Who> {
    let w = requirements::load_who(st, c, id, PUBLISH).await?;
    w.writable()?;
    if !w.contributor() {
        return Err(AppError::forbidden());
    }
    Ok(w)
}

async fn rows(db: &mut PgConnection, page_id: Uuid) -> AppResult<Vec<(Uuid, String, i32)>> {
    Ok(sqlx::query_as("SELECT id, name, position FROM requirement_stages WHERE page_id=$1 ORDER BY position").bind(page_id).fetch_all(db).await?)
}

#[derive(Deserialize)]
pub struct StageInput {
    id: Option<Uuid>,
    name: String,
}

#[derive(Deserialize)]
pub struct EditReq {
    stages: Vec<StageInput>,
}

pub async fn edit(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<EditReq>) -> J {
    let w = writable(&st, &c, id).await?;
    let names = clean_stage_names(&r.stages.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), "stages")?;
    let mut tx = st.db.begin().await?;
    requirements::lock(&mut tx, &w).await?;
    let bug_from = if w.is_bug { Some(bug_map::current(&mut tx, id).await?) } else { None };
    let old = rows(&mut tx, id).await?;
    let current: Option<Uuid> = sqlx::query_scalar("SELECT current_stage_id FROM requirements WHERE page_id=$1").bind(id).fetch_one(&mut *tx).await?;
    let mut retained = HashSet::new();
    for s in &r.stages {
        if let Some(sid) = s.id {
            if !old.iter().any(|s| s.0 == sid) {
                return Err(AppError::field("stages", "unknown_id"));
            }
            if !retained.insert(sid) {
                return Err(AppError::field("stages", "duplicate"));
            }
        }
    }
    let ids: Vec<Uuid> = r.stages.iter().map(|s| s.id.unwrap_or_else(new_id)).collect();
    let changed =
        old.len() != ids.len() || old.iter().zip(&ids).zip(&names).enumerate().any(|(i, ((o, id), name))| o.0 != *id || o.1 != *name || o.2 != i as i32);
    if changed {
        let next = match current {
            Some(cur) if !retained.contains(&cur) => old[..old.iter().position(|s| s.0 == cur).unwrap_or(0)]
                .iter()
                .rev()
                .find(|s| retained.contains(&s.0))
                .map(|s| s.0)
                .or_else(|| ids.first().copied()),
            c => c,
        };
        sqlx::query("DELETE FROM requirement_stages WHERE page_id=$1 AND NOT (id=ANY($2))").bind(id).bind(&ids).execute(&mut *tx).await?;
        // 名称唯一约束延后到提交时检查，同一次保存可以互换名字。
        for (i, (sid, name)) in ids.iter().zip(&names).enumerate() {
            if retained.contains(sid) {
                sqlx::query("UPDATE requirement_stages SET name=$3, position=$4 WHERE page_id=$1 AND id=$2")
                    .bind(id)
                    .bind(sid)
                    .bind(name)
                    .bind(i as i32)
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query("INSERT INTO requirement_stages (id,org_id,page_id,name,position) VALUES ($1,$2,$3,$4,$5)")
                    .bind(sid)
                    .bind(w.org_id)
                    .bind(id)
                    .bind(name)
                    .bind(i as i32)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        sqlx::query("UPDATE requirements SET current_stage_id=$2, updated_at=now() WHERE page_id=$1").bind(id).bind(next).execute(&mut *tx).await?;
        requirements::event(&mut tx, &w, "stages_edited", None, None, Some(json!({"before":old.iter().map(|s| &s.1).collect::<Vec<_>>(),"after":names})))
            .await?;
    }
    if let Some(from) = bug_from {
        bug_map::after_change(&mut tx, &st, w.org_id, id, from, &c.actor(), None).await?;
    }
    tx.commit().await?;
    requirements::detail(&st, &c, &w).await
}

#[derive(Deserialize)]
pub struct SwitchReq {
    stage_id: Uuid,
    note: Option<String>,
}

pub async fn switch(State(st): State<AppState>, c: Caller, P(id): P<Uuid>, JsonBody(r): JsonBody<SwitchReq>) -> J {
    let w = writable(&st, &c, id).await?;
    let note = text_field("note", r.note.as_deref().unwrap_or(""), 0, 2000)?;
    let mut tx = st.db.begin().await?;
    requirements::lock(&mut tx, &w).await?;
    let bug_from = if w.is_bug { Some(bug_map::current(&mut tx, id).await?) } else { None };
    let stages = rows(&mut tx, id).await?;
    let to = stages.iter().find(|s| s.0 == r.stage_id).ok_or_else(|| AppError::field("stage_id", "unknown"))?;
    let current: Option<Uuid> = sqlx::query_scalar("SELECT current_stage_id FROM requirements WHERE page_id=$1").bind(id).fetch_one(&mut *tx).await?;
    if current != Some(r.stage_id) {
        let from = stages.iter().find(|s| Some(s.0) == current).map(|s| &s.1);
        sqlx::query("UPDATE requirements SET current_stage_id=$2, updated_at=now() WHERE page_id=$1").bind(id).bind(r.stage_id).execute(&mut *tx).await?;
        requirements::event(&mut tx, &w, "stage", None, (!note.is_empty()).then_some(note.as_str()), Some(json!({"from":from,"to":to.1}))).await?;
        im::enqueue(&mut tx, &st.cfg, w.uid(), im::Ev::StoryStage(id, from.map(String::as_str).unwrap_or("未设置"), &to.1)).await?;
    }
    if let Some(from) = bug_from {
        bug_map::after_change(&mut tx, &st, w.org_id, id, from, &c.actor(), (!note.is_empty()).then_some(note.as_str())).await?;
    }
    tx.commit().await?;
    requirements::detail(&st, &c, &w).await
}

pub(super) async fn check_stage(db: &mut PgConnection, page_id: Uuid, stage_id: Option<Uuid>) -> AppResult<()> {
    if let Some(id) = stage_id {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM requirement_stages WHERE page_id=$1 AND id=$2)").bind(page_id).bind(id).fetch_one(db).await?;
        if !exists {
            return Err(AppError::field("stage_id", "unknown"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct MoveReq {
    stage_id: Option<Uuid>,
}

pub async fn move_link(State(st): State<AppState>, c: Caller, P((id, target)): P<(Uuid, Uuid)>, JsonBody(r): JsonBody<MoveReq>) -> J {
    let w = writable(&st, &c, id).await?;
    let mut tx = st.db.begin().await?;
    requirements::lock(&mut tx, &w).await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM requirement_links WHERE page_id=$1 AND linked_page_id=$2)")
        .bind(id)
        .bind(target)
        .fetch_one(&mut *tx)
        .await?;
    if !exists {
        return Err(AppError::not_found());
    }
    check_stage(&mut tx, id, r.stage_id).await?;
    sqlx::query("UPDATE requirement_links SET stage_id=$3 WHERE page_id=$1 AND linked_page_id=$2")
        .bind(id)
        .bind(target)
        .bind(r.stage_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"page_id":target,"stage_id":r.stage_id})))
}

/// 调用者须在同一事务中先锁住事项行，再按名称查找或追加阶段。
pub async fn stage_for_publish(db: &mut PgConnection, org_id: Uuid, page_id: Uuid, name: &str, actor: &Actor) -> AppResult<Uuid> {
    let names = clean_stage_names(&[name.to_string()], "story_stage")?;
    let name = &names[0];
    let old = rows(db, page_id).await?;
    if let Some(s) = old.iter().find(|s| &s.1 == name) {
        return Ok(s.0);
    }
    if old.len() >= 20 {
        return Err(AppError::field("story_stage", "too_many"));
    }
    let id = new_id();
    let position = old.last().map_or(0, |s| s.2 + 1);
    sqlx::query("INSERT INTO requirement_stages (id,org_id,page_id,name,position) VALUES ($1,$2,$3,$4,$5)")
        .bind(id)
        .bind(org_id)
        .bind(page_id)
        .bind(name)
        .bind(position)
        .execute(&mut *db)
        .await?;
    let before: Vec<&str> = old.iter().map(|s| s.1.as_str()).collect();
    let mut after = before.clone();
    after.push(name);
    sqlx::query("INSERT INTO requirement_events (id,org_id,page_id,actor_user_id,actor_pat_id,action,meta) VALUES ($1,$2,$3,$4,$5,'stages_edited',$6)")
        .bind(new_id())
        .bind(org_id)
        .bind(page_id)
        .bind(actor.user_id)
        .bind(actor.pat_id)
        .bind(json!({"before":before,"after":after}))
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE requirements SET updated_at=now() WHERE page_id=$1").bind(page_id).execute(db).await?;
    Ok(id)
}
