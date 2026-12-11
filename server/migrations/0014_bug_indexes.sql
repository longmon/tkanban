-- 0014 Bug 突出改版：「我的 Bug」与计数用的索引（api.md §7.9 GET /api/me/bugs、/api/me/bugs/summary、项目列表 counts）。只加索引，不改表、不回填。
-- bugs 表 0013 刚上线、数据量小，普通 CREATE INDEX 在事务内毫秒级完成；建索引期间持 SHARE 锁（阻塞 bugs 写入，不阻塞读）。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞。
SET LOCAL lock_timeout = '5s';

-- 项目计数（按状态 / 致命数）与「全部未解决」：仅索引扫描
CREATE INDEX bugs_project_status_idx ON bugs (project_id, status) INCLUDE (severity);
-- 「我报告的」
CREATE INDEX bugs_reporter_idx ON bugs (reporter_id, status);
