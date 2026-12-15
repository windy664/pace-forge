//! 定时计划与今日执行状态的读写。
//!
//! 计划文件是唯一事实来源：界面整体覆盖写，调度器只读内存副本。今日状态
//! 由调度器维护，这里只负责拼成界面要的形状。

#![allow(
    clippy::needless_pass_by_value,
    reason = "与其它路由处理器保持同一签名，由 web::handle 统一分发并交出 state"
)]

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::error::Error;
use crate::web::http::{json_err, json_ok};
use crate::web::schedule::{self, Entry, Plan};
use crate::web::state::{Shared, lock_state};

/// 账号在计划里的展示信息。
fn account_view(state: &Shared, uid: &str) -> Value {
    let st = lock_state(state);
    st.book
        .accounts
        .iter()
        .find(|a| a.id == uid)
        .map_or(Value::Null, |a| {
            json!({
                "id": a.id,
                "name": a.name,
                "username": a.username,
                "loggedIn": a.logged_in(),
            })
        })
}

fn plan_view(plan: &Plan) -> Value {
    serde_json::to_value(plan).unwrap_or_else(|_| json!({}))
}

fn entry_view(entry: Option<&Entry>) -> Value {
    entry.map_or(Value::Null, |e| {
        json!({
            "status": e.status,
            "atMs": e.at_ms,
            "reason": e.reason,
            "summary": e.summary,
            "attempts": e.attempts,
            "nextRetryMs": e.next_retry_ms,
        })
    })
}

/// `GET /api/schedules`：计划 + 今日各账号状态。
pub(crate) fn handle_schedules_get(
    request: tiny_http::Request,
    state: Shared,
) -> Result<(), Error> {
    let today = schedule::today_key(crate::crypto::envelope::now_ms());
    let (config, load_error, windows, windows_day, entries) = {
        let st = lock_state(&state);
        let rt = &st.schedule;
        let entries = rt.state.days.get(&today).cloned().unwrap_or_default();
        (
            rt.config.clone(),
            rt.load_error.clone(),
            rt.windows.clone(),
            rt.windows_day.clone(),
            entries,
        )
    };

    let plans: Vec<Value> = config
        .plans
        .iter()
        .map(|p| {
            let mut v = plan_view(p);
            if let Some(obj) = v.as_object_mut() {
                obj.insert("uid".into(), json!(p.uid));
                obj.insert("account".into(), account_view(&state, &p.uid));
                obj.insert("today".into(), entry_view(entries.get(&p.uid)));
            }
            v
        })
        .collect();

    let common = schedule::common_window_of(&config, &windows);
    let start_info = schedule::start_window(&config, &windows);
    let windows: HashMap<String, Value> = windows
        .iter()
        .map(|(uid, w)| {
            (
                uid.clone(),
                w.map_or(Value::Null, |w| {
                    json!({
                        "start": schedule::fmt_min(w.start_min),
                        "end": schedule::fmt_min(w.end_min),
                    })
                }),
            )
        })
        .collect();

    json_ok(
        request,
        json!({
            "today": today,
            "gapMin": config.gap_min,
            "dryRun": config.dry_run,
            "graceMin": config.grace_min,
            "plans": plans,
            "windows": windows,
            "windowsDay": windows_day,
            "loadError": load_error,
            "commonWindow": {
                "start": schedule::fmt_min(common.start_min),
                "end": schedule::fmt_min(common.end_min),
            },
            "spreadStart": start_info.map(|w| json!({
                "suggested": schedule::fmt_min(w.suggested),
                "lo": schedule::fmt_min(w.lo),
                "hi": schedule::fmt_min(w.hi),
                "need": w.need,
                "have": w.have,
                "feasible": w.feasible(),
            })),
        }),
    )
}

/// `POST /api/schedules`：整体替换计划并落盘。
pub(crate) fn handle_schedules_put(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    // 校验/落盘错误必须回 JSON：直接 `?` 只会让工作线程记日志，客户端拿不到响应。
    match schedule::replace_config(&state, body) {
        Ok(saved) => json_ok(
            request,
            json!({
                "ok": true,
                "plans": saved.plans.len(),
                "gapMin": saved.gap_min,
            }),
        ),
        Err(e) => crate::web::http::json_err_kind(request, &e),
    }
}

/// `POST /api/schedules/spread`：只算槽位，不落盘。
pub(crate) fn handle_schedules_spread(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    json_ok(request, schedule::preview_spread(&state, body))
}

/// `POST /api/schedules/resample`：重算距离/时长中位数并落盘。
///
/// body 可带 `uid` 只重算一个；不带则重算全部可用的计划。
pub(crate) fn handle_schedules_resample(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    // 前端账号 id 有序列化成数字的情况，只按字符串取会得到 None，
    // 结果把「重采样当前账号」变成重采样全部。
    let uid: Option<String> = body.get("uid").and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_i64().map(|n| n.to_string()))
    });
    let targets: Vec<String> = {
        let st = lock_state(&state);
        st.schedule
            .config
            .plans
            .iter()
            .filter(|p| uid.as_deref().is_none_or(|u| p.uid == u))
            .map(|p| p.uid.clone())
            .collect()
    };
    if targets.is_empty() {
        return json_err(request, "没有要重采样的计划");
    }

    let mut updated = Vec::new();
    let mut failed = Vec::new();
    for id in targets {
        match schedule::resample_plan(&state, &id) {
            Ok(plan) => updated.push(json!({
                "uid": id,
                "distanceLo": plan.distance_lo,
                "distanceHi": plan.distance_hi,
                "durationLo": plan.duration_lo,
                "durationHi": plan.duration_hi,
            })),
            Err(e) => failed.push(json!({"uid": id, "reason": e.message()})),
        }
    }
    json_ok(request, json!({"updated": updated, "failed": failed}))
}

/// `POST /api/schedules/{uid}/run-now`：立即执行一次。
pub(crate) fn handle_schedule_run_now(
    request: tiny_http::Request,
    state: Shared,
    uid: &str,
) -> Result<(), Error> {
    match schedule::run_now(&state, uid) {
        Ok(v) => json_ok(request, v),
        Err(e) => crate::web::http::json_err_kind(request, &e),
    }
}

/// `POST /api/schedules/{uid}/skip`：今天不再尝试。
pub(crate) fn handle_schedule_skip(
    request: tiny_http::Request,
    state: Shared,
    uid: &str,
) -> Result<(), Error> {
    match schedule::skip_today(&state, uid) {
        Ok(()) => json_ok(request, json!({"ok": true})),
        Err(e) => crate::web::http::json_err_kind(request, &e),
    }
}
