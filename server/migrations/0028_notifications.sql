-- 工作台信息流与 @ 提醒（docs/design.md §3.3「工作台信息流与 @ 提醒」）：一行 = 给某人的一条提醒。
-- 同一接收人、同页、同类在未读期间聚合为一行（部分唯一索引 notifications_open_key 是 ON CONFLICT 目标）；读过以后再来新事件另起一行。
-- 表里不存标题：读取时关联 pages 并套用页面可见性（pages::VISIBLE），权限收窄 / 关闭 / 删除后提醒自动不再显示。
-- kind：mention（页面 @）、responses（我发布的页面有新提交）；comment / comment_mention / assigned 为 P1 预留。
-- 全部是新表、空表建索引，lock_timeout 只防外键引用的 pages / users 上拿锁排队。
SET LOCAL lock_timeout = '5s';

CREATE TABLE notifications (
    id          uuid PRIMARY KEY,                                        -- UUIDv7，主键顺序即创建顺序，保留期清理按主键范围删
    org_id      uuid NOT NULL,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,  -- 接收人
    page_id     uuid NOT NULL,
    kind        text NOT NULL,
    actor_ids   uuid[] NOT NULL DEFAULT '{}',                            -- 最近 3 个登录用户行为人，最新的在前
    guest_count integer NOT NULL DEFAULT 0,                              -- 匿名或临时链接提交数，不存昵称
    count       integer NOT NULL DEFAULT 1,                              -- 聚合的事件数
    note        text,                                                    -- @ 时的留言（只对 mention 有效）
    ref_id      uuid,                                                    -- P1：comment_mention 对应的评论 id
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    read_at     timestamptz,
    CONSTRAINT notifications_page_fk FOREIGN KEY (org_id, page_id) REFERENCES pages (org_id, id) ON DELETE CASCADE,
    CONSTRAINT notifications_kind_check CHECK (kind IN ('mention', 'responses', 'comment', 'comment_mention', 'assigned')),
    CONSTRAINT notifications_note_check CHECK (note IS NULL OR char_length(note) BETWEEN 1 AND 200),
    CONSTRAINT notifications_actors_check CHECK (cardinality(actor_ids) <= 3),
    CONSTRAINT notifications_count_check CHECK (count >= 1 AND guest_count >= 0)
);
-- 聚合与去重：未读期间同 (接收人, 页, 类) 只有一行（ON CONFLICT 目标）；
-- 也用于未读计数（user_id 前缀 + 部分索引只含未读行）、打开页面 / 提交后自动已读（user_id, page_id 前缀）、全部已读
CREATE UNIQUE INDEX notifications_open_key ON notifications (user_id, page_id, kind) WHERE read_at IS NULL;
-- 信息流按时间分页：user_id = $1 AND org_id = $2 AND (updated_at, id) < 游标 ORDER BY updated_at DESC, id DESC；
-- 也用于 @ 的 24 小时去重（user_id = ANY + org_id + updated_at 范围）与 users 删除级联
CREATE INDEX notifications_feed_idx ON notifications (user_id, org_id, updated_at DESC, id DESC);
-- 删除页面级联、页面「还没投的人」上的最近 @ 时间
CREATE INDEX notifications_page_idx ON notifications (page_id);
