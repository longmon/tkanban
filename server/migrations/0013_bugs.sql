-- 0013 Bug 管理：项目下的独立实体（不是 page_type，不进 pages 表、不出现在页面墙）。契约见 docs/api.md §7.9、docs/design.md §3.3「Bug」。
-- 只新建表与索引，不改任何已有表、不回填数据：旧页面、旧需求行为不变。
-- 新表的外键引用 projects / users / memberships：CREATE TABLE 时对被引用表短暂持 SHARE ROW EXCLUSIVE 锁
-- （阻塞这些表的写入，不阻塞读；新表为空无需校验，毫秒级）。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

-- Bug 编号计数器：每个项目一行，写法同 requirement_counters（行锁串行化同项目并发创建，回滚会空号，可接受）
CREATE TABLE bug_counters (
    org_id     uuid NOT NULL,
    project_id uuid PRIMARY KEY,
    last_no    integer NOT NULL,
    CONSTRAINT bug_counters_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bug_counters_positive CHECK (last_no >= 1)
);

CREATE TABLE bugs (
    id          uuid PRIMARY KEY,
    org_id      uuid NOT NULL,
    project_id  uuid NOT NULL,
    no          integer NOT NULL,                 -- 项目内编号，显示为 BUG-<no>
    title       text NOT NULL,
    description text NOT NULL DEFAULT '',         -- Markdown（图片引用本 Bug 的附件 inline 地址）
    severity    text NOT NULL DEFAULT 'normal',
    status      text NOT NULL DEFAULT 'open',
    source      text NOT NULL,                    -- 服务端判定：web / mcp / api
    reporter_id uuid NOT NULL REFERENCES users(id),
    env         jsonb NOT NULL DEFAULT '{}',      -- 规范化后的环境信息（branch / commit_hash / commit_log / dirty / app_version / os / extra）
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bugs_org_id_key UNIQUE (org_id, id),
    -- 也是列表索引：WHERE project_id = $1 ORDER BY no DESC 反向扫描
    CONSTRAINT bugs_project_no_key UNIQUE (project_id, no),
    CONSTRAINT bugs_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bugs_no_positive CHECK (no >= 1),
    CONSTRAINT bugs_title_len CHECK (char_length(title) BETWEEN 1 AND 200),
    CONSTRAINT bugs_description_size CHECK (octet_length(description) <= 262144),
    CONSTRAINT bugs_severity_check CHECK (severity IN ('critical', 'major', 'normal', 'minor')),
    CONSTRAINT bugs_status_check CHECK (status IN ('open', 'in_progress', 'fixed', 'closed')),
    CONSTRAINT bugs_source_check CHECK (source IN ('web', 'mcp', 'api')),
    CONSTRAINT bugs_env_object CHECK (jsonb_typeof(env) = 'object' AND octet_length(env::text) <= 65536)
);

-- 指派：只能是组织成员（移出组织级联删除）；同一 Bug 不重复
CREATE TABLE bug_assignees (
    org_id  uuid NOT NULL,
    bug_id  uuid NOT NULL,
    user_id uuid NOT NULL,
    PRIMARY KEY (bug_id, user_id),
    CONSTRAINT bug_assignees_bug_fk FOREIGN KEY (org_id, bug_id) REFERENCES bugs (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bug_assignees_user_fk FOREIGN KEY (org_id, user_id) REFERENCES memberships (org_id, user_id) ON DELETE CASCADE
);
-- 移出组织时外键级联按人找行
CREATE INDEX bug_assignees_user_idx ON bug_assignees (user_id);

-- 附件：同 requirement_files（UPLOAD_DIR/<storage_key>，key 服务端随机）
CREATE TABLE bug_files (
    id           uuid PRIMARY KEY,
    org_id       uuid NOT NULL,
    project_id   uuid NOT NULL,                   -- 冗余自 bugs.project_id（Bug 不会换项目），供项目总量配额 sum(size)
    bug_id       uuid NOT NULL,
    name         text NOT NULL,
    content_type text NOT NULL,
    size         bigint NOT NULL,
    sha256       bytea NOT NULL,
    storage_key  text NOT NULL,
    uploaded_by  uuid NOT NULL REFERENCES users(id),
    created_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bug_files_storage_key_key UNIQUE (storage_key),
    CONSTRAINT bug_files_bug_fk FOREIGN KEY (org_id, bug_id) REFERENCES bugs (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bug_files_name_len CHECK (char_length(name) BETWEEN 1 AND 200),
    CONSTRAINT bug_files_size_check CHECK (size >= 0),
    CONSTRAINT bug_files_sha_len CHECK (octet_length(sha256) = 32),
    CONSTRAINT bug_files_key_format CHECK (storage_key ~ '^[A-Za-z0-9_-]{20,64}$')
);
CREATE INDEX bug_files_bug_idx ON bug_files (bug_id, created_at);
-- 项目配额：sum(size) 走仅索引扫描
CREATE INDEX bug_files_project_idx ON bug_files (project_id) INCLUDE (size);

-- 评论：可带当时的环境信息（复现时的分支 / 提交）
CREATE TABLE bug_comments (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL,
    bug_id     uuid NOT NULL,
    author_id  uuid NOT NULL REFERENCES users(id),
    body       text NOT NULL,
    env        jsonb,
    source     text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bug_comments_bug_fk FOREIGN KEY (org_id, bug_id) REFERENCES bugs (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bug_comments_body_size CHECK (octet_length(body) BETWEEN 1 AND 262144),
    CONSTRAINT bug_comments_source_check CHECK (source IN ('web', 'mcp', 'api')),
    CONSTRAINT bug_comments_env_object CHECK (env IS NULL OR (jsonb_typeof(env) = 'object' AND octet_length(env::text) <= 65536))
);
CREATE INDEX bug_comments_bug_idx ON bug_comments (bug_id, created_at);

-- 历史：只增不改
CREATE TABLE bug_events (
    id            uuid PRIMARY KEY,
    org_id        uuid NOT NULL,
    bug_id        uuid NOT NULL,
    actor_user_id uuid REFERENCES users(id),
    actor_pat_id  uuid,                           -- 经哪个令牌操作（无外键：令牌吊销后仍保留痕迹）
    action        text NOT NULL,
    detail        jsonb NOT NULL DEFAULT '{}',
    created_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bug_events_bug_fk FOREIGN KEY (org_id, bug_id) REFERENCES bugs (org_id, id) ON DELETE CASCADE,
    CONSTRAINT bug_events_action_check CHECK (action IN ('created', 'updated', 'status', 'comment', 'file_added', 'file_removed'))
);
CREATE INDEX bug_events_bug_idx ON bug_events (bug_id, created_at);
