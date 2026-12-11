-- 0019 IM 消息推送（目前只有企业微信群机器人）。契约见 docs/api.md §7.14、docs/design.md §3.3「IM 推送」。
-- 编号跳过 0018（预留给并行分支「知识库」）；sqlx 0.8 按版本号顺序补跑未执行的迁移，0018 晚于 0019 上线时仍会被执行。
-- 新建三张表 + pages 上一条部分索引；不改任何已有表的列、不回填数据：没配机器人时行为与改动前完全一致。
-- 新表外键引用 orgs / projects / users：CREATE TABLE 时对被引用表短暂持 SHARE ROW EXCLUSIVE 锁（阻塞写、不阻塞读；新表为空无需校验，毫秒级）。
-- pages_vote_closing_idx：普通 CREATE INDEX（sqlx 迁移在事务里，不能 CONCURRENTLY），建索引期间对 pages 持 SHARE 锁
-- （阻塞发布/更新页面，不阻塞读），扫一遍 pages 主表（大字段在 TOAST 不读），只收未删未关闭、带截止时间的投票页，索引很小。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

-- 机器人：project_id 为空 = 组织级（兜底），非空 = 项目自己的群
CREATE TABLE im_webhooks (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
    project_id  uuid,
    name        text NOT NULL,
    kind        text NOT NULL DEFAULT 'wecom',
    url_enc     bytea NOT NULL,                   -- Webhook URL（含 key，属密钥）AES-256-GCM 密文：12 字节 nonce || 密文，密钥由 SECRET_KEY 派生
    url_tail    text NOT NULL,                    -- URL 末 4 位，仅用于界面辨认
    events      text[] NOT NULL,                  -- 订阅的事件大类
    enabled     boolean NOT NULL DEFAULT true,
    created_by  uuid NOT NULL REFERENCES users(id),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    last_status text,                             -- 最近一次发送结果：sent / failed / retrying
    last_error  text,
    last_at     timestamptz,
    CONSTRAINT im_webhooks_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT im_webhooks_name_len CHECK (char_length(name) BETWEEN 1 AND 50),
    CONSTRAINT im_webhooks_kind_check CHECK (kind IN ('wecom')),
    CONSTRAINT im_webhooks_url_tail_len CHECK (char_length(url_tail) <= 4),
    CONSTRAINT im_webhooks_events_check CHECK (events <@ ARRAY['bug', 'story', 'page', 'task_review', 'mcp']::text[]),
    CONSTRAINT im_webhooks_last_status_check CHECK (last_status IS NULL OR last_status IN ('sent', 'failed', 'retrying')),
    CONSTRAINT im_webhooks_last_error_len CHECK (last_error IS NULL OR char_length(last_error) <= 500)
);
-- 路由：项目内事件先按 project_id 找项目机器人，没有再按 org_id 找组织级机器人；也服务设置页列表
CREATE INDEX im_webhooks_project_idx ON im_webhooks (project_id) WHERE project_id IS NOT NULL;
CREATE INDEX im_webhooks_org_idx ON im_webhooks (org_id) WHERE project_id IS NULL;

-- 待发送队列：业务事务里按路由结果每个机器人插一行，后台循环 FOR UPDATE SKIP LOCKED 取出发送
CREATE TABLE im_outbox (
    id              uuid PRIMARY KEY,             -- UUIDv7：按时间有序，清理旧记录按主键范围删
    webhook_id      uuid NOT NULL REFERENCES im_webhooks(id) ON DELETE CASCADE,
    payload         jsonb NOT NULL,               -- {"md": "<企业微信 markdown 正文>"}
    status          text NOT NULL DEFAULT 'pending',
    attempts        integer NOT NULL DEFAULT 0,   -- 已尝试次数（首发 + 重试）
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    error           text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    sent_at         timestamptz,
    CONSTRAINT im_outbox_status_check CHECK (status IN ('pending', 'sent', 'failed')),
    CONSTRAINT im_outbox_payload_object CHECK (jsonb_typeof(payload) = 'object'),
    CONSTRAINT im_outbox_error_len CHECK (error IS NULL OR char_length(error) <= 500)
);
-- 发送循环取到期任务：只索引 pending
CREATE INDEX im_outbox_due_idx ON im_outbox (next_attempt_at) WHERE status = 'pending';
-- 限速：按机器人数最近 1 分钟已发条数（webhook_id 等值 + sent_at 范围）；也供删机器人时外键级联按 webhook_id 找行
CREATE INDEX im_outbox_webhook_sent_idx ON im_outbox (webhook_id, sent_at);

-- 投票截止提醒去重：(页面, 当时的截止时间) 只提醒一次；截止时间被改后按新时间再提醒一次
CREATE TABLE im_vote_reminders (
    page_id    uuid NOT NULL,
    closes_at  timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (page_id, closes_at)
);

-- 后台每分钟扫「2 小时内截止」的投票页：closes_at 范围扫描
CREATE INDEX pages_vote_closing_idx ON pages (closes_at)
    WHERE page_type = 'vote' AND closes_at IS NOT NULL AND deleted_at IS NULL AND closed_at IS NULL;
