//! 组织管理员给对话机器人单独指定的模型地址（base_url）的 SSRF 防护（M3）：
//! - 保存时、每次请求前：只允许 https；主机名解析出的所有地址都必须是公网地址（拒绝私网、回环、链路本地、云元数据、CGNAT、组播、保留段及 IPv6 同类）；
//! - 实际连接：专用 HTTP 客户端挂 `PublicResolver`，连接时用的地址就是过滤后的公网地址，防 DNS rebinding（检查与连接之间换解析结果）。
//!
//! 配了 HTTPS_PROXY 时连接走代理、目标由代理解析，`PublicResolver` 管不到（代理本身通常是内网地址，挂上会把代理也拦掉），
//! 只剩请求前的解析检查。ponytail: 代理场景的 rebinding 防护依赖代理侧 ACL，需要时让代理只放行公网。
//! 知识库（超管配置）的地址不经过这里。
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

pub fn v4_public(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local() // 169.254/16，含 169.254.169.254 元数据
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (64..128).contains(&o[1])) // 100.64/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0/24
        || (o[0] == 198 && (18..20).contains(&o[1])) // 198.18/15 基准测试
        || o[0] >= 240) // 240/4 保留
}

pub fn v6_public(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return v4_public(v4);
    }
    let s = ip.segments();
    // 64:ff9b::/96 NAT64：看嵌入的 IPv4
    if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        return v4_public(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 唯一本地（含 fd00:ec2::254 元数据）
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 链路本地
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 站点本地（已废弃）
        || (s[0] == 0x2001 && s[1] == 0x0db8) // 文档
        || s[0..6] == [0, 0, 0, 0, 0, 0]) // ::/96 IPv4 兼容（已废弃）
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v4_public(v),
        IpAddr::V6(v) => v6_public(v),
    }
}

/// 保存时与每次请求前：https、主机名解析出的地址全部是公网
pub async fn check_url(url: &str) -> Result<(), String> {
    let u = reqwest::Url::parse(url).map_err(|_| "地址格式不对".to_string())?;
    if u.scheme() != "https" {
        return Err("必须是 https:// 开头的地址".into());
    }
    let port = u.port_or_known_default().unwrap_or(443);
    let host = u.host_str().ok_or("地址缺少主机名")?;
    let addrs: Vec<IpAddr> = match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| "解析域名超时".to_string())?
            .map_err(|_| format!("解析不到域名 {host}"))?
            .map(|a| a.ip())
            .collect(),
    };
    if addrs.is_empty() {
        return Err("解析不到地址".into());
    }
    if addrs.iter().any(|ip| !is_public(*ip)) {
        return Err("不能指向内网、本机或保留地址".into());
    }
    Ok(())
}

/// 连接时用的解析器：只返回公网地址，一个都没有就失败
pub struct PublicResolver;

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| is_public(a.ip())).collect();
            if addrs.is_empty() {
                return Err(format!("{} 没有可用的公网地址", name.as_str()).into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn proxied() -> bool {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"].iter().any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty()))
}

/// 调组织自带模型用的客户端：不跟随重定向；没有代理时连接只用公网地址
pub fn client() -> reqwest::Client {
    let b = reqwest::Client::builder().timeout(Duration::from_secs(180)).redirect(reqwest::redirect::Policy::none());
    let b = if proxied() { b } else { b.dns_resolver(Arc::new(PublicResolver)) };
    b.build().expect("http client")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_classes() {
        for bad in ["10.1.2.3", "172.16.0.1", "192.168.1.1", "127.0.0.1", "169.254.169.254", "0.0.0.0", "100.64.0.1", "198.18.0.1", "224.0.0.1", "255.255.255.255", "240.0.0.1"] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        for bad in ["::1", "::", "fc00::1", "fd00:ec2::254", "fe80::1", "ff02::1", "::ffff:10.0.0.1", "::ffff:127.0.0.1", "64:ff9b::a9fe:a9fe", "2001:db8::1"] {
            assert!(!is_public(bad.parse().unwrap()), "{bad}");
        }
        for ok in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public(ok.parse().unwrap()), "{ok}");
        }
    }

    #[tokio::test]
    async fn url_checks() {
        for bad in ["http://8.8.8.8", "https://127.0.0.1", "https://10.0.0.1:8443/v1", "https://[::1]", "https://169.254.169.254", "https://localhost", "https://[fd00::1]", "not a url"] {
            assert!(check_url(bad).await.is_err(), "{bad}");
        }
        assert!(check_url("https://8.8.8.8").await.is_ok());
    }

    #[tokio::test]
    async fn resolver_drops_private() {
        use reqwest::dns::Resolve;
        let r = PublicResolver.resolve("localhost".parse().unwrap()).await;
        assert!(r.is_err(), "localhost 只有回环地址，连接时被拒");
    }
}
