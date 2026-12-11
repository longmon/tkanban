-- 0015 用户名注册/登录与系统设置。契约见 docs/api.md §3、§15。
-- users.username：可选的登录名（trim + 小写，3..32 位 a-z 0-9 _ . -，不含 @，所以与邮箱不会混淆）；老用户不回填。
-- users.email 改为可空：按用户名注册/建的账号可以没有邮箱；但邮箱与用户名至少有一个。
-- ADD COLUMN（可空无默认值）与 DROP NOT NULL 只改元数据；两个 CHECK 与 UNIQUE 会在 ACCESS EXCLUSIVE 锁内扫一遍 users、
-- 建一个全 NULL 的唯一索引（users 行数为千级，毫秒级完成）。UNIQUE (username) 的索引同时供登录按用户名查找使用。
-- system_settings：超管可改的全站设置（key → jsonb）。没有行 = 用代码里的默认值（signup_mode 默认 email，与旧行为一致）。
-- lock_timeout：拿不到 users 的 ACCESS EXCLUSIVE 锁 5 秒即失败退出，不会长时间排队阻塞全站登录/鉴权。
SET LOCAL lock_timeout = '5s';

ALTER TABLE users
    ADD COLUMN username text,
    ALTER COLUMN email DROP NOT NULL,
    ADD CONSTRAINT users_username_normalized CHECK (username = lower(username) AND username ~ '^[a-z0-9_.-]{3,32}$'),
    ADD CONSTRAINT users_username_key UNIQUE (username),
    ADD CONSTRAINT users_email_or_username CHECK (email IS NOT NULL OR username IS NOT NULL);

CREATE TABLE system_settings (
    key        text PRIMARY KEY,
    value      jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid REFERENCES users (id) ON DELETE SET NULL
);
