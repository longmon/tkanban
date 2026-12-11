//! 个人 IM 机器人（`tkanban im …`）：本机常驻 daemon 直连企业微信智能机器人 / 飞书应用，只认本人，
//! 把 IM 消息转给这台电脑上的 Claude Code。与看板网站上的共用机器人互不相干。仅 Linux / macOS。
pub mod approve;
pub mod bot;
pub mod bridge;
pub mod channel;
pub mod cli;
pub mod conf;
pub mod daemon;
pub mod feishu;
pub mod guard;
pub mod headless;
pub mod ipc;
pub mod netenv;
pub mod qr;
pub mod redact;
pub mod setup;
pub mod wecom;
pub mod wizard;

/// daemon 日志（只记元数据，不记正文）
pub fn log(line: &str) {
    daemon::log(line);
}

#[cfg(test)]
mod vectors;
