//! 控制台口令与来源校验：口令读取、常量时间比较、Origin/Host 一致性、loopback 判定，
//! 外加两条来自 fork 的加固——无口令模式下校验 `Host`（防 DNS Rebinding）、
//! 口令失败按来源 IP 限流（防慢慢磨口令）。

/// 启动 Web 控制台。
/// 控制台口令。配置 `server.token`（env `PACE_FORGE_TOKEN`）后，受保护的
/// 请求必须带 `X-Pace-Token` 请求头。
///
/// 不设置时只允许本机访问——绑 0.0.0.0 又没有口令，等于把「登录/提交/删账号」
/// 暴露给同网段任意主机，密码还是明文 HTTP 传的。
pub(super) fn auth_token() -> Option<String> {
    // 原文直用（不 trim）：带空格的口令也是合法口令，与旧实现逐字节一致
    let cfg = crate::config::global();
    let t = &cfg.server.token;
    (!t.is_empty()).then(|| t.clone())
}

/// 请求来源是否本机。
///
/// 覆盖整个 `127.0.0.0/8`、`::1`，以及 IPv4-mapped 形态 `::ffff:127.x.x.x`：
/// 服务绑在 `[::]` 时，本机用 IPv4 回环访问，对端看到的正是 mapped 地址。
/// 早先只精确匹配了 `::ffff:127.0.0.1` 一个值，`127.0.0.2` 这类会被误判成远程。
pub(super) fn is_loopback(remote: &str) -> bool {
    use std::net::IpAddr;
    let r = remote.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = r.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    // 解析不出来时退回字符串判据（宁可严格）
    r.starts_with("127.") || r == "::1"
}

/// `Host` 头是否指向本机（`localhost` / `127.x` / `::1`）。
///
/// 无口令模式原来只认「TCP 来源是本机」，但攻击者可以让 `evil.example`
/// 解析到 127.0.0.1：浏览器连过来时来源确实是回环，`Origin` 与 `Host` 也
/// 天然一致（都是 evil.example），于是读接口（账号、记录、日志）全能被读走。
/// 所以还要求 `Host` 本身就是本机地址——正常本机访问一定是。
pub(super) fn is_loopback_host(host: &str) -> bool {
    let h = host.trim();
    if h.is_empty() {
        return false;
    }
    let bare = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        h.split(':').next().unwrap_or("")
    };
    bare.eq_ignore_ascii_case("localhost") || is_loopback(bare)
}

/// 口令失败限流窗口：同一来源 IP 在 60 秒内最多容忍 10 次失败，超限回 429。
const AUTH_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const AUTH_MAX_FAILS: usize = 10;

static AUTH_FAILS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>>,
> = std::sync::OnceLock::new();

fn auth_fail_slot()
-> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>> {
    AUTH_FAILS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 现在允许这个来源再试一次口令吗（窗口内失败次数未超限）。
pub(super) fn rate_allows(remote: &str, now: std::time::Instant) -> bool {
    let mut guard = auth_fail_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(times) = guard.get_mut(remote) else {
        return true;
    };
    times.retain(|t| now.duration_since(*t) < AUTH_WINDOW);
    times.len() < AUTH_MAX_FAILS
}

/// 记一次口令失败。
pub(super) fn rate_record_failure(remote: &str, now: std::time::Instant) {
    let mut guard = auth_fail_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // 条目数上限防内存被随机来源撑爆；顺手清空过期条目。
    if guard.len() > 256 {
        guard.retain(|_, v| {
            v.retain(|t| now.duration_since(*t) < AUTH_WINDOW);
            !v.is_empty()
        });
    }
    let times = guard.entry(remote.to_string()).or_default();
    times.retain(|t| now.duration_since(*t) < AUTH_WINDOW);
    times.push(now);
}

/// 口令正确时清掉该来源的失败计数，避免正常的偶尔手滑被持续惩罚。
pub(super) fn rate_clear(remote: &str) {
    auth_fail_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(remote);
}

/// 口令比较，走常量时间。
///
/// 直接 `==` 在第一个不同的字节就返回，同网段攻击者能从响应时间差里逐字节
/// 试探口令。两边先摘成 SHA-256 再逐字节 XOR 累加，比较路径与内容无关。
pub(super) fn ct_eq(got: &str, want: &str) -> bool {
    use sha2::{Digest, Sha256};
    let a = Sha256::digest(got.as_bytes());
    let b = Sha256::digest(want.as_bytes());
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 鉴权通过返回 Ok，否则返回 HTTP 状态码和错误说明。
pub(super) fn check_auth(
    request: &tiny_http::Request,
    token: Option<&str>,
) -> Result<(), (u16, String)> {
    let path = request.url().split('?').next().unwrap_or_default();
    // 版本探测不拦：它只吐一个版本号，页面靠它显示构建号，
    // 拦掉的话远程模式下页脚永远显示「本地控制台」。
    if path == "/api/health" {
        return Ok(());
    }
    let remote = request
        .remote_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();
    if let Some(want) = token {
        if !rate_allows(&remote, std::time::Instant::now()) {
            return Err((
                429,
                format!("来源 {remote} 口令尝试过于频繁，请一分钟后再试"),
            ));
        }
        let got = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("X-Pace-Token"))
            .map_or("", |h| h.value.as_str());
        if ct_eq(got, want) {
            rate_clear(&remote);
            Ok(())
        } else {
            rate_record_failure(&remote, std::time::Instant::now());
            Err((401, "缺少或错误的口令（X-Pace-Token）".into()))
        }
    } else {
        if !is_loopback(&remote) {
            return Err((
                403,
                format!(
                    "拒绝来自 {remote} 的访问：控制台默认只允许本机，\
                     远程使用请设置 PACE_FORGE_TOKEN 并在请求头带 X-Pace-Token"
                ),
            ));
        }
        // 来源是本机也可能是 DNS Rebinding：浏览器把 evil.example 解析到
        // 127.0.0.1 后连过来，TCP 来源就是回环。真实的本机访问 Host 一定是
        // 本机地址，所以这一条能拦掉「用别人的域名读控制台」。
        let host = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("Host"))
            .map(|h| h.value.as_str().to_string());
        match host.as_deref() {
            Some(h) if is_loopback_host(h) => Ok(()),
            Some(h) => Err((
                403,
                format!("拒绝 Host: {h} 的访问：非本机域名不能访问控制台"),
            )),
            // 没有 Host 的是 HTTP/1.0 之类的脚本客户端，浏览器一定带 Host，
            // 而 rebinding 必须经过浏览器，所以这里放行不算漏。
            None => Ok(()),
        }
    }
}

/// Origin 与 Host 是否同源。浏览器跨站发写请求时一定带 Origin，
/// 而请求行里的 Host 是真实目标地址；两者对不上就是别人家的页面在打我们。
pub(super) fn origin_matches_host(origin: Option<&str>, host: Option<&str>) -> bool {
    let Some(o) = origin else { return true }; // curl / 脚本不带 Origin
    let Some(h) = host else { return false };
    let oh = o
        .split("//")
        .nth(1)
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    oh.eq_ignore_ascii_case(h.trim())
}

#[cfg(test)]
mod tests {
    use super::is_loopback;
    use super::origin_matches_host;
    use super::{check_auth, ct_eq};
    use tiny_http::{Header, Request, TestRequest};

    #[test]
    fn same_origin_passes_and_cross_site_is_blocked() {
        // 本机页面自己的写请求
        assert!(origin_matches_host(
            Some("http://127.0.0.1:9999"),
            Some("127.0.0.1:9999")
        ));
        assert!(origin_matches_host(
            Some("http://localhost:8899"),
            Some("localhost:8899")
        ));
        // curl / 脚本不带 Origin
        assert!(origin_matches_host(None, Some("127.0.0.1:9999")));
        // 恶意网页盲打 127.0.0.1：Origin 是它自己，Host 才是目标
        assert!(!origin_matches_host(
            Some("https://evil.example"),
            Some("127.0.0.1:9999")
        ));
        // 有 Origin 却没有 Host —— 不认
        assert!(!origin_matches_host(Some("http://127.0.0.1:9999"), None));
    }

    #[test]
    fn host_must_be_loopback_to_block_dns_rebinding() {
        use super::is_loopback_host;
        for ok in [
            "127.0.0.1",
            "127.0.0.1:9999",
            "localhost",
            "localhost:9999",
            "[::1]:9999",
        ] {
            assert!(is_loopback_host(ok), "{ok} 应判为本机 Host");
        }
        for bad in ["evil.example", "evil.example:9999", "192.168.1.5:9999", ""] {
            assert!(!is_loopback_host(bad), "{bad} 不该被当成本机 Host");
        }
    }

    #[test]
    fn auth_failures_are_rate_limited_per_source() {
        use super::{rate_allows, rate_clear, rate_record_failure};
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let src = "test-rate-limit-10.0.0.1";
        rate_clear(src);
        assert!(rate_allows(src, now));
        for _ in 0..10 {
            rate_record_failure(src, now);
        }
        assert!(!rate_allows(src, now), "10 次失败后必须拦住");
        // 其它来源不受影响
        assert!(rate_allows("test-rate-limit-other", now));
        // 窗口滚过去后恢复
        assert!(rate_allows(src, now + Duration::from_secs(61)));
        // 口令正确会清空计数
        rate_clear(src);
        assert!(rate_allows(src, now));
    }

    // ---- merged from former `mod loopback_tests` ----

    /// 本机判定必须覆盖整个回环段，包括双栈下 IPv4 的 mapped 形态。
    #[test]
    fn loopback_covers_whole_range_and_mapped_ipv4() {
        for ok in [
            "127.0.0.1",
            "127.0.0.2",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
            "::ffff:127.0.0.2",
        ] {
            assert!(is_loopback(ok), "{ok} 应判为本机");
        }
        for no in [
            "10.0.0.1",
            "192.168.1.2",
            "::ffff:192.168.1.2",
            "114.114.114.114",
        ] {
            assert!(!is_loopback(no), "{no} 不该判为本机");
        }
    }

    // ---- merged from former `mod token_tests` ----

    #[test]
    fn authenticated_api_accepts_header_and_ignores_query() {
        let token = "test-console-token";
        let query_only: Request = TestRequest::new()
            .with_path(&format!("/api/me?token={token}"))
            .into();
        assert_eq!(check_auth(&query_only, Some(token)).unwrap_err().0, 401);

        let matching_header: Request = TestRequest::new()
            .with_path("/api/me?token=ignored")
            .with_header(Header::from_bytes("x-pace-token", token).unwrap())
            .into();
        assert!(check_auth(&matching_header, Some(token)).is_ok());

        let wrong_header: Request = TestRequest::new()
            .with_path(&format!("/api/me?token={token}"))
            .with_header(Header::from_bytes("X-Pace-Token", "wrong-token").unwrap())
            .into();
        assert_eq!(check_auth(&wrong_header, Some(token)).unwrap_err().0, 401);
    }

    #[test]
    fn health_is_public_and_unconfigured_api_remains_local() {
        let remote = "192.0.2.10:80".parse().unwrap();
        let health: Request = TestRequest::new()
            .with_remote_addr(remote)
            .with_path("/api/health?t=1")
            .into();
        assert!(check_auth(&health, Some("test-console-token")).is_ok());

        let unconfigured_remote: Request = TestRequest::new()
            .with_remote_addr(remote)
            .with_path("/api/me")
            .into();
        assert_eq!(check_auth(&unconfigured_remote, None).unwrap_err().0, 403);

        let unconfigured_local: Request = TestRequest::new().with_path("/api/me").into();
        assert!(check_auth(&unconfigured_local, None).is_ok());

        // DNS Rebinding：来源是本机、Host 是外部域名 → 拦。
        let rebound: Request = TestRequest::new()
            .with_path("/api/accounts")
            .with_header(Header::from_bytes("Host", "evil.example:9999").unwrap())
            .into();
        assert_eq!(check_auth(&rebound, None).unwrap_err().0, 403);
    }

    /// 口令比较只认逐字节全等；前缀相同、长度不同的都不能过。
    #[test]
    fn token_compare_is_exact_and_prefix_safe() {
        let want = "0123456789abcdef0123456789abcdef";
        assert!(ct_eq(want, want));
        assert!(!ct_eq(&want[..16], want), "前缀相同不能算相等");
        assert!(!ct_eq("", want));
        assert!(!ct_eq("0123456789abcdef0123456789abcdee", want));
    }
}
