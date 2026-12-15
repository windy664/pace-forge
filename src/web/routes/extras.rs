#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是接口约定（与其余路由处理器保持一致）"
)]
#![allow(
    clippy::too_many_lines,
    reason = "审计与总览接口一次拼出完整响应视图，拆散反而割裂上下文"
)]

//! 补齐的控制台 API：总览聚合、服务端校时、本地提交台账、在线账号体检、AI 运动。

use crate::api::{ai, audit, client, crosscheck, egress, gmttime, guard, records, session};
use crate::error::Error;
use crate::web::console_auth::auth_token;
use crate::web::http::{json_err, json_err_kind, json_ok, query_param};
use crate::web::state::{Shared, lock_state};
use serde_json::{Value, json};

/// 冷却窗口（秒）：提交后 600 秒内不建议再次提交。
const COOLDOWN_SEC: i64 = 600;

/// 汇总总览视图：`GET /api/overview`。
pub(crate) fn handle_overview(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let now_ms = crate::crypto::envelope::now_ms();
    let (total, ready, disabled, cooling, current_view, current_uid, current_cpu) = {
        let st = lock_state(&state);
        let total = st.book.accounts.len();
        let ready = st.book.ready().len();
        let disabled = st.book.accounts.iter().filter(|a| !a.enabled).count();
        let cooling = st
            .book
            .accounts
            .iter()
            .filter(|a| a.last_submit_ms > 0 && a.since_submit_sec(now_ms) < COOLDOWN_SEC)
            .count();
        let cur = st.current_account().map(|a| {
            let since = a.since_submit_sec(now_ms);
            let cooldown_left = if a.last_submit_ms > 0 && since < COOLDOWN_SEC {
                COOLDOWN_SEC - since
            } else {
                0
            };
            let scope = if a.username.is_empty() {
                a.id.as_str()
            } else {
                a.username.as_str()
            };
            let model = client::account_model(scope);
            let cpu = client::resolve_cpu_model(model.as_deref());
            (
                json!({
                    "id": a.id,
                    "uid": a.uid,
                    "username": a.username,
                    "label": a.label(),
                    "name": a.name,
                    "school": a.school,
                    "loggedIn": a.logged_in(),
                    "lastLoginMs": a.last_login_ms,
                    "lastSubmitMs": a.last_submit_ms,
                    "cooldownLeftSec": cooldown_left,
                    "model": model,
                    "cpuModel": cpu,
                }),
                a.uid.clone(),
                cpu,
            )
        });
        match cur {
            Some((v, uid, cpu)) => (total, ready, disabled, cooling, Some(v), uid, cpu),
            None => (
                total,
                ready,
                disabled,
                cooling,
                None,
                String::new(),
                String::new(),
            ),
        }
    };

    let (pending, accepted, rejected) = if current_uid.is_empty() {
        (0usize, 0usize, 0usize)
    } else {
        guard::Guard::open(&session::data_dir(), &current_uid).map_or((0, 0, 0), |g| {
            let items = g.summaries();
            let p = items.iter().filter(|x| x.state == "pending").count();
            let a = items.iter().filter(|x| x.state == "accepted").count();
            let r = items.iter().filter(|x| x.state == "rejected").count();
            (p, a, r)
        })
    };

    let preset_count = crate::presets::load_in(&session::data_dir()).len();

    json_ok(
        request,
        json!({
            "version": crate::VERSION,
            "authEnabled": auth_token().is_some(),
            "proxy": egress::current_proxy(),
            "proxyDesc": egress::proxy_description(),
            "presetCount": preset_count,
            "accounts": {
                "total": total,
                "ready": ready,
                "needLogin": total.saturating_sub(ready).saturating_sub(disabled),
                "disabled": disabled,
                "cooling": cooling,
            },
            "current": current_view,
            "currentCpu": current_cpu,
            "submissions": {
                "pending": pending,
                "accepted": accepted,
                "rejected": rejected,
            },
        }),
    )
}

/// 服务端 GMT 时钟校准：`GET /api/gmttime`。
pub(crate) fn handle_gmttime(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let client = {
        let st = lock_state(&state);
        if !st.logged_in() {
            return json_err(request, "请先登录");
        }
        let Some(c) = st.client() else {
            return json_err(request, "当前账号没有可用会话，请重新登录");
        };
        c.clone()
    };

    let local_ms = crate::crypto::envelope::now_ms();
    match gmttime::fetch(&client) {
        Ok((server_ms, offset_ms)) => json_ok(
            request,
            json!({
                "serverMs": server_ms,
                "localMs": local_ms,
                "offsetMs": offset_ms,
                "driftWarn": offset_ms.abs() > 120_000,
            }),
        ),
        Err(e) => json_err_kind(request, &e),
    }
}

/// 本地提交台账查询：`GET /api/submissions`。
pub(crate) fn handle_submissions(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let uid = {
        let st = lock_state(&state);
        match st.current_account() {
            Some(a) if !a.uid.is_empty() => a.uid.clone(),
            Some(a) => a.id.clone(),
            None => return json_err(request, "请先登录"),
        }
    };

    match guard::Guard::open(&session::data_dir(), &uid) {
        Ok(g) => {
            let items = g.summaries();
            let pending = items.iter().filter(|x| x.state == "pending").count();
            let accepted = items.iter().filter(|x| x.state == "accepted").count();
            let rejected = items.iter().filter(|x| x.state == "rejected").count();
            json_ok(
                request,
                json!({
                    "uid": uid,
                    "pending": pending,
                    "accepted": accepted,
                    "rejected": rejected,
                    "items": items,
                }),
            )
        }
        Err(e) => json_err_kind(request, &e),
    }
}

/// 在线账号体检：`POST /api/audit`，拉取最近 N 条记录与轨迹并计算跨记录指标与建议。
pub(crate) fn handle_audit(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let limit = body
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(15usize, |n| usize::try_from(n).unwrap_or(15))
        .clamp(3, 30);
    let sport = body
        .get("type")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1);

    let client = {
        let st = lock_state(&state);
        if !st.logged_in() {
            return json_err(request, "请先登录");
        }
        let Some(c) = st.client() else {
            return json_err(request, "当前账号没有可用会话，请重新登录");
        };
        c.clone()
    };

    let page_size = u32::try_from(limit).unwrap_or(15);
    let list_val = match records::list_records(&client, 1, page_size, sport) {
        Ok(v) => v,
        Err(e) => return json_err_kind(request, &e),
    };

    let rows: Vec<Value> = list_val
        .as_array()
        .or_else(|| {
            list_val
                .get("records")
                .or_else(|| list_val.get("list"))
                .or_else(|| list_val.get("rows"))
                .and_then(Value::as_array)
        })
        .cloned()
        .unwrap_or_default();

    let mut enriched: Vec<Value> = Vec::with_capacity(rows.len());
    let mut record_ids: Vec<i64> = Vec::with_capacity(rows.len());
    let mut tracks_loaded = 0usize;

    for mut row in rows.into_iter().take(limit) {
        let rrid = row
            .get("rrid")
            .or_else(|| row.get("recordId"))
            .or_else(|| row.get("id"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        record_ids.push(rrid);
        if rrid > 0
            && let Ok(detail) = records::get_record(&client, rrid)
        {
            let track = crosscheck::extract_track(&detail);
            if track.len() >= 2 {
                tracks_loaded += 1;
                if let Some(obj) = row.as_object_mut() {
                    let pts: Vec<Value> = track.iter().map(|(la, lo)| json!([la, lo])).collect();
                    obj.insert("points".into(), Value::Array(pts));
                }
            }
        }
        enriched.push(row);
    }

    let parsed = crosscheck::parse_records(&Value::Array(enriched));
    let m = audit::metrics(&parsed);
    let found = audit::findings(&m);
    let suggs = audit::suggestions(&m, &found);

    let findings_json: Vec<Value> = found
        .iter()
        .map(|f| {
            json!({
                "code": f.code,
                "level": match f.level {
                    audit::Level::Info => "info",
                    audit::Level::Warn => "warn",
                },
                "text": f.text,
            })
        })
        .collect();

    let pairs_json: Vec<Value> = m
        .pairs
        .iter()
        .take(20)
        .map(|&(i, j, ov, rev)| {
            json!({
                "aIndex": i + 1,
                "bIndex": j + 1,
                "aRrid": record_ids.get(i).copied().unwrap_or(0),
                "bRrid": record_ids.get(j).copied().unwrap_or(0),
                "overlap": ov,
                "reversed": rev,
            })
        })
        .collect();

    json_ok(
        request,
        json!({
            "tracksLoaded": tracks_loaded,
            "metrics": {
                "count": m.count,
                "spanDays": m.span_days,
                "streakBest": m.streak_best,
                "streakCur": m.streak_cur,
                "hour": m.hour,
                "hourShare": m.hour_share,
                "distMean": m.dist_mean,
                "distCv": m.dist_cv,
                "paceMean": m.pace_mean,
                "paceText": if m.pace_mean > 0.0 { crosscheck::format_pace(m.pace_mean) } else { "—".into() },
                "paceCv": m.pace_cv,
                "nearMidnight": m.near_midnight,
                "tzDesc": m.tz_desc,
            },
            "findings": findings_json,
            "suggestions": suggs,
            "pairs": pairs_json,
        }),
    )
}

/// AI 运动项目列表：`GET /api/ai/list`。
pub(crate) fn handle_ai_list(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let client = {
        let st = lock_state(&state);
        if !st.logged_in() {
            return json_err(request, "请先登录");
        }
        let Some(c) = st.client() else {
            return json_err(request, "当前账号没有可用会话，请重新登录");
        };
        c.clone()
    };

    match ai::fetch_list(&client) {
        Ok(list) => {
            let items: Vec<Value> = list
                .into_iter()
                .map(|s| json!({ "id": s.id, "name": s.name }))
                .collect();
            json_ok(request, json!({ "items": items }))
        }
        Err(e) => json_err_kind(request, &e),
    }
}

/// AI 运动历史记录：`GET /api/ai/records?sportId=&pageSize=`。
pub(crate) fn handle_ai_records(
    request: tiny_http::Request,
    state: Shared,
    query: &str,
) -> Result<(), Error> {
    let Some(sport_id) = query_param(query, "sportId").and_then(|v| v.parse::<i64>().ok()) else {
        return json_err(request, "缺少合法的 sportId 参数");
    };
    let page_size = query_param(query, "pageSize")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(20)
        .clamp(1, 100);

    let client = {
        let st = lock_state(&state);
        if !st.logged_in() {
            return json_err(request, "请先登录");
        }
        let Some(c) = st.client() else {
            return json_err(request, "当前账号没有可用会话，请重新登录");
        };
        c.clone()
    };

    match ai::fetch_records(&client, sport_id, page_size) {
        Ok(data) => json_ok(request, data),
        Err(e) => json_err_kind(request, &e),
    }
}

/// AI 运动成绩提交：`POST /api/ai/submit`。
pub(crate) fn handle_ai_submit(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let Some(sport_id) = body.get("sportId").and_then(Value::as_i64) else {
        return json_err(request, "缺少 sportId");
    };
    let mode_str = body.get("mode").and_then(Value::as_str).unwrap_or("count");
    let Some(val) = body.get("value").and_then(Value::as_i64).filter(|&v| v > 0) else {
        return json_err(request, "次数或分钟数必须是正整数");
    };
    let mode = match mode_str {
        "minutes" => ai::AiMode::Minutes(val),
        "count" => ai::AiMode::Count(val),
        other => {
            return json_err(
                request,
                &format!("不支持的模式：{other}（仅 count / minutes）"),
            );
        }
    };
    let at_ms = body.get("atMs").and_then(Value::as_i64).filter(|&v| v > 0);

    let client = {
        let st = lock_state(&state);
        if !st.logged_in() {
            return json_err(request, "请先登录");
        }
        let Some(c) = st.client() else {
            return json_err(request, "当前账号没有可用会话，请重新登录");
        };
        c.clone()
    };

    match ai::upload(&client, sport_id, mode, at_ms) {
        Ok(resp) => json_ok(request, resp),
        Err(e) => json_err_kind(request, &e),
    }
}
