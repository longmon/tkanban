-- 0022 企业微信机器人链接指纹：不同组织不能绑同一个 Webhook（以 key 为准）。契约见 docs/api.md §7.15、docs/design.md §3.3「IM 推送」。
-- url_fp = HMAC-SHA256(HMAC-SHA256(SECRET_KEY, "im-webhook-fp/v1"), key)，32 字节。SECRET_KEY 在 SQL 里拿不到，
-- 本迁移只加可空列和索引、不回填；存量行由服务启动后的后台任务（im::backfill_fp，启动时一次、之后每小时）补算，
-- 补算后跨组织重复的行一律停用并写 last_error 提示管理员处理，不删除。
-- 唯一性（同一 url_fp 只能属于一个组织，同组织内组织级 / 项目级可复用）由写入时事务级 advisory 锁 + 检查保证，见 routes/im.rs claim_url。
-- 补算扫 url_fp IS NULL 不另建索引：机器人表每个组织只有几行，全表扫描毫秒级。
-- ALTER TABLE ADD COLUMN（可空、无默认值）只改元数据；CREATE INDEX 对 im_webhooks 持 SHARE 锁（表很小，毫秒级，只阻塞机器人增改）。
-- lock_timeout：拿不到锁 5 秒即失败退出。
SET LOCAL lock_timeout = '5s';

ALTER TABLE im_webhooks ADD COLUMN url_fp bytea;

-- 用途：写入时按 url_fp 等值查「其他组织是否已占用该链接」，以及启动补算后按 url_fp 分组找跨组织重复
CREATE INDEX im_webhooks_url_fp_idx ON im_webhooks (url_fp) WHERE url_fp IS NOT NULL;
