SET LOCAL lock_timeout = '5s';

-- 0018 事项类型与阶段：新增四张表，旧需求归入内置需求类型，回填阶段、关联页面和分类型编号。
-- requirements / requirement_links / requirement_events 的 ALTER TABLE 取得 ACCESS EXCLUSIVE 锁并持有到事务提交；
-- 新表外键对被引用表取得 SHARE ROW EXCLUSIVE 锁，回填 UPDATE 同时锁住被改行，期间会阻塞相关写入。
-- CHECK 按 DROP + ADD NOT VALID + VALIDATE 更新；回填包含已软删页面，旧历史事件原样保留。
-- lock_timeout：拿不到锁 5 秒即失败退出；回滚 SQL 见 docs/design.md §3.3。

CREATE TABLE item_types (
    id             uuid PRIMARY KEY,
    org_id         uuid NOT NULL REFERENCES orgs(id) ON DELETE CASCADE,
    builtin        text,
    name           text NOT NULL,
    prefix         text NOT NULL,
    default_stages text[] NOT NULL DEFAULT '{}',
    position       integer NOT NULL DEFAULT 0,
    disabled_at    timestamptz,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT item_types_org_id_key UNIQUE (org_id, id),
    CONSTRAINT item_types_org_prefix_key UNIQUE (org_id, prefix),
    CONSTRAINT item_types_org_name_key UNIQUE (org_id, name),
    CONSTRAINT item_types_org_builtin_key UNIQUE (org_id, builtin),
    CONSTRAINT item_types_builtin_check CHECK (builtin IS NULL OR builtin IN ('story', 'incident', 'bug')),
    CONSTRAINT item_types_name_len CHECK (char_length(name) BETWEEN 1 AND 20),
    CONSTRAINT item_types_prefix_format CHECK (prefix ~ '^[A-Z][A-Z0-9]{1,9}$'),
    CONSTRAINT item_types_stages_max CHECK (cardinality(default_stages) <= 20)
);

CREATE TABLE project_item_types (
    org_id         uuid NOT NULL,
    project_id     uuid NOT NULL,
    type_id        uuid NOT NULL,
    default_stages text[] NOT NULL,
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, type_id),
    CONSTRAINT project_item_types_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE,
    CONSTRAINT project_item_types_type_fk FOREIGN KEY (org_id, type_id) REFERENCES item_types (org_id, id) ON DELETE CASCADE,
    CONSTRAINT project_item_types_stages_max CHECK (cardinality(default_stages) <= 20)
);

CREATE TABLE requirement_stages (
    id       uuid PRIMARY KEY,
    org_id   uuid NOT NULL,
    page_id  uuid NOT NULL,
    name     text NOT NULL,
    position integer NOT NULL,
    CONSTRAINT requirement_stages_page_id_key UNIQUE (page_id, id),
    CONSTRAINT requirement_stages_page_name_key UNIQUE (page_id, name) DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT requirement_stages_req_fk FOREIGN KEY (org_id, page_id) REFERENCES requirements (org_id, page_id) ON DELETE CASCADE,
    CONSTRAINT requirement_stages_name_len CHECK (char_length(name) BETWEEN 1 AND 20)
);
CREATE INDEX requirement_stages_page_pos_idx ON requirement_stages (page_id, position);

CREATE TABLE item_counters (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    type_id    uuid NOT NULL REFERENCES item_types(id) ON DELETE CASCADE,
    last_no    integer NOT NULL,
    PRIMARY KEY (project_id, type_id)
);

-- 每个已有组织各自一套内置类型，包含已软删组织。
INSERT INTO item_types (id, org_id, builtin, name, prefix, default_stages, position)
SELECT gen_random_uuid(), o.id, t.builtin, t.name, t.prefix, t.default_stages, t.position
FROM orgs o
CROSS JOIN (VALUES
    ('story', '需求', 'STORY', ARRAY['需求', '需求确认', '定版需求', '接口文档', '设计输出', '验收', '上线计划'], 0),
    ('incident', '异常排查', 'INC', ARRAY['收集现象', '查日志', '结论', '处理'], 1)
) AS t(builtin, name, prefix, default_stages, position);

ALTER TABLE requirements ADD COLUMN type_id uuid, ADD COLUMN current_stage_id uuid;
UPDATE requirements rq SET type_id = t.id
FROM item_types t WHERE t.org_id = rq.org_id AND t.builtin = 'story';
ALTER TABLE requirements ALTER COLUMN type_id SET NOT NULL;

-- 每条旧需求保存当时的默认阶段副本，后续改类型模板不影响已有事项。
INSERT INTO requirement_stages (id, org_id, page_id, name, position)
SELECT gen_random_uuid(), rq.org_id, rq.page_id, s.name, s.ordinality - 1
FROM requirements rq
JOIN item_types t ON t.org_id = rq.org_id AND t.id = rq.type_id
CROSS JOIN LATERAL unnest(t.default_stages) WITH ORDINALITY AS s(name, ordinality);

-- 必须在覆盖旧状态之前决定当前阶段。
UPDATE requirements rq SET current_stage_id = s.id
FROM requirement_stages s
WHERE s.org_id = rq.org_id AND s.page_id = rq.page_id
  AND s.name = CASE rq.status
      WHEN 'developing' THEN '接口文档'
      WHEN 'in_review' THEN '验收'
      WHEN 'done' THEN '上线计划'
      ELSE '需求确认'
  END;

ALTER TABLE requirements DROP CONSTRAINT requirements_status_check;
UPDATE requirements SET status = CASE WHEN status IN ('done', 'rejected', 'on_hold') THEN status ELSE 'active' END;
ALTER TABLE requirements
    ALTER COLUMN status SET DEFAULT 'active',
    ADD CONSTRAINT requirements_status_check CHECK (status IN ('active', 'done', 'on_hold', 'rejected')) NOT VALID;
ALTER TABLE requirements VALIDATE CONSTRAINT requirements_status_check;

ALTER TABLE requirements
    ADD CONSTRAINT requirements_type_fk FOREIGN KEY (org_id, type_id) REFERENCES item_types (org_id, id),
    ADD CONSTRAINT requirements_stage_fk FOREIGN KEY (page_id, current_stage_id)
        REFERENCES requirement_stages (page_id, id) ON DELETE SET NULL (current_stage_id);
ALTER TABLE requirements
    DROP CONSTRAINT requirements_project_number_key,
    ADD CONSTRAINT requirements_project_type_number_key UNIQUE (project_id, type_id, number);

-- 原计数器保留，下一条需求沿用已有最大分配号。
INSERT INTO item_counters (project_id, type_id, last_no)
SELECT c.project_id, t.id, c.last_no
FROM requirement_counters c
JOIN item_types t ON t.org_id = c.org_id AND t.builtin = 'story';

ALTER TABLE requirement_links
    ADD COLUMN stage_id uuid,
    ADD CONSTRAINT requirement_links_stage_fk FOREIGN KEY (page_id, stage_id)
        REFERENCES requirement_stages (page_id, id) ON DELETE SET NULL (stage_id);
UPDATE requirement_links l SET stage_id = s.id
FROM pages p, requirement_stages s
WHERE p.org_id = l.org_id AND p.id = l.linked_page_id
  AND s.org_id = l.org_id AND s.page_id = l.page_id
  AND s.name = CASE p.page_type
      WHEN 'vote' THEN '需求确认'
      WHEN 'api_doc' THEN '接口文档'
      WHEN 'task_tree' THEN '上线计划'
  END;

ALTER TABLE requirement_events
    DROP CONSTRAINT requirement_events_action_check,
    ADD CONSTRAINT requirement_events_action_check CHECK (action IN
        ('created', 'claimed', 'status', 'group_created', 'assigned', 'edited', 'stage', 'stages_edited')) NOT VALID;
ALTER TABLE requirement_events VALIDATE CONSTRAINT requirement_events_action_check;
