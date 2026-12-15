#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是接口约定（axum 提取器 / marker 语义），改引用会引入不必要的生命周期"
)]
#![allow(
    clippy::too_many_lines,
    reason = "这些是平铺的数据表、注册表或测试夹具，按行数切开反而看不出全貌"
)]

//! `/api/accounts*`：账号簿的增删、切换、启停、登录与批量操作。

use crate::api::client::{Client, DeviceProfile};
use crate::api::login::{LoginOutcome, login};
use crate::api::session;
use crate::error::Error;
use crate::web::dto::accounts::{AddAccountForm, BatchForm};
use crate::web::dto::run::PlanForm;
use crate::web::http::{json_err, json_err_kind, json_ok};
use crate::web::state::{AccountSessionAction, Shared, lock_state, remote_logout};
use serde_json::{Value, json};

pub(crate) fn account_view(a: &crate::api::accounts::Account, current: bool) -> Value {
    json!({
        "id": a.id,
        "username": a.username,
        "label": a.label(),
        "name": a.name,
        "school": a.school,
        "uid": a.uid,
        "unid": a.unid,
        "loggedIn": a.logged_in(),
        "enabled": a.enabled,
        "hasPassword": !a.password_enc.is_empty(),
        "lastLoginMs": a.last_login_ms,
        "lastSubmitMs": a.last_submit_ms,
        "current": current,
    })
}

/// 账号列表的概况：用该账号自己的会话查今日里程与学期进度，不切号。
///
/// 列表里每行只多两个数，但用户不想为了看这两个数去切号。按账号克隆
/// client 再放锁，和 `/api/records` 一样避免持锁做上游 IO。
pub(crate) fn handle_account_summary(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
) -> Result<(), Error> {
    let client = {
        let st = lock_state(&state);
        let Some(account) = st.book.get(id) else {
            return json_err(request, "账号不存在");
        };
        if !account.logged_in() {
            return json_err(request, "该账号未登录，先登录再查");
        }
        let Some(client) = st.client_of(id).cloned() else {
            return json_err(request, "该账号没有可用会话，请重新登录");
        };
        client
    };

    let now = crate::crypto::envelope::now_ms();
    let tz = crate::api::obs::tz_offset_sec();
    let mut out = json!({ "id": id });

    match crate::api::records::list_records(&client, 1, 50, 1) {
        Ok(v) => out["todayKm"] = json!(today_km(&v, now, tz)),
        Err(e) => out["todayError"] = json!(e.to_string()),
    }

    match crate::api::semester::fetch_goal(&client, 1) {
        Ok(goal) => {
            let mut semester = json!({
                "sname": goal.sname,
                "validDis": goal.valid_dis,
                "targetDis": goal.target_dis,
                "daysLeft": goal.days_left(now),
            });
            // 汇总接口和「查学期」面板同源；sid 未知时退回目标接口的已完成量。
            if goal.sid > 0
                && let Ok(sm) = crate::api::semester::fetch_summary_for(&client, Some(goal.sid))
            {
                semester["validDis"] = json!(sm.semester_valid_dis);
            }
            out["semester"] = semester;
        }
        Err(e) => out["semesterError"] = json!(e.to_string()),
    }

    json_ok(request, out)
}

/// 今日里程（公里）。`startTime` 服务端有秒和毫秒两种口径。
fn today_km(v: &Value, now_ms: i64, tz_offset_sec: i64) -> f64 {
    let today = crate::api::crosscheck::local_date(now_ms, tz_offset_sec);
    let mut meters = 0.0f64;
    for row in crate::api::records::records_of(v) {
        let start = row
            .get("startTime")
            .or_else(|| row.get("start_time"))
            .and_then(|x| {
                x.as_i64()
                    .or_else(|| x.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0);
        let start_ms = if start > 0 && start < 100_000_000_000 {
            start * 1000
        } else {
            start
        };
        if start_ms <= 0 || crate::api::crosscheck::local_date(start_ms, tz_offset_sec) != today {
            continue;
        }
        meters += row
            .get("totalDistance")
            .or_else(|| row.get("totalDis"))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
    }
    (meters / 1000.0 * 100.0).round() / 100.0
}

pub(crate) fn handle_accounts(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let st = lock_state(&state);
    let cur = st.current.clone().unwrap_or_default();
    let list: Vec<Value> = st
        .book
        .accounts
        .iter()
        .map(|a| account_view(a, a.id == cur))
        .collect();
    json_ok(
        request,
        json!({
            "count": list.len(),
            "ready": st.book.ready().len(),
            "current": cur,
            "accounts": list,
        }),
    )
}

pub(crate) fn handle_add_account(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let form = AddAccountForm::parse(body);
    let username = form.username().to_string();
    let password = form.password().to_string();
    if username.is_empty() || password.is_empty() {
        return json_err(request, "手机号和密码都要填");
    }

    // 登录前还不知道 uid，用手机号做设备作用域；登录成功后再按 uid 重建
    let mut client = Client::new(DeviceProfile::for_account(&username));
    match login(&mut client, &username, &password) {
        Ok(LoginOutcome::Ok(profile)) => {
            let mut st = lock_state(&state);
            let id = if profile.uid.is_empty() {
                username.clone()
            } else {
                profile.uid.clone()
            };
            let enc = crate::api::accounts::seal_password(&password).unwrap_or_default();
            let mut acc = crate::api::accounts::Account {
                id: id.clone(),
                username: username.clone(),
                password_enc: enc,
                ..Default::default()
            };
            if let Some(old) = st.book.get(&id) {
                acc.enabled = old.enabled;
                acc.last_submit_ms = old.last_submit_ms;
            }
            st.book.upsert(acc);
            st.apply_login(&id, &profile, false);
            json_ok(
                request,
                json!({
                    "id": id,
                    "name": profile.name,
                    "school": profile.campus_name,
                    "uid": profile.uid,
                }),
            )
        }
        Ok(LoginOutcome::NeedCaptcha { uuid, message }) => {
            json_err(request, &format!("{message}（uuid={uuid}）"))
        }
        Err(e) => json_err_kind(request, &e),
    }
}

pub(crate) fn handle_del_account(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
    force: bool,
) -> Result<(), Error> {
    // 先退出登录，再从本地删掉。顺序不能反：直接删只是丢掉本地凭据，服务端
    // 会话还活着，账号仍被标记「已登录」——下次登录触发 10121 并锁一小时，
    // 用户看到的就是「删完就锁我」。
    //
    // 关键改动：以前不管退出成功与否都照删。但「服务端没确认退出」和「服务端
    // 本来就没有活会话」在返回码上分不开，一律照删的结果是把「确保不会锁」
    // 这件事交给了运气。现在有存盘 token 且退出没成功时**先不删**，把后果
    // 交给用户确认（`?force=1` 才跳过），这样「删完锁一小时」不会再意外发生。
    let mut st = lock_state(&state);
    let Some(account) = st.book.get(id) else {
        return json_ok(
            request,
            json!({"removed": false, "remoteLogout": false, "needConfirm": false}),
        );
    };
    let had_token = !account.token.is_empty();
    let remote = remote_logout(&mut st, id);

    if had_token && !remote && !force {
        return json_ok(
            request,
            json!({
                "removed": false,
                "remoteLogout": false,
                "needConfirm": true,
                "warning": "服务端没有确认退出登录（可能是网络或接口失败），现在删掉的话服务端会话可能还在，重新登录会锁一小时。建议先点「退出」，成功了再删。",
            }),
        );
    }

    if let Err(error) =
        st.end_account_session(&session::data_dir(), id, AccountSessionAction::Delete)
    {
        return json_err_kind(request, &error);
    }
    json_ok(
        request,
        json!({"removed": true, "remoteLogout": remote, "needConfirm": false}),
    )
}

/// 按账号退出登录：只清登录态，保留手机号和存盘密码。
///
/// 顶部的「退出」选中的是当前账号，这里选中的是列表中的某一行。
/// 两个入口都会清理该账号的兼容会话，保留账号与密码。
///
/// 同样要先调服务端 `/api/v6/user/logout`。只清本地 token 的话服务端
/// 会话还活着，账号被标记「已登录」，再登触发 10121 并锁一小时。
pub(crate) fn handle_logout_one(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
) -> Result<(), Error> {
    let mut st = lock_state(&state);
    let remote = remote_logout(&mut st, id);
    let was_current =
        match st.end_account_session(&session::data_dir(), id, AccountSessionAction::Logout) {
            Ok(was_current) => was_current,
            Err(error) => return json_err_kind(request, &error),
        };
    json_ok(
        request,
        json!({"ok": true, "remoteLogout": remote, "wasCurrent": was_current}),
    )
}

pub(crate) fn handle_switch(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
) -> Result<(), Error> {
    let mut st = lock_state(&state);
    if st.book.get(id).is_none() {
        return json_err(request, "账号不存在");
    }
    st.current = Some(id.to_string());
    json_ok(request, json!({"current": id}))
}

pub(crate) fn handle_toggle(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
) -> Result<(), Error> {
    let mut st = lock_state(&state);
    let enabled = match st.book.get_mut(id) {
        Some(a) => {
            a.enabled = !a.enabled;
            a.enabled
        }
        None => return json_err(request, "账号不存在"),
    };
    st.persist();
    json_ok(request, json!({"id": id, "enabled": enabled}))
}

/// 用已存密码重新登录一个账号。
pub(crate) fn handle_login_one(
    request: tiny_http::Request,
    state: Shared,
    id: &str,
) -> Result<(), Error> {
    let (username, password) = {
        let st = lock_state(&state);
        match st.book.get(id) {
            Some(a) => {
                if a.password_enc.is_empty() {
                    return json_err(request, "这个账号没存密码，删掉重新添加");
                }
                match crate::api::accounts::open_password(&a.password_enc) {
                    Ok(p) => (a.username.clone(), p),
                    Err(e) => return json_err_kind(request, &e),
                }
            }
            None => return json_err(request, "账号不存在"),
        }
    };

    let mut client = Client::new(DeviceProfile::for_account(&username));
    match login(&mut client, &username, &password) {
        Ok(LoginOutcome::Ok(profile)) => {
            let mut st = lock_state(&state);
            st.apply_login(id, &profile, false);
            json_ok(
                request,
                json!({"id": id, "name": profile.name, "uid": profile.uid}),
            )
        }
        Ok(LoginOutcome::NeedCaptcha { message, .. }) => json_err(request, &message),
        Err(e) => json_err_kind(request, &e),
    }
}

/// 批量登录所有账号。
pub(crate) fn handle_login_all(request: tiny_http::Request, state: Shared) -> Result<(), Error> {
    let todo: Vec<(String, String, String)> = {
        let st = lock_state(&state);
        st.book
            .accounts
            .iter()
            .filter(|a| a.enabled && !a.password_enc.is_empty())
            .filter_map(|a| {
                crate::api::accounts::open_password(&a.password_enc)
                    .ok()
                    .map(|p| (a.id.clone(), a.username.clone(), p))
            })
            .collect()
    };

    if todo.is_empty() {
        return json_err(request, "没有可登录的账号（需要已存密码且启用）");
    }

    let mut results = Vec::new();
    for (i, (id, user, pass)) in todo.iter().enumerate() {
        if i > 0 {
            // 错开，避免同 IP 短时间连续登录触发风控
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
        let mut client = Client::new(DeviceProfile::for_account(user));
        match login(&mut client, user, pass) {
            Ok(LoginOutcome::Ok(profile)) => {
                let mut st = lock_state(&state);
                st.apply_login(id, &profile, false);
                results.push(json!({"id": id, "ok": true, "name": profile.name}));
            }
            Ok(LoginOutcome::NeedCaptcha { message, .. }) => {
                results.push(json!({"id": id, "ok": false, "error": message}));
            }
            Err(e) => results.push(json!({
                "id": id,
                "ok": false,
                "error": e.to_string(),
                "kind": e.kind_name(),
            })),
        }
    }

    let ok = results.iter().filter(|r| r["ok"] == true).count();
    json_ok(
        request,
        json!({"total": results.len(), "ok": ok, "results": results}),
    )
}

/// 批量刷：所有就绪账号依次跑一遍。
pub(crate) fn handle_batch(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let plan = PlanForm::parse(body);
    let batch = BatchForm::parse(body);
    let distance_km = plan.distance_km();
    let duration_min = plan.duration_min();
    let run_mode = plan.run_mode();
    let start_at_ms = plan.start_at_ms();
    let sport_type = plan.sport_type();
    // 跑之前必须确认「当前会话是谁」。
    //
    // 出过事：中途登录过另一个号做对比，回来忘了切，三条记录落到别人账号下，
    // 本地又没有删除接口，只能去 App 里手动删。提交是不可撤销的操作，宁可在
    // 这里多问一句——调用方明确给了 `expectUid` 就核对，对不上直接拒。
    if let Some(want) = plan.expect_uid() {
        let now = {
            let st = lock_state(&state);
            st.current.clone()
        };
        let now_str = now.clone().unwrap_or_else(|| "（未登录）".into());
        if now.as_deref() != Some(want) {
            return json_err(
                request,
                &format!("当前登录的是 {now_str}，不是 expectUid 指定的 {want}，已拒绝提交"),
            );
        }
    }
    let dry = batch.dry();
    // 账号间隔（毫秒），默认 8 秒，避免同 IP 高频
    let gap_ms = batch.gap_ms();
    let only: Vec<String> = batch.ids();

    if distance_km <= 0.0 || distance_km > 42.0 {
        return json_err(request, "距离需在 0~42 公里之间");
    }
    if duration_min <= 0.0 || duration_min > 120.0 {
        return json_err(request, "时长需在 0~120 分钟之间（超过服务端必然驳回）");
    }

    // 挑出要跑的账号
    let targets: Vec<String> = {
        let st = lock_state(&state);
        st.book
            .ready()
            .iter()
            .filter(|a| only.is_empty() || only.contains(&a.id))
            .map(|a| a.id.clone())
            .collect()
    };
    if targets.is_empty() {
        return json_err(request, "没有可跑的账号（需要已登录且启用）");
    }

    let mut results = Vec::new();
    for (i, id) in targets.iter().enumerate() {
        if i > 0 && gap_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(gap_ms));
        }

        // 每个账号自己一份 client 快照
        let client = {
            let st = lock_state(&state);
            st.client_of(id).cloned()
        };
        let Some(client) = client else {
            results.push(json!({"id": id, "ok": false, "error": "无会话"}));
            continue;
        };

        // 静默窗口
        let since = {
            let st = lock_state(&state);
            st.book.get(id).map_or(i64::MAX, |a| {
                a.since_submit_sec(crate::crypto::envelope::now_ms())
            })
        };
        if !dry && since < crate::api::flow::SILENCE_SEC {
            results.push(json!({
                "id": id, "ok": false,
                "error": format!("距上次提交 {since}s，静默窗口 {}s 未过", crate::api::flow::SILENCE_SEC)
            }));
            continue;
        }

        // 中心点必须逐个账号自己解，不能用 `RunParams::default()` 的兜底值。
        //
        // 那条兜底是 (30.5, 104.0)（成都）。批量的请求体里根本没有坐标时，
        // 五个湖南的打卡点会围着成都绕一圈，规划器报「最短闭环 2109751m」
        // （issue #85）——用户看到的是「目标 3000m 装不下」，完全联想不到
        // 锚点在 900 公里外。这里和单跑 `handle_run` 同一套规则：请求里给了
        // 坐标就用它，没给就按该校围栏反推；反推不出来就明确报错，别硬算。
        let (clat, clng) = match plan.center() {
            Some((la, ln)) => {
                match crate::web::routes::run::input_to_bd09(la, ln, plan.coord_sys()) {
                    Ok(c) => c,
                    Err(e) => {
                        results.push(json!({"id": id, "ok": false, "error": e.to_string()}));
                        continue;
                    }
                }
            }
            None => match crate::api::fence::fetch_center(&client) {
                Ok(c) => c,
                Err(e) => {
                    results.push(json!({
                        "id": id, "ok": false,
                        "error": format!(
                            "拿不到该校的围栏中心点：{e}\n批量跑必须知道往哪儿规划——\
                    在「中心点」里点地图选点（或填经纬度）后重试；学校没配围栏时只能在表单里给坐标"
                        )
                    }));
                    continue;
                }
            },
        };

        let p = crate::api::flow::RunParams {
            center_lat: clat,
            center_lng: clng,
            distance_m: distance_km * 1000.0,
            duration_sec: crate::number::round_to_i64(duration_min * 60.0).unwrap_or(0),
            sport_type,
            run_mode,
            free_run: sport_type != 1,
            start_at_ms,
            alt_range: plan.alt_range(),
            prefer_stadium: plan.prefer_stadium(),
            stadium_order: if plan.stadium_spatial_order() {
                crate::api::flow::StadiumOrder::Spatial
            } else {
                crate::api::flow::StadiumOrder::Service
            },
            prefer_roads: plan.prefer_roads(),
            ..Default::default()
        };

        let logs = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let l2 = std::rc::Rc::clone(&logs);
        let mut log = move |s: &str| l2.borrow_mut().push(s.to_string());

        let outcome = if dry {
            crate::api::flow::dry_run(&client, &p, &mut log)
        } else {
            let mut confirm = |_o: &crate::api::flow::RunOutcome| true;
            crate::api::flow::run_full(&client, &p, &mut log, &mut confirm)
        };
        drop(log);

        match outcome {
            Ok(o) => {
                if o.submitted {
                    let mut st = lock_state(&state);
                    if let Some(a) = st.book.get_mut(id) {
                        a.last_submit_ms = crate::crypto::envelope::now_ms();
                    }
                    st.persist();
                }
                results.push(json!({
                    "id": id,
                    "ok": true,
                    "submitted": o.submitted,
                    "recordId": o.record_id,
                    "distance": o.real_length_m,
                    "steps": o.total_steps,
                    "logs": logs.borrow().clone(),
                }));
            }
            Err(e) => results.push(json!({
                "id": id, "ok": false, "error": e.to_string(),
                "logs": logs.borrow().clone(),
            })),
        }
    }

    let ok = results.iter().filter(|r| r["ok"] == true).count();
    let submitted = results.iter().filter(|r| r["submitted"] == true).count();
    json_ok(
        request,
        json!({
            "total": results.len(),
            "ok": ok,
            "submitted": submitted,
            "results": results,
        }),
    )
}

// ---------- 补跑时刻 ----------

#[cfg(test)]
mod summary_tests {
    use super::today_km;
    use crate::api::start_time::days_from_civil;
    use serde_json::json;

    /// 东八区某天 `hour` 点对应的毫秒戳。
    fn local_ms(y: i64, m: u32, d: u32, hour: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400_000 + (hour - 8) * 3_600_000
    }

    #[test]
    fn today_km_counts_seconds_and_millis() {
        let tz = 8 * 3600;
        let now = local_ms(2026, 12, 9, 12);
        let list = json!({"records": [
            {"startTime": local_ms(2026, 12, 9, 7) / 1000, "totalDistance": 2000},
            {"startTime": local_ms(2026, 12, 9, 8), "totalDis": 3000},
            {"startTime": local_ms(2026, 12, 8, 20) / 1000, "totalDistance": 9000},
        ]});
        assert_eq!(today_km(&list, now, tz), 5.0);
    }

    #[test]
    fn today_km_reads_string_timestamps() {
        let tz = 8 * 3600;
        let now = local_ms(2026, 12, 9, 23);
        let start = (local_ms(2026, 12, 9, 0) / 1000).to_string();
        let list = json!({"records": [{"start_time": start, "totalDistance": 1200}]});
        assert_eq!(today_km(&list, now, tz), 1.2);
    }
}
