-- 0023 IM 推送支持飞书群自定义机器人（kind = 'feishu'）。契约见 docs/api.md §7.15、docs/design.md §3.3「IM 推送」。
-- kind 约束放宽为 wecom / feishu；新增可空列 secret_enc（飞书「签名校验」密钥，AES-256-GCM 密文，util::seal 用途标签 im-webhook-sign/v1）
-- 和 secret_tail（密钥末 4 位，仅用于界面辨认）。只有飞书机器人能有签名密钥。
-- 不回填、不改已有行：存量全是 wecom、secret 为空，满足新约束。url_fp 算法不变（只取企业微信 key / 飞书 token），跨组织唯一不分 kind。
-- 一条 ALTER TABLE 对 im_webhooks 持 ACCESS EXCLUSIVE 锁：加可空列只改元数据；两个 CHECK 需扫全表校验，机器人表每个组织只有几行，毫秒级。
-- lock_timeout：拿不到锁 5 秒即失败退出，不会长时间排队阻塞。
SET LOCAL lock_timeout = '5s';

ALTER TABLE im_webhooks
    DROP CONSTRAINT im_webhooks_kind_check,
    ADD CONSTRAINT im_webhooks_kind_check CHECK (kind IN ('wecom', 'feishu')),
    ADD COLUMN secret_enc bytea,
    ADD COLUMN secret_tail text,
    ADD CONSTRAINT im_webhooks_secret_kind CHECK (secret_enc IS NULL OR kind = 'feishu'),
    ADD CONSTRAINT im_webhooks_secret_tail CHECK ((secret_enc IS NULL) = (secret_tail IS NULL) AND (secret_tail IS NULL OR char_length(secret_tail) <= 4));
