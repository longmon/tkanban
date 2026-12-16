-- 0030 个人收藏夹：只存 (user_id, page_id, created_at)，不冗余 org_id / project_id，
-- 确保文档/项目跨工作区或跨项目转移后收藏依然有效且无脏数据；读取时套用页面当前可见性。
-- 新表外键引用 users / pages：CREATE TABLE 时对被引用表短暂持 SHARE ROW EXCLUSIVE 锁，
-- lock_timeout 防止拿锁排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

CREATE TABLE user_favorites (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    page_id    uuid NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, page_id)
);

CREATE INDEX user_favorites_user_created_idx ON user_favorites (user_id, created_at DESC, page_id DESC);
