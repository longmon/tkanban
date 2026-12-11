-- 0025 临时链接第三种访问方式「邮箱申请」。契约见 docs/api.md §11、docs/design.md §5.3「邮箱申请」。
-- 1) share_links.access_mode：direct 直接访问 / password 密码 / email_request 邮箱申请（发布者审批后把专属授权链接发到申请邮箱）。
--    share_links.token_enc：仅 email_request，主链接 token 的密文（SECRET_KEY 加密），审批时拼邮件里的链接用；
--    该模式下主 token 只能打开申请表、看不到内容，内容由每个邮箱的专属授权控制。
--    ADD COLUMN 带常量默认值只改目录（PG11+ 不重写表）；CHECK 校验与回填各扫一遍 share_links（临时链接表很小，毫秒级）。
-- 2) share_access_requests：申请记录，同时是专属授权（approved 行 = 一个邮箱的授权；token 只存 sha256，明文只出现在邮件里）。
-- 3) im_webhooks_events_check 加 share_request 事件（新事件，已有机器人不会自动订阅）：先 NOT VALID 再 VALIDATE，VALIDATE 不阻塞读写。
-- ALTER TABLE 取 ACCESS EXCLUSIVE 锁持有到事务提交；lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

ALTER TABLE share_links
    ADD COLUMN access_mode text NOT NULL DEFAULT 'direct',
    ADD COLUMN token_enc bytea,
    ADD CONSTRAINT share_links_access_mode_check CHECK (access_mode IN ('direct', 'password', 'email_request')),
    ADD CONSTRAINT share_links_token_enc_check CHECK (access_mode <> 'email_request' OR token_enc IS NOT NULL);
UPDATE share_links SET access_mode = 'password' WHERE password_hash IS NOT NULL;

CREATE TABLE share_access_requests (
    id               uuid PRIMARY KEY,
    org_id           uuid NOT NULL,
    page_id          uuid NOT NULL,
    share_link_id    uuid NOT NULL,
    email            text NOT NULL,                -- trim + 小写
    name             text NOT NULL DEFAULT '',
    reason           text NOT NULL DEFAULT '',
    status           text NOT NULL DEFAULT 'pending',  -- pending → approved → revoked；pending → rejected
    ip               inet,                         -- 最近一次申请的 IP
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),  -- 重复申请（pending 时）只刷新这个
    decided_by       uuid REFERENCES users(id),
    decided_at       timestamptz,
    grant_token_hash bytea,                        -- 邮件里专属 token 的 sha256；同意时写入（授权有效期内可多次兑换 grant）
    grant_expires_at timestamptz,                  -- 授权到期（≤ 主链接到期）
    token_first_used_at timestamptz,               -- 首次用邮件链接兑换 grant 的时间（审计用）
    token_last_used_at  timestamptz,               -- 最近一次兑换时间
    token_use_count     integer NOT NULL DEFAULT 0,  -- 兑换次数
    CONSTRAINT share_access_requests_link_fk FOREIGN KEY (org_id, page_id, share_link_id)
        REFERENCES share_links (org_id, page_id, id) ON DELETE CASCADE,
    CONSTRAINT share_access_requests_status_check CHECK (status IN ('pending', 'approved', 'rejected', 'revoked')),
    CONSTRAINT share_access_requests_email_len CHECK (char_length(email) BETWEEN 3 AND 254),
    CONSTRAINT share_access_requests_name_len CHECK (char_length(name) <= 50),
    CONSTRAINT share_access_requests_reason_len CHECK (char_length(reason) <= 500),
    CONSTRAINT share_access_requests_token_hash_len CHECK (grant_token_hash IS NULL OR octet_length(grant_token_hash) = 32),
    CONSTRAINT share_access_requests_grant_check CHECK (status NOT IN ('approved', 'revoked') OR (grant_token_hash IS NOT NULL AND grant_expires_at IS NOT NULL))
);
-- 同一链接同一邮箱最多一条待审批（重复申请走 ON CONFLICT 只刷新时间）
CREATE UNIQUE INDEX share_access_requests_pending_key ON share_access_requests (share_link_id, email) WHERE status = 'pending';
-- 邮件 token 定位
CREATE UNIQUE INDEX share_access_requests_token_key ON share_access_requests (grant_token_hash) WHERE grant_token_hash IS NOT NULL;
-- 链接管理页按页面列申请、数待审批
CREATE INDEX share_access_requests_page_idx ON share_access_requests (page_id, created_at DESC);

ALTER TABLE im_webhooks DROP CONSTRAINT im_webhooks_events_check,
    ADD CONSTRAINT im_webhooks_events_check CHECK (events <@ ARRAY['bug', 'story', 'page', 'task_review', 'mcp', 'share_request']::text[]) NOT VALID;
ALTER TABLE im_webhooks VALIDATE CONSTRAINT im_webhooks_events_check;
