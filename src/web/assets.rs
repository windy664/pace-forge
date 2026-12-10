#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "只认小写扩展名是故意的：大写不是本工具导出的格式"
)]
#![allow(
    clippy::doc_markdown,
    reason = "文档里这些是专有名词和路径，加反引号会把正文切碎"
)]

//! 控制台前端静态资源表：骨架页、css 与打包后的 js，经 `respond_static` 下发。
//!
//! 内容来自 `web/dist`（bun + vite 构建产物，随仓库提交）：源在
//! `src/web/frontend`，`web/vite.config.js` 负责拼接/压缩/拷贝；CI 重新构建
//! 并 diff `web/dist`，保证嵌入的产物与源一致。本地没装 bun 也能直接 cargo build。

/// Web 控制台首页骨架。样式与脚本经 `<link>` / `<script src>` 引用
/// `STATIC_ASSETS` 里的本地静态路由，引用与路由的双向一致性由
/// `skeleton_asset_references_and_routes_agree` 钉住。
///
/// 所有资源都随二进制走，**没有外链**：早先 Leaflet 从 unpkg 拉，校园网或
/// 浏览器策略一旦拦掉，地图脚本不执行、整页交互跟着静默失效（#86 的现场）
/// ——即使那次真因是 boot.js 的语法错误，外链本身也是同一类风险。
pub(super) const INDEX_HTML: &str = include_str!("../../web/dist/index.html");

/// 本地静态资源表 `(路由路径, 内容, Content-Type)`，是前端拆分文件的唯一清单。
///
/// 内容一律按字节存：png（Leaflet 的默认图标）没法用 `&str`。
///
/// 浏览器按骨架里的引用逐个拉取。六个源 js 之间的执行顺序（顶层 const/let
/// 不提升，后面文件直接引用 core.js 的绑定）由构建侧 `web/vite.config.js`
/// 的 ORDER 列表保证，拼接产物是单个 `/js/bundle.js`。本表的行序无关紧要。
pub(super) const STATIC_ASSETS: &[(&str, &[u8], &str)] = &[
    (
        "/assets/console.css",
        include_str!("../../web/dist/assets/console.css").as_bytes(),
        "text/css; charset=utf-8",
    ),
    // 六个经典 script 由 web/vite.config.js 按骨架顺序拼成单文件；
    // 顺序约束在构建侧的 ORDER 列表，改顺序要同步改那里。
    (
        "/js/bundle.js",
        include_str!("../../web/dist/js/bundle.js").as_bytes(),
        "application/javascript; charset=utf-8",
    ),
    // Leaflet 1.9.4，BSD-2-Clause，许可证见 vendor/leaflet/LICENSE。
    // 构建时原样拷贝（不改字节），css 的 url(images/…) 与运行期图标路径都按此路由。
    (
        "/vendor/leaflet/leaflet.js",
        include_bytes!("../../web/dist/vendor/leaflet/leaflet.js"),
        "application/javascript; charset=utf-8",
    ),
    (
        "/vendor/leaflet/leaflet.css",
        include_bytes!("../../web/dist/vendor/leaflet/leaflet.css"),
        "text/css; charset=utf-8",
    ),
    (
        "/vendor/leaflet/images/marker-icon.png",
        include_bytes!("../../web/dist/vendor/leaflet/images/marker-icon.png"),
        "image/png",
    ),
    (
        "/vendor/leaflet/images/marker-icon-2x.png",
        include_bytes!("../../web/dist/vendor/leaflet/images/marker-icon-2x.png"),
        "image/png",
    ),
    (
        "/vendor/leaflet/images/marker-shadow.png",
        include_bytes!("../../web/dist/vendor/leaflet/images/marker-shadow.png"),
        "image/png",
    ),
    (
        "/vendor/leaflet/images/layers.png",
        include_bytes!("../../web/dist/vendor/leaflet/images/layers.png"),
        "image/png",
    ),
    (
        "/vendor/leaflet/images/layers-2x.png",
        include_bytes!("../../web/dist/vendor/leaflet/images/layers-2x.png"),
        "image/png",
    ),
];

#[cfg(test)]
mod tests {
    use super::{INDEX_HTML, STATIC_ASSETS};

    /// 供 contains 断言使用：全部 JS 资产按路由表顺序拼接。这些断言只关心
    /// 包含关系，对顺序不敏感；断言目标按文件归属改到这里，避免对着骨架
    /// 断言一个实际存在于 js 文件里的内容。
    fn console_js() -> String {
        STATIC_ASSETS
            .iter()
            // 只拼控制台自己的脚本：vendor 里的 Leaflet 不属于被测代码，
            // 混进来会让「某段逻辑存在」这类包含断言在库代码里误命中。
            .filter(|(p, _, _)| p.starts_with("/js/") && p.ends_with(".js"))
            .map(|(_, s, _)| String::from_utf8_lossy(s).into_owned())
            .collect::<Vec<_>>()
            .concat()
    }

    /// 骨架里的本地静态引用（href="/…"、src="/…"）必须与 STATIC_ASSETS
    /// 双向一致：加文件忘接线 → 页面静默 404、缺脚本缺样式；删文件留死路由
    /// → 同样 404。拆分后的接线契约由这一条钉住，两头都查。
    #[test]
    fn skeleton_asset_references_and_routes_agree() {
        let mut referenced = Vec::new();
        for needle in ["href=\"/", "src=\"/"] {
            let mut rest: &str = INDEX_HTML;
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
                STATIC_ASSETS.iter().any(|(route, ..)| route == p),
                "骨架引用 {p} 没有对应静态路由，浏览器会拿到 404"
            );
        }
        // vendor 里的图片由 leaflet.css 的 `url(images/…)` 拉取，骨架里不出现；
        // 其余路由必须被骨架引用，否则是永远不会被拉取的死路由。
        let from_css = css_referenced_vendor_paths();
        for p in &from_css {
            assert!(
                STATIC_ASSETS.iter().any(|(route, ..)| route == p),
                "leaflet.css 引用了 {p}，但静态路由表里没有它（图标会 404）"
            );
        }
        // 图标有两个来源：`leaflet.css` 里的 `url(images/…)`（marker-icon.png），
        // 以及 Leaflet JS 运行时自己拼的 `imagePath + shadowUrl/iconRetinaUrl`
        // （shadow、marker-icon-2x）——后者在 JS 里只有文件名，静态扫不到。
        let runtime_icon = |route: &str| route.starts_with("/vendor/leaflet/images/");
        let referenced_routes = referenced
            .iter()
            .map(String::as_str)
            .chain(from_css.iter().map(String::as_str))
            .chain(
                STATIC_ASSETS
                    .iter()
                    .map(|(route, ..)| *route)
                    .filter(|route| runtime_icon(route)),
            );
        let referenced_routes: Vec<&str> = referenced_routes.collect();
        for (route, ..) in STATIC_ASSETS {
            assert!(
                referenced_routes.contains(route),
                "静态路由 {route} 骨架里没有引用，是永远不会被拉取的死路由"
            );
        }
    }

    /// 骨架里不能再出现外链。
    ///
    /// 早先 Leaflet 走 unpkg：脚本被拦或不稳时，地图不初始化、后续交互跟着
    /// 静默失效（#86 的现场，虽然那次真因是 boot.js 的语法错误）。前端资源
    /// 全部随二进制走，这条钉住「没人再把外链加回来」。
    #[test]
    fn skeleton_has_no_external_references() {
        for needle in ["src=\"http", "href=\"http", "url(http"] {
            assert!(!INDEX_HTML.contains(needle), "骨架里还有外链: {needle}");
        }
    }

    /// 骨架里不能有内联脚本：CSP 是 `script-src 'self'`，内联 `<script>` 会
    /// 被浏览器拦掉——不报错、不执行，只留一条 console 违规记录，最难发现。
    /// 需要页面加载即执行的逻辑一律进 bundle。
    #[test]
    fn skeleton_has_no_inline_script() {
        assert!(
            !INDEX_HTML.contains("<script>"),
            "骨架里有内联 <script>，会被 CSP 拦掉"
        );
    }

    /// 骨架里的 `<div>` / `</div>` 必须配平；多一个闭合标签会让 `#app` 提前结束。
    #[test]
    fn skeleton_div_tags_are_balanced() {
        let opens = INDEX_HTML.matches("<div").count();
        let closes = INDEX_HTML.matches("</div>").count();
        assert_eq!(
            opens, closes,
            "骨架里 <div> 与 </div> 数量不一致（{opens} vs {closes}），#app 会提前闭合"
        );
    }

    /// `leaflet.css` 里 `url(images/…)` 的相对路径，换算成静态路由。
    fn css_referenced_vendor_paths() -> Vec<String> {
        let css = STATIC_ASSETS
            .iter()
            .find(|(p, ..)| *p == "/vendor/leaflet/leaflet.css")
            .map(|(_, body, _)| String::from_utf8_lossy(body).into_owned())
            .expect("leaflet.css 必须在静态资源表里");
        let mut out = Vec::new();
        let mut rest = css.as_str();
        while let Some(i) = rest.find("url(images/") {
            let start = i + "url(".len();
            let end = rest[start..].find(')').expect("url() 缺右括号");
            out.push(format!("/vendor/leaflet/{}", &rest[start..start + end]));
            rest = &rest[start + end..];
        }
        out
    }

    /// 与前端 esc() 同一套实体表的镜像，用来跑注射样例回归：
    /// 样例里的尖括号/引号必须全部变成实体，不留可解析成标签的裸 `<`。
    fn esc_mirror(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                '&' => "&amp;".to_string(),
                '<' => "&lt;".to_string(),
                '>' => "&gt;".to_string(),
                '"' => "&quot;".to_string(),
                '\'' => "&#39;".to_string(),
                _ => c.to_string(),
            })
            .collect()
    }

    /// 空点集不能覆盖已查到的点位。
    ///
    /// 后端在手绘、操场、部分预览分支回的是 `checkpoints: []`，空数组在 JS
    /// 里是 truthy，原来 `if (checkpoints) lastCheckpoints = checkpoints`
    /// 会把已经查到的点位整个清空——图上点位全消失、手绘面板「点位 N/M」
    /// 也归零。issue #4 报的「生成路线把点位刷走了」就是这个。
    #[test]
    fn empty_checkpoint_array_must_not_overwrite() {
        assert!(
            console_js().contains("Array.isArray(checkpoints) && checkpoints.length"),
            "drawPreview 必须判非空才更新 lastCheckpoints"
        );
        assert!(
            !console_js().contains("if (checkpoints) lastCheckpoints = checkpoints;"),
            "旧的 truthy 判断还在，空数组照样会覆盖"
        );
    }

    /// 多校区要有可切换的入口。
    ///
    /// 服务端对多校区学校会下发多个围栏，但界面原来只把它们并成一个视野框
    /// （fitBounds），没有任何选择器——用户能用的场地只有锚点碰巧落在的
    /// 那一个。issue #6 的「无法选用其他校区田径场」说的就是这个。
    #[test]
    fn multi_campus_selector_exists() {
        assert!(INDEX_HTML.contains("id=\"fenceSel\""), "缺少校区/场地下拉");
        assert!(
            console_js().contains("function fillFenceSelect"),
            "缺少填充下拉的函数"
        );
        assert!(
            console_js().contains("window.__fences"),
            "下拉的 change 处理要能拿到围栏数组"
        );
        // 选中后必须真的改锚点，否则 select_by_anchor 还是选原来那个
        assert!(
            console_js().contains("setPickLocation(gl, go, false)"),
            "选中校区后要把锚点挪过去"
        );
    }

    #[test]
    fn injection_payload_is_fully_escaped() {
        let payloads = [
            "<img src=x onerror=alert(1)>",
            "\"><svg onload=alert(1)>",
            "a'><script>alert(1)</script>",
        ];
        for p in payloads {
            let out = esc_mirror(p);
            assert!(!out.contains('<'), "残留裸尖括号: {out}");
            assert!(!out.contains('>'), "残留裸尖括号: {out}");
            assert!(!out.contains("<script"));
        }
    }

    #[test]
    fn upstream_sinks_are_wrapped_by_esc() {
        // 转义函数本体必须在页面里，且实体映射齐全
        assert!(console_js().contains("const esc ="));
        for ent in ["&amp;", "&lt;", "&gt;", "&quot;", "&#39;"] {
            assert!(console_js().contains(ent), "esc 实体映射缺失: {ent}");
        }
        // 上游可控字段进入 innerHTML / 弹窗的拼接点必须走 esc()，漏包任一即红
        for sink in [
            "esc(r.fence.name)",
            "esc(c.name)",
            "esc(a.label)",
            "esc(a.username)",
            "esc(a.school",
            "esc(x.error)",
            "esc(r.issueSummary)",
            "esc(r.logs.join('\\n'))",
            "esc(sm.sname",
            "esc(e.message)",
        ] {
            assert!(console_js().contains(sink), "缺少转义包裹: {sink}");
        }
    }

    /// api() 必须带超时与取消：上游挂起时不能让按钮永久停在 busy 态。
    #[test]
    fn api_request_has_timeout_and_abort() {
        assert!(console_js().contains("new AbortController()"));
        assert!(console_js().contains("ctrl.abort()"));
        assert!(console_js().contains("API_TIMEOUT_MS"));
        assert!(console_js().contains("请求超时"));
    }

    /// 写操作必须有防重入：账号行写按钮、禁区保存、picker 登录在请求
    /// 结算前再次点击要被忽略或禁用，不能并发重复提交。
    #[test]
    fn write_actions_guard_reentry() {
        assert!(console_js().contains("accActionBusy"));
        assert!(console_js().contains("busy(btn, true)"));
        assert!(console_js().contains("x.disabled = true"));
    }
}
