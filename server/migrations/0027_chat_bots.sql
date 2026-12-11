-- 对话机器人（docs/design.md §3.3「对话机器人」）：企业微信智能机器人 / 飞书企业自建应用，用户在 IM 里 @机器人 或私聊，和大模型对话。
-- 与推送用的消息机器人（im_webhooks）是两套凭据、两张表。
-- 1) chat_bots：每个组织可配多个；凭据 secret 用 util::seal 加密（用途标签 chat-bot-secret/v1），只存末 4 位明文；
--    llm 为空 = 复用知识库的 LLM 配置，否则 {provider, base_url, model, key_enc, key_last4}（key 同样加密，用途标签 chat-bot-llm-key/v1）。
--    同一个机器人（kind + app_id）全站只能配一次：企业微信每个机器人只能有一个长连接，跨组织重复配置会互相挤掉。
-- 2) chat_bindings：(机器人, IM 用户 id) → 看板用户；一个看板用户在一个机器人下只能绑一个 IM 账号。
-- 3) chat_bind_codes：个人设置里生成的一次性绑定码（只存 sha256），10 分钟有效，每人同时只有一个。
-- 4) chat_usage_daily：按 (组织, 日, 用户) 累计 token，做每人 / 每组织每日额度；shared_tokens 是其中用共享知识库 key 的部分，全站每日上限只算它。
-- 5) chat_qr_jobs：扫码创建任务的状态（device_code / scode 只在发起实例的内存里，不入库）；任意实例都能查状态，1 天后清理。
--    chat_bots.lease_owner / lease_until：同一机器人只由一个实例连接的租约（每 20 秒续约、60 秒过期），不占数据库连接。
--    chat_bots.cred_source 记凭据来源（manual 手动填 / qr 扫码创建），brand 记飞书租户品牌（feishu / lark，决定开放平台域名）。
-- 全部是新表，lock_timeout 只防外键引用的 orgs / users 上拿锁排队。
SET LOCAL lock_timeout = '5s';

CREATE TABLE chat_bots (
    id                uuid PRIMARY KEY,
    org_id            uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    name              text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    kind              text NOT NULL CHECK (kind IN ('wecom_aibot', 'feishu_app')),
    app_id            text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 200),   -- 企业微信 bot_id / 飞书 app_id
    secret_enc        text NOT NULL,
    secret_tail       text NOT NULL,
    cred_source       text NOT NULL DEFAULT 'manual' CHECK (cred_source IN ('manual', 'qr')),
    brand             text NOT NULL DEFAULT 'feishu' CHECK (brand IN ('feishu', 'lark')),
    enabled           boolean NOT NULL DEFAULT true,
    group_enabled     boolean NOT NULL DEFAULT false,                                 -- 群聊里是否响应（只响应已绑定成员），默认关
    group_allowlist   text[] NOT NULL DEFAULT '{}',                                   -- 非空时只在这些群（chatid）里响应
    llm               jsonb,
    user_daily_tokens bigint NOT NULL DEFAULT 200000 CHECK (user_daily_tokens BETWEEN 1000 AND 100000000),
    org_daily_tokens  bigint NOT NULL DEFAULT 2000000 CHECK (org_daily_tokens BETWEEN 1000 AND 10000000000),
    created_by        uuid,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    last_status       text,                                                           -- connected / error
    last_error        text,
    last_at           timestamptz,
    lease_owner       uuid,                                                           -- 持有连接的实例 id（租约，见 chat/mod.rs）
    lease_until       timestamptz,
    CONSTRAINT chat_bots_app_key UNIQUE (kind, app_id)
);
CREATE INDEX chat_bots_org_idx ON chat_bots (org_id);

CREATE TABLE chat_bindings (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL,
    bot_id      uuid NOT NULL REFERENCES chat_bots (id) ON DELETE CASCADE,
    im_user_id  text NOT NULL CHECK (char_length(im_user_id) BETWEEN 1 AND 200),
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT chat_bindings_im_key UNIQUE (bot_id, im_user_id),
    CONSTRAINT chat_bindings_user_key UNIQUE (bot_id, user_id)
);
CREATE INDEX chat_bindings_user_idx ON chat_bindings (user_id);

CREATE TABLE chat_bind_codes (
    code_hash   bytea PRIMARY KEY,
    user_id     uuid NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    expires_at  timestamptz NOT NULL
);
CREATE INDEX chat_bind_codes_expires_idx ON chat_bind_codes (expires_at);

CREATE TABLE chat_usage_daily (
    org_id   uuid NOT NULL,
    day      date NOT NULL,
    user_id  uuid NOT NULL,
    tokens   bigint NOT NULL DEFAULT 0,
    shared_tokens bigint NOT NULL DEFAULT 0,                                         -- 其中用共享知识库 key 的部分（全站每日上限只算它）
    PRIMARY KEY (org_id, day, user_id)
);
CREATE INDEX chat_usage_daily_day_idx ON chat_usage_daily (day);

CREATE TABLE chat_qr_jobs (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    user_id     uuid NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('wecom_aibot', 'feishu_app')),
    name        text NOT NULL,
    status      text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'success', 'denied', 'expired', 'failed')),
    bot_id      uuid,
    error       text,
    test_ok     boolean,
    test_error  text,
    expires_at  timestamptz NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX chat_qr_jobs_created_idx ON chat_qr_jobs (created_at);
