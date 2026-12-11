-- 0026 附件可存对象存储（S3 / Cloudflare R2 / MinIO）。契约见 docs/api.md §7.8「附件」「对象存储直传」、§13「系统设置 storage」，docs/design.md「附件存储」。
-- 1) requirement_files.storage：local（UPLOAD_DIR/<storage_key>，存量全部是它）/ s3（s3_bucket + s3_key）。
--    每个文件记录自己存在哪，切换后端只影响新文件，老文件留在原地照常读写删。
--    ADD COLUMN 带常量默认值只改目录（PG11+ 不重写表）；CHECK 先 NOT VALID 再 VALIDATE，VALIDATE 只扫一遍、不阻塞读写。
-- 2) file_uploads：MCP 直传的待完成记录（presign 时写入，complete 时删掉并转成 requirement_files）；
--    超过 1 小时未 complete 的由后台清理任务连同对象一起删除。
-- ALTER TABLE 取 ACCESS EXCLUSIVE 锁持有到事务提交；lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞全站读写。
SET LOCAL lock_timeout = '5s';

ALTER TABLE requirement_files
    ADD COLUMN storage text NOT NULL DEFAULT 'local',
    ADD COLUMN s3_bucket text,
    ADD COLUMN s3_key text,
    ADD CONSTRAINT requirement_files_storage_check
        CHECK (storage = 'local' OR (storage = 's3' AND s3_bucket IS NOT NULL AND s3_key IS NOT NULL)) NOT VALID;
ALTER TABLE requirement_files VALIDATE CONSTRAINT requirement_files_storage_check;

CREATE TABLE file_uploads (
    id           uuid PRIMARY KEY,               -- complete 后即 requirement_files.id
    org_id       uuid NOT NULL,
    page_id      uuid NOT NULL,
    name         text NOT NULL,
    content_type text NOT NULL,
    size         bigint NOT NULL CHECK (size > 0),
    sha256       bytea NOT NULL CHECK (octet_length(sha256) = 32),
    storage_key  text NOT NULL UNIQUE,
    s3_bucket    text NOT NULL,
    s3_key       text NOT NULL,
    uploaded_by  uuid NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);
-- 清理任务按时间扫、presign 时按人数未完成数
CREATE INDEX file_uploads_created_idx ON file_uploads (created_at);
CREATE INDEX file_uploads_user_idx ON file_uploads (uploaded_by);
