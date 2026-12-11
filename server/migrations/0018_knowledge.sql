-- 0018 知识库：把已完成的需求、修好/关闭的 Bug、文档页面、成员直接提交的内容由大模型提炼成大白话。契约见 docs/api.md §7.13、docs/design.md §3.3「知识库」。
-- 只新建一张表与索引，不改任何已有表、不回填数据：上线后只对新发生的事件入队。
-- 外键引用 orgs / projects / users：CREATE TABLE 时对被引用表短暂持 SHARE ROW EXCLUSIVE 锁（阻塞这些表的写入，不阻塞读；新表为空无需校验，毫秒级）。
-- 大模型配置存在 system_settings（0015）的 key = 'kb_llm' 行里，不需要新表。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

CREATE TABLE knowledge_entries (
    id              uuid PRIMARY KEY,                 -- uuid v7，列表按 id 倒序即按创建时间倒序
    org_id          uuid NOT NULL REFERENCES orgs (id) ON DELETE CASCADE,
    project_id      uuid,                             -- submitted 可不填项目（组织成员可见）；其余类型 = 来源所在项目
    source_type     text NOT NULL,                    -- story 需求 / bug / page 文档页面 / submitted 成员直接提交
    source_id       uuid NOT NULL,                    -- 需求/页面 = pages.id，bug = bugs.id，submitted = 本行 id
    title           text NOT NULL,
    summary         text NOT NULL DEFAULT '',         -- 大白话正文（Markdown）；pending 首次生成前为空
    tags            text[] NOT NULL DEFAULT '{}',
    raw             text,                             -- 仅 submitted：提交的原文（提炼的输入）
    status          text NOT NULL DEFAULT 'pending',  -- pending 待提炼 / ready 已提炼 / failed 失败 / manual 人工改过（来源更新不再覆盖）
    model           text,                             -- 实际产出该摘要的模型（服务端回退时可能与配置不同）
    error           text,
    attempts        integer NOT NULL DEFAULT 0,
    next_attempt_at timestamptz,                      -- pending 时下一次可处理时间；处理中被设为租约到期时间
    created_by      uuid REFERENCES users (id) ON DELETE SET NULL,
    edited_by       uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    -- 同一来源只保留一条；入队用 ON CONFLICT (source_type, source_id) 覆盖
    CONSTRAINT knowledge_entries_source_key UNIQUE (source_type, source_id),
    -- project_id 为空时（MATCH SIMPLE）不检查；项目硬删时级联删除
    CONSTRAINT knowledge_entries_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT knowledge_entries_source_type_check CHECK (source_type IN ('story', 'bug', 'page', 'submitted')),
    CONSTRAINT knowledge_entries_status_check CHECK (status IN ('pending', 'ready', 'failed', 'manual')),
    CONSTRAINT knowledge_entries_project_required CHECK (project_id IS NOT NULL OR source_type = 'submitted'),
    CONSTRAINT knowledge_entries_title_len CHECK (char_length(title) BETWEEN 1 AND 200),
    CONSTRAINT knowledge_entries_summary_size CHECK (octet_length(summary) <= 65536),
    CONSTRAINT knowledge_entries_raw_size CHECK (raw IS NULL OR octet_length(raw) <= 262144),
    CONSTRAINT knowledge_entries_tags_len CHECK (cardinality(tags) <= 10),
    CONSTRAINT knowledge_entries_error_len CHECK (error IS NULL OR char_length(error) <= 2000)
);
-- 列表：按组织 / 按项目，id 倒序分页（WHERE org_id = ANY(..) ORDER BY id DESC、WHERE project_id = $ ORDER BY id DESC）
CREATE INDEX knowledge_entries_org_idx ON knowledge_entries (org_id, id DESC);
CREATE INDEX knowledge_entries_project_idx ON knowledge_entries (project_id, id DESC) WHERE project_id IS NOT NULL;
-- 后台取待处理任务：WHERE status = 'pending' AND next_attempt_at <= now() ORDER BY next_attempt_at（部分索引只含待处理行，很小）
CREATE INDEX knowledge_entries_pending_idx ON knowledge_entries (next_attempt_at) WHERE status = 'pending';
