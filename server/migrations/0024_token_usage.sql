-- 0024 页面 / 事项的 AI token 消耗记录。契约见 docs/api.md §7.16、docs/design.md §3.3「Token 消耗」。
-- 每次 publish_page / update_page / update_story_status / update_task 附带 usage 时写入若干行（每个模型一行），只增不改。
-- 事项本身也是一行 pages：直接挂在事项上的记录 page_id = 事项页 id；事项累计 = page_id = 事项
--   + page_id ∈ requirement_links(事项) 的关联页面（requirement_links_not_self 保证不重复计）。
-- 只新建表与索引，不改已有表、不回填。CREATE TABLE 带外键时对 pages / projects / users 短暂持 SHARE ROW EXCLUSIVE 锁
-- （阻塞这些表的写入、不阻塞读；新表为空无需校验，毫秒级）。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

CREATE TABLE token_usage (
    id                    uuid PRIMARY KEY,
    org_id                uuid NOT NULL,
    project_id            uuid NOT NULL,
    page_id               uuid NOT NULL,                -- 页面或事项（事项也是一行 pages）
    source                text NOT NULL,                -- measured 读本地会话记录实测 / estimated AI 自填估算
    client                text NOT NULL,                -- claude-code / unknown
    model                 text,                         -- 模型名，可空（估算时 AI 可能不填）
    input_tokens          bigint NOT NULL,
    output_tokens         bigint NOT NULL,
    cache_read_tokens     bigint NOT NULL DEFAULT 0,
    cache_creation_tokens bigint NOT NULL DEFAULT 0,
    created_by            uuid NOT NULL REFERENCES users(id),
    via_token             uuid,                         -- 通过哪个 PAT 上报（无外键：PAT 吊销后仍保留痕迹）
    created_at            timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT token_usage_page_fk FOREIGN KEY (org_id, page_id) REFERENCES pages (org_id, id) ON DELETE CASCADE,
    CONSTRAINT token_usage_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT token_usage_source_check CHECK (source IN ('measured', 'estimated')),
    CONSTRAINT token_usage_client_check CHECK (client IN ('claude-code', 'unknown')),
    CONSTRAINT token_usage_model_len CHECK (model IS NULL OR char_length(model) BETWEEN 1 AND 100),
    -- 上限与服务端校验一致（单行单项 ≤ 100 亿），防止写入离谱数字
    CONSTRAINT token_usage_tokens_range CHECK (
        input_tokens BETWEEN 0 AND 10000000000 AND output_tokens BETWEEN 0 AND 10000000000 AND
        cache_read_tokens BETWEEN 0 AND 10000000000 AND cache_creation_tokens BETWEEN 0 AND 10000000000)
);
-- 页面详情 / 事项详情的汇总：按 page_id 取（事项再对每个关联页面各探一次），也服务页面硬删时外键级联
CREATE INDEX token_usage_page_idx ON token_usage (page_id);
