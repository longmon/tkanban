-- 0017 需求关联多个项目（docs/api.md §7.8、docs/design.md §3.3「需求」）。
-- 主项目仍是 pages.project_id / requirements.project_id（编号 STORY-N 按主项目递增），不写进本表；本表只存「关联项目」。
-- 关联项目的成员也能看到需求（可见范围 project 时：能看主项目或任一关联项目），需求出现在关联项目的需求列表里；统计只按主项目计。
-- 只新建表与索引，不改任何已有表、不回填数据：旧需求没有关联项目，行为不变。
-- 新表的外键引用 requirements / projects / users：CREATE TABLE 时对被引用表短暂持 SHARE ROW EXCLUSIVE 锁
-- （阻塞这些表的写入，不阻塞读；新表为空无需校验，毫秒级）。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

CREATE TABLE requirement_projects (
    org_id     uuid NOT NULL,
    page_id    uuid NOT NULL,
    project_id uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by uuid NOT NULL REFERENCES users(id),
    -- 主键 (page_id, project_id)：需求详情 / 可见性判断按 page_id 前缀查本需求的关联项目
    PRIMARY KEY (page_id, project_id),
    -- 需求（页面硬删 → requirements 级联）或项目硬删时级联删除关联
    CONSTRAINT requirement_projects_req_fk FOREIGN KEY (org_id, page_id) REFERENCES requirements (org_id, page_id) ON DELETE CASCADE,
    CONSTRAINT requirement_projects_project_fk FOREIGN KEY (org_id, project_id) REFERENCES projects (org_id, id) ON DELETE CASCADE
);
-- 按项目列需求（GET /pages?project_id= 含关联到该项目的需求），也供删项目时外键级联按项目找行
CREATE INDEX requirement_projects_project_idx ON requirement_projects (project_id, page_id);
