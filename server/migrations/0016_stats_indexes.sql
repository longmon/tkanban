-- 0016 工作台仪表盘 GET /api/me/stats（docs/api.md §7.11）用的两条部分索引：按组织做 id（UUIDv7，即时间）范围扫描状态类事件。只加索引，不改表、不回填。
-- 普通 CREATE INDEX：建索引期间对 requirement_events / bug_events 持 SHARE 锁（阻塞这两张表的写入即改状态 / 改 Bug，不阻塞读），
-- 两表为只增的历史表、数据量小，事务内秒级以内完成。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞写入。
SET LOCAL lock_timeout = '5s';

-- 需求完成 / 关闭 / 重开（status）、认领（claimed）、改指派（assigned）
CREATE INDEX requirement_events_org_stats_idx ON requirement_events (org_id, id) WHERE action IN ('status', 'assigned', 'claimed');
-- Bug 关闭 / 重开（status）与当时指派人来源（created / updated）
CREATE INDEX bug_events_org_stats_idx ON bug_events (org_id, id) WHERE action IN ('status', 'created', 'updated');
