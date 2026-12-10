#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是接口约定（axum 提取器 / marker 语义），改引用会引入不必要的生命周期"
)]

//! 记录列表与详情、OBS 轨迹回读、审核/违规状态，以及 `/api/raw` 透传。

use crate::api::records;
use crate::error::Error;
use crate::web::dto::records::{ObsFetchForm, RawForm};
use crate::web::http::json_err_kind;
use crate::web::http::{json_err, json_ok, query_param};
use crate::web::state::{Shared, lock_state};
use serde_json::{Value, json};

pub(crate) fn handle_obs_fetch(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let Some(key) = ObsFetchForm::parse(body).key().map(str::to_owned) else {
        return json_err(request, "key 参数缺失或格式不对");
    };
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
    match crate::api::obs::fetch_object(&client, &key) {
        Ok(v) => json_ok(request, v),
        Err(e) => json_err_kind(request, &e),
    }
}

/// 透传任意业务接口，用于探测没写进代码的接口。
///
/// body: {"path":"/api/v670/...","body":{...},"host":"run|discovery"}
pub(crate) fn handle_raw(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let form = RawForm::parse(body);
    let path = form.path();
    if !path.starts_with("/api/") {
        return json_err(request, "path 必须是 /api/ 开头");
    }
    let inner = form.inner();
    let host = if form.is_discovery() {
        crate::crypto::consts::hosts::DISCOVERY
    } else {
        crate::crypto::consts::hosts::RUN
    };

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
    let method = match body
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("POST")
    {
        "GET" => "GET",
        _ => "POST",
    };
    let full = if method == "GET" && !inner.as_object().is_none_or(serde_json::Map::is_empty) {
        let qs: Vec<String> = inner
            .as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| match v {
                        Value::String(sv) => Some(format!("{k}={}", sv.replace(' ', "%20"))),
                        Value::Number(n) => Some(format!("{k}={n}")),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if qs.is_empty() {
            format!("{host}{path}")
        } else {
            format!("{host}{path}?{}", qs.join("&"))
        }
    } else {
        format!("{host}{path}")
    };
    let payload = if method == "GET" { None } else { Some(&inner) };
    match client.request(method, &full, payload) {
        Ok(raw) => {
            let v: Value = serde_json::from_str(&raw).unwrap_or_else(
                |_| json!({"raw_text": raw.chars().take(2000).collect::<String>()}),
            );
            json_ok(request, v)
        }
        Err(e) => json_err_kind(request, &e),
    }
}

/// 违规名单自查。`GET /api/cheat?page=1`
///
/// 服务端跑批判定，和提交是否成功无关——提交成功也可能事后被标记。
/// 这个接口是唯一能自己确认的入口，所以结果要原样返回给前端，
/// 由前端区分「没有记录」和「结果未知」两种状态。
pub(crate) fn handle_cheat(
    request: tiny_http::Request,
    state: Shared,
    query: &str,
) -> Result<(), Error> {
    let page = query_param(query, "page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1i64);
    // 先克隆 client 再放锁：网络请求几十秒，持锁做 IO 会让整个面板假死。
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
    let mut lines: Vec<String> = Vec::new();
    match crate::api::cheat::query(&client, page, &mut |l| lines.push(l.to_string())) {
        Ok(report) => {
            for l in &lines {
                eprintln!("{l}");
            }
            let status = match report.status() {
                crate::api::cheat::Status::NoRecord => "no_record",
                crate::api::cheat::Status::Flagged => "flagged",
                crate::api::cheat::Status::Unknown => "unknown",
                crate::api::cheat::Status::Stale => "stale",
            };
            json_ok(
                request,
                json!({
                    "status": status,
                    "label": report.status().label(),
                    "count": report.count(),
                    "reason": report.reason(),
                    "appeal": report.appeal(),
                    "occurredAt": report.occurred_at(),
                    "rrid": report.record_id(),
                    "checkedAtMs": report.checked_at_ms,
                    "listCount": report.list.len(),
                }),
            )
        }
        Err(e) => json_err_kind(request, &e),
    }
}

pub(crate) fn handle_records(
    request: tiny_http::Request,
    state: Shared,
    query: &str,
) -> Result<(), Error> {
    let page = query_param(query, "page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1u32);
    let size = query_param(query, "size")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20u32);
    let sport = query_param(query, "type")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1u32);

    // 先把 client 克隆出来再放锁。Client 是 Clone，网络请求几十秒，
    // 持着 Mutex 做 IO 会让 /api/accounts 之类的请求全部排队，
    // 页面看起来就是「服务假死」。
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
    match records::list_records(&client, page, size, sport) {
        Ok(data) => json_ok(request, data),
        Err(e) => json_err_kind(request, &e),
    }
}

pub(crate) fn handle_record_detail(
    request: tiny_http::Request,
    state: Shared,
    rrid: i64,
) -> Result<(), Error> {
    // 先把 client 克隆出来再放锁。Client 是 Clone，网络请求几十秒，
    // 持着 Mutex 做 IO 会让 /api/accounts 之类的请求全部排队，
    // 页面看起来就是「服务假死」。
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
    match records::get_record(&client, rrid) {
        Ok(data) => json_ok(request, data),
        Err(e) => json_err_kind(request, &e),
    }
}

// ---------- HTTP 小工具 ----------
