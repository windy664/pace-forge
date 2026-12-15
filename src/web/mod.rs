#![allow(
    clippy::too_many_lines,
    reason = "这些是平铺的数据表、注册表或测试夹具，按行数切开反而看不出全貌"
)]

//! Web 控制台：登录、记录列表、轨迹地图。
//!
//! 设计上刻意保持薄：
//! - 会话状态只存一份 `Client`（含 uid/token/unid），进程退出即失效
//! - 不落盘密码，登录成功后密码直接丢弃
//! - 所有业务逻辑复用 `api/*`，Web 层只做转发与 JSON 序列化
//!
//! 轨迹字段问题：服务端记录详情里字段名不稳定（不同版本、不同接口各有差异），
//! 所以后端不解析轨迹，原样返回 `raw`，由前端递归探测坐标数组。这样即使
//! 服务端改字段名，地图仍然能画出来。

mod assets;
mod console_auth;
mod dto;
mod http;
mod routes;
pub mod schedule;
mod state;

use std::sync::{Arc, Mutex};

use serde_json::json;
use tiny_http::{Method, Response, Server};

use crate::api::session;
use crate::error::{Error, ErrorKind};
use crate::web::console_auth::{auth_token, check_auth, origin_matches_host};
use crate::web::http::{
    header, json_err, json_err_code, json_err_kind, json_ok, query_param, read_json, respond_json,
    respond_static,
};
use crate::web::state::{AccountSessionAction, Shared, State, lock_state};
use routes::{
    handle_account_summary, handle_accounts, handle_add_account, handle_ai_list, handle_ai_records,
    handle_ai_submit, handle_audit, handle_backup_export, handle_backup_import, handle_batch,
    handle_blockers_get, handle_blockers_put, handle_cheat, handle_del_account, handle_device_auto,
    handle_device_get, handle_device_put, handle_egress_put, handle_fences, handle_gates_get,
    handle_gates_put, handle_gmttime, handle_login, handle_login_all, handle_login_one,
    handle_logout_one, handle_netcheck, handle_obs_fetch, handle_overview, handle_plan,
    handle_points, handle_presets_delete, handle_presets_get, handle_presets_save, handle_raw,
    handle_recommend, handle_record_detail, handle_records, handle_run, handle_schedule_run_now,
    handle_schedule_skip, handle_schedules_get, handle_schedules_put, handle_schedules_resample,
    handle_schedules_spread, handle_semester, handle_starttimes, handle_submissions, handle_switch,
    handle_toggle,
};

/// 同时在处理的请求上限。
///
/// 控制台是本机工具，几十个并发已经远超正常使用。绑 `0.0.0.0` 暴露到局域网
/// `后，扫描器或慢速连接会一条条堆线程（tiny_http` 没有读超时），线程数无上限
/// 时内存跟着涨。超限直接回 503，让新连接快速失败，而不是继续排队。
const MAX_INFLIGHT: usize = 64;

static INFLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 请求处理名额：拿到才算被允许起线程，线程结束自动归还。
struct InflightGuard;

impl Drop for InflightGuard {
    fn drop(&mut self) {
        INFLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 已绑定监听的地址文本，用于启动提示与桌面窗口的加载地址。
fn server_addr_hint(server: &Server) -> String {
    server
        .server_addr()
        .to_ip()
        .map_or_else(|| "127.0.0.1".to_owned(), |addr| addr.to_string())
}

fn try_admit() -> Option<InflightGuard> {
    let prev = INFLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if prev >= MAX_INFLIGHT {
        INFLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        None
    } else {
        Some(InflightGuard)
    }
}

/// 在 `addr` 上启动 Web 控制台并一直服务；只有监听失败才返回。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn serve(addr: &str) -> Result<(), Error> {
    serve_on(&bind(addr)?)
}

/// 在 `addr` 上绑定控制台监听，但不开始服务。
///
/// 桌面窗口模式先用 `127.0.0.1:0` 拿一个空闲端口，把实际端口交给窗口加载，
/// 再把监听交回 [`serve_on`]，避免端口写死或先探测后占用的竞态。
///
/// # Errors
///
/// 端口被占用或无权限监听时返回 [`Error`]（`ErrorKind::Client`）。
pub fn bind(addr: &str) -> Result<Server, Error> {
    Server::http(addr).map_err(|e| ErrorKind::client(format!("监听 {addr} 失败: {e}")))
}

/// 在已绑定的监听上开始服务，直到监听关闭。
///
/// # Errors
///
/// 监听本身异常时返回 [`Error`]。
pub fn serve_on(server: &Server) -> Result<(), Error> {
    let state: Shared = Arc::new(Mutex::new(State::restore()));
    schedule::start(Arc::clone(&state));

    println!("Web 控制台已启动: http://{}", server_addr_hint(server));
    match auth_token() {
        Some(_) => println!("已启用口令（PACE_FORGE_TOKEN），远程访问需在请求头带 X-Pace-Token"),
        None => println!(
            "未设置 PACE_FORGE_TOKEN：只接受本机访问。\
             要让同网段设备访问，请先 `export PACE_FORGE_TOKEN=你的口令`"
        ),
    }
    println!("按 Ctrl+C 停止");

    for request in server.incoming_requests() {
        let Some(slot) = try_admit() else {
            eprintln!("请求超过 {MAX_INFLIGHT} 个在跑，直接回 503");
            let _ = request.respond(
                Response::from_string("{\"error\":\"控制台繁忙，请稍后重试\"}")
                    .with_status_code(503)
                    .with_header(header("Content-Type", "application/json; charset=utf-8")),
            );
            continue;
        };
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            let _slot = slot;
            // 单个请求里的 panic 只杀这一个线程，不带走整个进程和正在跑的批次。
            // 之前 release 配的是 panic="abort"，一处 unwrap 失败就等于全崩。
            let guard = std::panic::AssertUnwindSafe(|| handle(request, state));
            match std::panic::catch_unwind(guard) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("请求处理失败: {e}"),
                Err(_) => eprintln!("请求处理 panic（已隔离，进程继续）"),
            }
        });
    }
    Ok(())
}

fn handle(mut request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let query = url.split('?').nth(1).unwrap_or("").to_string();
    let method = request.method().clone();

    if path.starts_with("/api/") {
        let token = auth_token();
        if let Err((code, msg)) = check_auth(&request, token.as_deref()) {
            // 401 is shared with vendor-session failures (`kind: "auth"`), so the
            // console password failure carries its own kind and the frontend keys on it.
            if code == 401 {
                return respond_json(
                    request,
                    code,
                    json!({"ok": false, "error": msg, "kind": "console_auth"}),
                );
            }
            return json_err_code(request, code, &msg);
        }
        // 没设口令时再挡一层跨站写：任何网页都能盲打 POST /api/run 或删账号，
        // 不需要读响应也能造成后果。读接口不拦，免得把正常浏览器访问误杀。
        let mutating = !matches!(method, Method::Get | Method::Head | Method::Options);
        if mutating && token.is_none() {
            let origin = request
                .headers()
                .iter()
                .find(|h| h.field.equiv("Origin"))
                .map(|h| h.value.as_str().to_string());
            let host = request
                .headers()
                .iter()
                .find(|h| h.field.equiv("Host"))
                .map(|h| h.value.as_str().to_string());
            if !origin_matches_host(origin.as_deref(), host.as_deref()) {
                return json_err(request, "拒绝跨站写请求：控制台默认只接受本机页面调用");
            }
        }
    }

    // 本地静态资源（css/js）与首页同级公开：不进 /api 的口令链，浏览器
    // 加载页面时就要拉它们。只拦 GET，写方法一律落到下面的 404/路由表。
    if let Method::Get = method
        && let Some((body, ctype)) = crate::web::assets::get(path.trim_start_matches('/'))
    {
        return respond_static(request, body.as_ref(), ctype);
    }

    match (method.clone(), path.as_str()) {
        (Method::Get, "/") => {
            let html = crate::web::assets::index_html();
            respond_static(request, html.as_ref(), "text/html; charset=utf-8")
        }
        (Method::Post, "/api/login") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_login(request, state, &body)
        }
        // 工作台状态：没有当前账号也返回 200，只有控制台口令会拦。
        // 前端用它决定「进工作台 / 解锁控制台」，不再拿 /api/me 当入口闸门。
        (Method::Get, "/api/console") => {
            let st = lock_state(&state);
            json_ok(
                request,
                json!({
                    "consoleAuth": auth_token().is_some(),
                    "current": st.current.clone(),
                }),
            )
        }
        (Method::Get, "/api/me") => {
            let st = lock_state(&state);
            match st.current_account() {
                Some(a) => json_ok(
                    request,
                    json!({
                        "id": a.id, "uid": a.uid, "unid": a.unid,
                        "name": a.name, "username": a.username, "school": a.school,
                        "loggedIn": a.logged_in(),
                    }),
                ),
                None => json_err(request, "未登录"),
            }
        }
        (Method::Post, "/api/logout") => {
            // 先通知服务端让 token 失效，再清本地。
            //
            // 顺序不能反：只清本地的话服务端会话还活着，账号被标记为已登录，
            // 再登录会拿到 10121（已在其他设备登录），而且锁一小时。
            let mut st = lock_state(&state);
            let Some(id) = st.current.clone() else {
                return json_ok(request, json!({"ok": true, "remoteLogout": false}));
            };
            let remote = st
                .clients
                .get_mut(&id)
                .is_some_and(|client| crate::api::login::logout(client).unwrap_or(false));
            if let Err(error) =
                st.end_account_session(&session::data_dir(), &id, AccountSessionAction::Logout)
            {
                return json_err_kind(request, &error);
            }
            json_ok(request, json!({"ok": true, "remoteLogout": remote}))
        }
        (Method::Post, "/api/plan") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_plan(request, state, &body)
        }
        (Method::Get, "/api/accounts") => handle_accounts(request, state),
        (Method::Get, "/api/starttimes") => handle_starttimes(request),
        (Method::Post, "/api/accounts") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_add_account(request, state, &body)
        }
        (Method::Post, "/api/accounts/login-all") => handle_login_all(request, state),
        (Method::Post, "/api/batch") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_batch(request, state, &body)
        }
        (Method::Get, "/api/semester") => handle_semester(request, state),
        (Method::Get, "/api/schedules") => handle_schedules_get(request, state),
        (Method::Post, "/api/schedules") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_schedules_put(request, state, &body)
        }
        (Method::Post, "/api/schedules/spread") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_schedules_spread(request, state, &body)
        }
        (Method::Post, "/api/schedules/resample") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_schedules_resample(request, state, &body)
        }
        (Method::Post, "/api/run") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_run(request, state, &body)
        }
        (Method::Get, "/api/fences") => handle_fences(request, state, &query),
        (Method::Get, "/api/points") => handle_points(request, state, &query),
        (Method::Get, "/api/records") => handle_records(request, state, &query),
        (Method::Post, "/api/egress") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_egress_put(request, state, &body)
        }
        (Method::Get, "/api/presets") => handle_presets_get(request),
        (Method::Post, "/api/presets") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_presets_save(request, &body)
        }
        (Method::Post, "/api/backup/export") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_backup_export(request, &body)
        }
        (Method::Post, "/api/backup/import") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_backup_import(request, &body)
        }
        (Method::Get, "/api/gates") => handle_gates_get(request),
        (Method::Post, "/api/gates") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_gates_put(request, &body)
        }
        (Method::Get, "/api/device") => handle_device_get(request, state, &query),
        (Method::Post, "/api/device") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_device_put(request, state, &body)
        }
        (Method::Post, "/api/device/auto") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_device_auto(request, state, &body)
        }
        (Method::Get, "/api/overview") => handle_overview(request, state),
        (Method::Get, "/api/recommend") => handle_recommend(request, state, &query),
        (Method::Get, "/api/gmttime") => handle_gmttime(request, state),
        (Method::Get, "/api/submissions") => handle_submissions(request, state),
        (Method::Post, "/api/audit") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_audit(request, state, &body)
        }
        (Method::Get, "/api/ai/list") => handle_ai_list(request, state),
        (Method::Get, "/api/ai/records") => handle_ai_records(request, state, &query),
        (Method::Post, "/api/ai/submit") => {
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_ai_submit(request, state, &body)
        }
        (Method::Get, "/api/cheat") => handle_cheat(request, state, &query),
        (Method::Get, "/api/blockers") => handle_blockers_get(request),
        (Method::Post, "/api/blockers") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_blockers_put(request, &body)
        }
        (Method::Post, "/api/obs/fetch") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_obs_fetch(request, state, &body)
        }
        (Method::Post, "/api/raw") => {
            // body 坏掉是客户端问题，必须回 400 + 具体原因；早先经 `?` 上抛
            // 到 serve 只写 stderr，tiny_http 兜底回空体 500，调用方无法区分
            // 「请求写错了」和「服务器崩了」。
            let body = match read_json(&mut request) {
                Ok(v) => v,
                Err(e) => return json_err_code(request, 400, &e.to_string()),
            };
            handle_raw(request, state, &body)
        }
        (Method::Get, "/api/health") => {
            json_ok(request, json!({"ok": true, "version": crate::VERSION}))
        }
        // 出口 IP 自检（#10）：显示提交时服务端用的公网 IP，并标出是否走了代理。
        // 探测失败返回 ok:false，前端显示「出口未知」，不阻塞任何功能。
        (Method::Get, "/api/egress-ip") => json_ok(request, crate::api::egress::cached_json()),
        // 网络自检：生成卡住时用来回答「哪条链路不通」，只探连通性。
        (Method::Get, "/api/netcheck") => handle_netcheck(request),
        _ => {
            if let Some(rest) = path.strip_prefix("/api/schedules/") {
                // /api/schedules/{uid}/run-now  |  /api/schedules/{uid}/skip
                let mut it = rest.splitn(2, '/');
                let id = it.next().unwrap_or("").to_string();
                let action = it.next().unwrap_or("");
                return match (method, action) {
                    (Method::Post, "run-now") => handle_schedule_run_now(request, state, &id),
                    (Method::Post, "skip") => handle_schedule_skip(request, state, &id),
                    _ => json_err_code(request, 404, "unknown schedule action"),
                };
            }
            if let Some(rest) = path.strip_prefix("/api/presets/") {
                if method == Method::Delete && !rest.is_empty() && !rest.contains('/') {
                    return handle_presets_delete(request, rest);
                }
                return json_err_code(request, 404, "unknown preset action");
            }
            if let Some(rest) = path.strip_prefix("/api/accounts/") {
                // /api/accounts/{id}/switch  |  /api/accounts/{id}  (DELETE)
                let mut it = rest.splitn(2, '/');
                let id = it.next().unwrap_or("").to_string();
                let action = it.next().unwrap_or("");
                let force = query_param(&query, "force").is_some_and(|v| v == "1" || v == "true");
                return match (method, action) {
                    (Method::Get, "summary") => handle_account_summary(request, state, &id),
                    (Method::Delete, "") => handle_del_account(request, state, &id, force),
                    (Method::Post, "switch") => handle_switch(request, state, &id),
                    (Method::Post, "logout") => handle_logout_one(request, state, &id),
                    (Method::Post, "login") => handle_login_one(request, state, &id),
                    (Method::Post, "toggle") => handle_toggle(request, state, &id),
                    _ => json_err_code(request, 404, "unknown account action"),
                };
            }
            if let Some(rest) = path.strip_prefix("/api/record/") {
                let rrid: i64 = match rest.parse() {
                    Ok(v) => v,
                    Err(_) => return json_err_code(request, 400, "rrid 不是数字"),
                };
                return handle_record_detail(request, state, rrid);
            }
            // 前端是单页应用（React Router）：/run、/accounts、/audit、/settings
            // 这些路径没有对应文件，刷新时回落首页骨架，由前端接管路由。
            if method == Method::Get && !path.starts_with("/api/") && !path.contains('.') {
                let html = crate::web::assets::index_html();
                return respond_static(request, html.as_ref(), "text/html; charset=utf-8");
            }
            json_err_code(request, 404, "not found")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{INFLIGHT, MAX_INFLIGHT, bind, server_addr_hint, try_admit};
    use std::sync::atomic::Ordering;

    /// 桌面窗口靠 `127.0.0.1:0` 拿空闲端口：绑完之后必须能读出真实端口，
    /// 否则窗口会加载一个 `:0` 的地址。
    #[test]
    fn bind_zero_reports_a_real_port() {
        let server = bind("127.0.0.1:0").unwrap();
        let addr = server_addr_hint(&server);
        assert!(addr.starts_with("127.0.0.1:"), "地址应为回环: {addr}");
        let port: u16 = addr.rsplit(':').next().unwrap().parse().unwrap();
        assert_ne!(port, 0, "系统分配的端口不能是 0: {addr}");
    }

    /// 名额发满后新请求立刻被拒；处理完归还后名额恢复。
    #[test]
    fn inflight_cap_is_enforced_and_released() {
        assert_eq!(INFLIGHT.load(Ordering::SeqCst), 0, "测试开始时计数应为 0");
        let mut held = Vec::new();
        while let Some(g) = try_admit() {
            held.push(g);
        }
        assert_eq!(held.len(), MAX_INFLIGHT, "同时持有的名额应恰好等于上限");
        assert!(try_admit().is_none(), "满了以后不该再发名额");
        drop(held);
        assert_eq!(INFLIGHT.load(Ordering::SeqCst), 0, "全部归还后计数应归零");
        assert!(try_admit().is_some(), "归还后应立刻能再拿到名额");
    }
}
