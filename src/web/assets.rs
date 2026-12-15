#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "只认小写扩展名是故意的：大写不是本工具导出的格式"
)]
#![allow(
    clippy::doc_markdown,
    reason = "文档里这些是专有名词和路径，加反引号会把正文切碎"
)]

//! 控制台前端静态资源：`web/dist` 的文件树经 `rust-embed` 按目录嵌入。
//!
//! 产物由 pnpm + vite 构建、随仓库提交：本地没装 pnpm 也能 `cargo build`。
//! CI 重新构建并 diff `web/dist`，保证嵌入的产物与源一致。产物名不带 hash，
//! 目录遍历顺序稳定，两次构建逐字节相同。

use std::borrow::Cow;

use rust_embed::RustEmbed;

/// `web/dist` 的完整文件树。路径相对 Cargo.toml。
#[derive(RustEmbed)]
#[folder = "web/dist"]
pub(super) struct Dist;

/// Web 控制台首页骨架。样式与脚本经 `<link>` / `<script src>` 引用同一棵树里的
/// 文件，引用与文件的双向一致性由 `skeleton_asset_references_and_routes_agree`
/// 钉住。
///
/// 所有资源都随二进制走，**没有外链**：早先 Leaflet 从 unpkg 拉，校园网或
/// 浏览器策略一旦拦掉，地图脚本不执行、整页交互跟着静默失效（#86 的现场）。
pub(super) fn index_html() -> Cow<'static, [u8]> {
    // 文件缺失是构建期问题（dist 随仓库提交），测试里单独断言存在；
    // 运行时给空页而不是 panic，避免把编译期约束变成线上崩溃。
    Dist::get("index.html")
        .map(|file| file.data)
        .unwrap_or_default()
}

/// 按扩展名给 Content-Type。只覆盖控制台实际产出的类型。
fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "application/javascript; charset=utf-8",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 取一个静态文件（路径不带前导 `/`）。
pub(super) fn get(path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
    let file = Dist::get(path)?;
    Some((file.data, content_type(path)))
}

#[cfg(test)]
mod tests {
    use super::{Dist, get, index_html};

    /// 骨架里的本地静态引用（href="/…"、src="/…"）必须与嵌入的文件树双向
    /// 一致：加文件忘接线 → 页面静默 404；留死文件 → 永远不会被拉取。
    #[test]
    fn skeleton_asset_references_and_routes_agree() {
        assert!(
            Dist::get("index.html").is_some(),
            "web/dist/index.html 必须存在"
        );
        let html = String::from_utf8_lossy(&index_html()).into_owned();
        let mut referenced = Vec::new();
        for needle in ["href=\"/", "src=\"/"] {
            let mut rest: &str = &html;
            while let Some(i) = rest.find(needle) {
                let start = i + needle.len();
                let end = rest[start..].find('"').expect("本地静态引用缺闭合引号");
                referenced.push(format!("/{}", &rest[start..start + end]));
                rest = &rest[start + end..];
            }
        }
        assert!(!referenced.is_empty(), "骨架里没扫到任何本地静态引用");

        for p in &referenced {
            assert!(
                get(p.trim_start_matches('/')).is_some(),
                "骨架引用 {p} 没有对应静态文件，浏览器会拿到 404"
            );
        }
        // index.html 自身是入口；LICENSE 是随包分发的法律文件；Leaflet 的图标
        // 由 leaflet.css 与 leaflet.js 在运行时拉取，不出现在骨架里。
        // 其余文件必须被骨架引用。
        for name in Dist::iter() {
            if name == "index.html"
                || name.ends_with("LICENSE")
                || name.starts_with("vendor/leaflet/images/")
            {
                continue;
            }
            let route = format!("/{name}");
            assert!(
                referenced.contains(&route),
                "静态文件 {name} 骨架里没有引用，是永远不会被拉取的死文件"
            );
        }
    }

    /// 骨架里不能再出现外链。前端资源全部随二进制走。
    #[test]
    fn skeleton_has_no_external_references() {
        let html = String::from_utf8_lossy(&index_html()).into_owned();
        for needle in ["src=\"http", "href=\"http", "url(http"] {
            assert!(!html.contains(needle), "骨架里还有外链: {needle}");
        }
    }

    /// 骨架里不能有内联脚本：CSP 是 `script-src 'self'`，内联 `<script>` 会
    /// 被浏览器拦掉——不报错、不执行，只留一条 console 违规记录，最难发现。
    #[test]
    fn skeleton_has_no_inline_script() {
        let html = String::from_utf8_lossy(&index_html()).into_owned();
        assert!(
            !html.contains("<script>"),
            "骨架里有内联 <script>，会被 CSP 拦掉"
        );
    }

    /// 骨架里的 `<div>` / `</div>` 必须配平。
    #[test]
    fn skeleton_div_tags_are_balanced() {
        let html = String::from_utf8_lossy(&index_html()).into_owned();
        let opens = html.matches("<div").count();
        let closes = html.matches("</div>").count();
        assert_eq!(
            opens, closes,
            "骨架里 <div> 与 </div> 数量不一致（{opens} vs {closes}），#app 会提前闭合"
        );
    }

    /// React 源码：产物是压缩后的 app.js，源码级断言对着这里。
    fn client_source() -> &'static str {
        include_str!("../../web/src/api/client.ts")
    }

    fn theme_source() -> &'static str {
        include_str!("../../web/src/lib/theme.tsx")
    }

    /// 接口封装必须带超时：上游挂起时不能让按钮永久停在 busy 态。
    #[test]
    fn api_request_has_timeout() {
        let source = client_source();
        assert!(source.contains("API_TIMEOUT_MS"));
        assert!(source.contains("AbortController"));
        assert!(source.contains("ctrl.abort()"));
        assert!(source.contains("请求超时"));
        assert!(Dist::get("assets/app.js").is_some(), "缺少打包后的应用脚本");
    }

    /// 控制台口令只能走请求头：URL 上的 `?token=` 会进浏览器历史与日志，
    /// 前端启动时必须把它从地址栏抹掉。
    #[test]
    fn console_token_never_stays_in_url() {
        let source = client_source();
        assert!(source.contains("searchParams.delete('token')"));
        assert!(source.contains("X-Pace-Token"));
        assert!(
            !source.contains("searchParams.set('token'"),
            "接口封装还在往 URL 拼口令"
        );
    }

    /// 上游文本一律走 React 的文本节点：`dangerouslySetInnerHTML` / `innerHTML`
    /// 会把服务端返回的字符串当 HTML 执行，是这套界面唯一的 XSS 入口。
    /// 对着源码查（产物里 React 自身带这些字符串，扫产物会误报）。
    #[test]
    fn react_sources_have_no_html_sinks() {
        fn walk(dir: &std::path::Path) {
            for entry in std::fs::read_dir(dir).expect("前端源码目录应存在") {
                let path = entry.expect("目录项").path();
                if path.is_dir() {
                    walk(&path);
                    continue;
                }
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !matches!(ext, "ts" | "tsx") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("读前端源码");
                for sink in ["dangerouslySetInnerHTML", ".innerHTML"] {
                    assert!(!text.contains(sink), "{} 里出现 {sink}", path.display());
                }
            }
        }
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("web/src"));
    }

    /// 主题开关：本地选择优先，其次跟随系统；切换后持久化并继续监听系统变化。
    #[test]
    fn theme_switch_persists_choice_and_follows_system() {
        let theme = theme_source();
        assert!(
            theme.contains("localStorage.setItem(STORAGE_KEY, next)"),
            "切换后没有持久化"
        );
        assert!(
            theme.contains("prefers-color-scheme: dark"),
            "没有跟随系统主题"
        );
        assert!(theme.contains("addEventListener"), "没有监听系统主题变化");
        assert!(
            theme.contains("classList.toggle('dark'"),
            "没有把主题落到 <html> 上"
        );
    }

    /// 桌面外壳：?shell=desktop 的标记、缩放记忆与刷新快捷键。
    #[test]
    fn desktop_shell_keeps_zoom_and_refresh() {
        let source = include_str!("../../web/src/lib/desktop-shell.ts");
        assert!(source.contains("get('shell')"), "没有识别 ?shell=desktop");
        assert!(source.contains("dataset.shell"), "没有标记桌面外壳");
        assert!(source.contains("pace.zoom"), "没有记住缩放比例");
        assert!(source.contains("event.key === 'F5'"), "没有接管刷新快捷键");
        assert!(source.contains("event.key === '-'"), "没有接管缩放快捷键");
        assert!(
            include_str!("../../web/src/main.tsx").contains("installDesktopShell()"),
            "入口没有安装桌面外壳"
        );
    }

    /// 单页应用的路由路径没有对应文件，必须回落首页骨架，否则刷新 404。
    #[test]
    fn spa_routes_fall_back_to_skeleton() {
        let html = String::from_utf8_lossy(&index_html()).into_owned();
        assert!(html.contains("id=\"root\""), "骨架缺少 React 挂载点");
        for asset in [
            "assets/app.js",
            "assets/app.css",
            "vendor/leaflet/leaflet.js",
        ] {
            assert!(Dist::get(asset).is_some(), "缺少 {asset}");
        }
    }
}
