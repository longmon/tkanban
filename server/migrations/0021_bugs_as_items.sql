SET LOCAL lock_timeout = '5s';

-- 0021 Bug 并入事项：沿用 Bug id、编号、附件存储位置和历史 id，旧表改名保留。
-- ALTER TABLE 取得 ACCESS EXCLUSIVE 锁并持有到事务提交；新增外键对被引用表取得
-- SHARE ROW EXCLUSIVE 锁，回填期间会阻塞相关写入。拿锁超过 5 秒即失败；回滚见 docs/design.md §3.3。
-- 先锁住六张旧表，避免复制期间仍有旧接口写入，导致最后改名时遗漏数据。
LOCK TABLE bugs, bug_counters, bug_assignees, bug_files, bug_comments, bug_events IN ACCESS EXCLUSIVE MODE;

ALTER TABLE requirements
    ADD COLUMN severity text NULL CHECK (severity IN ('critical', 'major', 'normal', 'minor')),
    ADD COLUMN source text NOT NULL DEFAULT 'web' CHECK (source IN ('web', 'mcp', 'api')),
    ADD COLUMN env jsonb NULL CHECK (env IS NULL OR (jsonb_typeof(env) = 'object' AND octet_length(env::text) <= 65536));

CREATE TABLE item_comments (
    id         uuid PRIMARY KEY,
    org_id     uuid NOT NULL,
    page_id    uuid NOT NULL,
    author_id  uuid NOT NULL REFERENCES users(id),
    body       text NOT NULL,
    env        jsonb NULL,
    source     text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT item_comments_req_fk FOREIGN KEY (org_id, page_id) REFERENCES requirements (org_id, page_id) ON DELETE CASCADE,
    CONSTRAINT item_comments_body_size CHECK (octet_length(body) BETWEEN 1 AND 262144),
    CONSTRAINT item_comments_source_check CHECK (source IN ('web', 'mcp', 'api')),
    CONSTRAINT item_comments_env_object CHECK (env IS NULL OR (jsonb_typeof(env) = 'object' AND octet_length(env::text) <= 65536))
);
CREATE INDEX item_comments_page_idx ON item_comments (page_id, created_at);
ALTER TABLE requirement_events
    DROP CONSTRAINT requirement_events_action_check,
    ADD CONSTRAINT requirement_events_action_check CHECK (action IN
        ('created', 'claimed', 'status', 'group_created', 'assigned', 'edited', 'stage', 'stages_edited',
         'comment', 'file_added', 'file_removed', 'bug_status')) NOT VALID;
ALTER TABLE requirement_events VALIDATE CONSTRAINT requirement_events_action_check;
CREATE INDEX requirement_events_bug_stats_idx ON requirement_events (org_id, id)
    WHERE action IN ('bug_status', 'created', 'edited', 'assigned');

INSERT INTO item_types (id, org_id, builtin, name, prefix, default_stages, position)
SELECT gen_random_uuid(), id, 'bug', 'Bug', 'BUG', ARRAY['复现', '定位', '修复', '验证'], 2 FROM orgs;
INSERT INTO pages (id, org_id, project_id, title, page_type, kind, content, visibility, version,
                   accept_responses, created_by, created_at, updated_at)
SELECT id, org_id, project_id, title, 'requirement', 'openui', 'root = Stack([])', 'project', 1,
       false, reporter_id, created_at, updated_at FROM bugs;
INSERT INTO page_versions (org_id, page_id, version, title, kind, content, created_by, created_at)
SELECT org_id, id, 1, title, 'openui', 'root = Stack([])', reporter_id, created_at FROM bugs;
INSERT INTO requirements (page_id, org_id, project_id, number, body, status, type_id,
                          severity, source, env, created_at, updated_at)
SELECT b.id, b.org_id, b.project_id, b.no, b.description,
       CASE b.status WHEN 'closed' THEN 'done' ELSE 'active' END, t.id,
       b.severity, b.source, b.env, b.created_at, b.updated_at
FROM bugs b JOIN item_types t ON t.org_id = b.org_id AND t.builtin = 'bug';
INSERT INTO requirement_stages (id, org_id, page_id, name, position)
SELECT gen_random_uuid(), b.org_id, b.id, s.name, s.ordinality - 1
FROM bugs b JOIN item_types t ON t.org_id = b.org_id AND t.builtin = 'bug'
CROSS JOIN LATERAL unnest(t.default_stages) WITH ORDINALITY AS s(name, ordinality);
UPDATE requirements r SET current_stage_id = s.id
FROM bugs b, requirement_stages s
WHERE r.page_id = b.id AND s.page_id = b.id AND s.name = CASE b.status
    WHEN 'open' THEN '复现' WHEN 'in_progress' THEN '修复' ELSE '验证' END;
INSERT INTO requirement_assignees (org_id, page_id, user_id)
SELECT org_id, bug_id, user_id FROM bug_assignees;
INSERT INTO requirement_files (id, org_id, page_id, name, content_type, size, sha256, storage_key, uploaded_by, created_at)
SELECT id, org_id, bug_id, name, content_type, size, sha256, storage_key, uploaded_by, created_at FROM bug_files;
INSERT INTO item_comments (id, org_id, page_id, author_id, body, env, source, created_at)
SELECT id, org_id, bug_id, author_id, body, env, source, created_at FROM bug_comments;
-- 历史的 meta 完整保存原 detail；只有状态事件另外填粗状态及说明。
INSERT INTO requirement_events (id, org_id, page_id, actor_user_id, actor_pat_id, action,
                                from_status, to_status, note, meta, created_at)
SELECT id, org_id, bug_id, actor_user_id, actor_pat_id,
       CASE action WHEN 'updated' THEN 'edited' WHEN 'status' THEN 'bug_status' ELSE action END,
       CASE WHEN action = 'status' THEN CASE detail->>'from' WHEN 'closed' THEN 'done' ELSE 'active' END END,
       CASE WHEN action = 'status' THEN CASE detail->>'to' WHEN 'closed' THEN 'done' ELSE 'active' END END,
       CASE WHEN action = 'status' THEN detail->>'note' END,
       detail, created_at FROM bug_events;
INSERT INTO item_counters (project_id, type_id, last_no)
SELECT c.project_id, t.id, c.last_no FROM bug_counters c
JOIN item_types t ON t.org_id = c.org_id AND t.builtin = 'bug';
ALTER TABLE bugs RENAME TO legacy_bugs;
ALTER TABLE bug_counters RENAME TO legacy_bug_counters;
ALTER TABLE bug_assignees RENAME TO legacy_bug_assignees;
ALTER TABLE bug_files RENAME TO legacy_bug_files;
ALTER TABLE bug_comments RENAME TO legacy_bug_comments;
ALTER TABLE bug_events RENAME TO legacy_bug_events;
