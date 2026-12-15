#![allow(
    clippy::cast_possible_truncation,
    reason = "浮点取整与窄化发生在坐标、像素和桶下标上，输入已由 1e4 级尺寸与 ±180° 坐标界定"
)]
#![allow(
    clippy::cast_precision_loss,
    reason = "整数转浮点是距离、像素与计数口径，值域远小于 2^53"
)]
#![allow(
    clippy::items_after_statements,
    reason = "局部 use 只服务于紧邻的几行，提到顶部会让可信范围变大"
)]
#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是接口约定（axum 提取器 / marker 语义），改引用会引入不必要的生命周期"
)]
#![allow(
    clippy::too_many_lines,
    reason = "这些是平铺的数据表、注册表或测试夹具，按行数切开反而看不出全貌"
)]

//! `/api/plan` 与 `/api/run`：参数解析、轨迹规划、预演与提交。

use crate::error::{Error, ErrorKind};
use crate::web::dto::run::PlanForm;
use crate::web::http::{json_err, json_err_kind, json_ok};
use crate::web::state::{Shared, lock_state};
use serde_json::{Value, json};

/// 轨迹预演：本地生成轨迹 + 提交报文，不联网。
///
/// 这一步能验证轨迹几何、分桶、签名是否合规，但**不会**真的提交——
/// 真实提交需要先拿服务端的规则/围栏/打卡点，且要过静默期。
/// 把用户在界面上填的中心点统一转成 BD-09。
///
/// 服务端的围栏、打卡点，以及规划器内部的几何全是 BD-09；前端地图用的
/// 却是高德瓦片（GCJ-02 网格）。所以外部坐标进规划器之前必须先落到
/// BD-09，否则整条轨迹会整体平移 400~600 米，看起来「跑了但点全错」。
/// 解析前端给的终点（可选）。坐标口径与锚点一致（默认 GCJ-02，服务端要 BD-09）。
///
/// 两个字段都没填、或都是 0，就当没指定终点——保持原来的闭环行为。
pub(crate) fn parse_end(f: &PlanForm) -> Option<(f64, f64)> {
    let (la, ln) = f.end_raw()?;
    input_to_bd09(la, ln, f.coord_sys()).ok()
}

pub(crate) fn input_to_bd09(lat: f64, lng: f64, sys: &str) -> Result<(f64, f64), Error> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return Err(ErrorKind::fence(format!("经纬度超出范围: ({lat}, {lng})")));
    }
    if lat.abs() < 1e-9 && lng.abs() < 1e-9 {
        return Err(ErrorKind::fence(
            "(0, 0) 不是有效位置；请填校区经纬度，或点「在地图上点选」".into(),
        ));
    }
    Ok(match sys {
        "wgs84" => crate::api::coord::wgs84_to_bd09(lat, lng),
        "bd09" => (lat, lng),
        // 默认按 GCJ-02：国内能复制到的坐标九成来自高德/腾讯
        _ => crate::api::coord::gcj02_to_bd09(lat, lng),
    })
}

/// 中心点来源：表单坐标优先，其次是配置锚点，最后才去服务端拉围栏。
#[derive(Debug, PartialEq)]
enum CenterSource {
    Input((f64, f64)),
    Anchor((f64, f64)),
    Fences,
}

fn center_source(input: Option<(f64, f64)>, anchor: Option<(f64, f64)>) -> CenterSource {
    match (input, anchor) {
        (Some(p), _) => CenterSource::Input(p),
        (None, Some(a)) => CenterSource::Anchor(a),
        (None, None) => CenterSource::Fences,
    }
}

pub(crate) fn handle_plan(
    request: tiny_http::Request,
    state: Shared,
    body: &serde_json::Value,
) -> Result<(), Error> {
    let f = PlanForm::parse(body);
    let distance_km = f.distance_km();
    let duration_min = f.duration_min();
    // 0 或缺失都表示「没指定」，交给模型按配速推算。
    // 手填步数很容易和配速对不上——12 分钟 2300 步 = 192 步/分，
    // 而 2.78 m/s 的典型步频只有 158，差 34 步会被自检判 GAIT_MISMATCH。
    let steps = f.steps();
    let sport_type = f.sport_type();
    let run_mode = f.run_mode();
    let start_at_ms = f.start_at_ms();

    // 中心点：表单坐标 → 配置锚点 → 围栏环心 → 明确报错。
    //
    // 这里原来兜底 `(30.5, 104.0)`（成都）。校区在东北某平原校区，围栏一旦拉不到
    // 就规划出一条跨省轨迹，用户看到的是「能生成、但点全错」。兜底坐标不该
    // 出现在业务路径上——报错比假轨迹有用。
    //
    // 顺带修掉上一版的问题：原来持着 state 锁调 fetch_fences 做网络请求，
    // 会把 /api/accounts 之类的请求全部堵住，页面看起来像卡死。
    let (lat, lng) = match center_source(f.center(), crate::api::fence::env_anchor()) {
        CenterSource::Input((a, b)) => match input_to_bd09(a, b, f.coord_sys()) {
            Ok(c) => c,
            Err(e) => return json_err_kind(request, &e),
        },
        CenterSource::Anchor(c) => c,
        CenterSource::Fences => {
            let client = {
                let st = lock_state(&state);
                st.client().cloned()
            };
            let Some(client) = client else {
                return json_err(
                    request,
                    "未登录时必须在表单里填写校区经纬度，否则不知道往哪儿规划",
                );
            };
            match crate::api::fence::fetch_fences(&client)
                .and_then(|fs| crate::api::fence::center_from_fences(&fs))
            {
                Ok(c) => c,
                Err(e) => return json_err_kind(request, &e),
            }
        }
    };

    if distance_km <= 0.0 || distance_km > 42.0 {
        return json_err(request, "距离需在 0~42 公里之间");
    }
    if duration_min <= 0.0 || duration_min > 120.0 {
        return json_err(request, "时长需在 0~120 分钟之间（超过服务端必然驳回）");
    }

    // ---- 已登录：走真实流程拿围栏和打卡点 ----
    {
        let maybe_client = {
            let st = lock_state(&state);
            if st.logged_in() {
                st.client().cloned()
            } else {
                None
            }
        };
        if let Some(client) = maybe_client {
            let p = crate::api::flow::RunParams {
                center_lat: lat,
                center_lng: lng,
                distance_m: distance_km * 1000.0,
                duration_sec: crate::number::round_to_i64(duration_min * 60.0).unwrap_or(0),
                sport_type,
                run_mode,
                free_run: sport_type != 1,
                start_at_ms,
                custom_path: custom_path_bd09(&f),
                end: parse_end(&f),
                alt_range: f.alt_range(),
                prefer_stadium: f.prefer_stadium(),
                stadium_order: if f.stadium_spatial_order() {
                    crate::api::flow::StadiumOrder::Spatial
                } else {
                    crate::api::flow::StadiumOrder::Service
                },
                prefer_roads: f.prefer_roads(),
                ..Default::default()
            };
            let logs: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
                std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let l2 = std::rc::Rc::clone(&logs);
            let mut log = move |s: &str| l2.borrow_mut().push(s.to_string());
            let r = crate::api::flow::dry_run(&client, &p, &mut log);
            drop(log);

            if let Ok(o) = r {
                return respond_online(request, &o, distance_km, duration_min, &logs);
            }
            // dry_run 失败就退回本地合成，但要把原因带出来——
            // 否则页面只显示「本地合成」，完全不知道服务端哪一步卡住了
            if let Err(e) = r {
                // 把日志一起带出去。自检失败时日志里逐条写着哪个检查没过，
                // 只回一句「自检未通过」等于让用户猜。
                return json_ok(
                    request,
                    json!({
                        "ok": false,
                        "error": format!("真实流程失败：{e}"),
                        "logs": logs.borrow().clone(),
                    }),
                );
            }
        }
    }

    respond_local(request, &f, lat, lng, steps, sport_type)
}

/// 在线预演成功时的响应：围栏、打卡点覆盖、抽稀轨迹、步频自相关。
///
/// 这一段原来长在 `handle_plan` 的 `if let Ok(o)` 里，纯搬移：逻辑和文案一字未改。
fn respond_online(
    request: tiny_http::Request,
    o: &crate::api::flow::RunOutcome,
    distance_km: f64,
    duration_min: f64,
    logs: &std::rc::Rc<std::cell::RefCell<Vec<String>>>,
) -> Result<(), Error> {
    // 围栏多边形
    let fence = o.fence.as_ref().map(|f| {
        // `Fence.ring` 是 **BD-09**（`fence::point_xy` 统一转过了），
        // 而底图是高德瓦片（GCJ-02 网格）。以前直接把 BD-09 的环
        // 喂给 `L.polygon`，围栏整体偏出去几百米——issue #3 里
        // 「电子围栏处于偏离状态」就是这个。轨迹点和打卡点当时都
        // 转过了，唯独围栏漏了。
        let to_gcj = |ring: &Vec<(f64, f64)>| -> Vec<Value> {
            ring.iter()
                .map(|&(la, lo)| {
                    let (gl, go) = crate::api::coord::bd09_to_gcj02(la, lo);
                    json!([gl, go])
                })
                .collect()
        };
        let ring = f.selected.polygons.first().cloned().unwrap_or_default();
        json!({
            "name": f.selected.name,
            "runAreaId": f.selected.run_area_id,
            "fallback": f.fallback,
            "distance": f.distance_m,
            "ring": ring.clone(),
            "ringGcj": to_gcj(&ring),
            "allPolygons": f.selected.polygons,
            "allPolygonsGcj": f.selected.polygons.iter().map(to_gcj).collect::<Vec<_>>(),
        })
    });

    // 打卡点 + 是否被轨迹覆盖
    let track_xy: Vec<(f64, f64)> = o.track.iter().map(|t| (t.lat, t.lon)).collect();
    let cps: Vec<Value> = o
        .points
        .coords
        .iter()
        .enumerate()
        .map(|(i, &(a, b))| {
            let nearest = track_xy
                .iter()
                .map(|q| crate::track::geo::distance((a, b), *q))
                .fold(f64::MAX, f64::min);
            // 高德地图按 GCJ-02 网格切瓦片，前端摆点位必须用这一套，
            // 否则点位会整体偏出去几百米
            let (ga, go) = o.points.gcj_coords.get(i).copied().unwrap_or((a, b));
            json!({
                "index": i + 1,
                "lat": a,
                "lng": b,
                "gcjLat": ga,
                "gcjLng": go,
                "passed": nearest < 15.0,
                "nearest": (nearest * 10.0).round() / 10.0,
            })
        })
        .collect();

    let passed = cps.iter().filter(|c| c["passed"] == true).count();
    let step = (o.track.len() / 300).max(1);
    let coords: Vec<Value> = o
        .track
        .iter()
        .step_by(step)
        // 底图是高德（GCJ-02 网格），轨迹点也要转过去才和瓦片对齐
        .map(|t| {
            let (gl, go) = crate::api::coord::bd09_to_gcj02(t.lat, t.lon);
            json!([gl, go])
        })
        .collect();

    let ac = {
        let c: Vec<f64> = o
            .sim
            .step_buckets
            .iter()
            .map(|b| f64::from(b.steps_num))
            .collect();
        if c.len() >= 4 {
            let m = c.iter().sum::<f64>() / c.len() as f64;
            let den: f64 = c.iter().map(|x| (x - m).powi(2)).sum();
            if den > 1e-9 {
                c.windows(2).map(|w| (w[0] - m) * (w[1] - m)).sum::<f64>() / den
            } else {
                0.0
            }
        } else {
            0.0
        }
    };

    json_ok(
        request,
        json!({
            "online": true,
            "distance": distance_km,
            "duration": duration_min,
            "actualLength": o.real_length_m,
            "steps": o.total_steps,
            "avgCadence": (o.avg_cadence * 10.0).round() / 10.0,
            "pointCount": o.track_points,
            "bucketCount": o.sim.step_buckets.len(),
            "stepAutocorr": (ac * 1000.0).round() / 1000.0,
            "blocked": o.report.blocked(),
            "issueSummary": o.report.summary(),
            "issues": o.report.lines(),
            "fence": fence,
            "checkpoints": cps,
            "checkpointTotal": o.points.coords.len(),
            "checkpointPassed": passed,
            "coords": coords,
            "mode": "online",
            "trackMode": o.track_mode,
            "stadiumFallback": o.stadium_fallback,
            "policy": {
                "minDistance": o.policy.min_distance,
                "validTime": o.policy.valid_time,
            },
            "logs": logs.borrow().clone(),
            "note": "已连服务端：围栏与打卡点为真实数据，未提交",
        }),
    )
}

/// 离线预览：本地合成轨迹与报文，不联网。
///
/// `handle_plan` 的两条路径之一（未登录、或在线预演失败后退回）。纯搬移。
fn respond_local(
    request: tiny_http::Request,
    f: &PlanForm,
    lat: f64,
    lng: f64,
    steps: Option<i32>,
    sport_type: i32,
) -> Result<(), Error> {
    let distance_km = f.distance_km();
    let duration_min = f.duration_min();
    let total_m = distance_km * 1000.0;
    let total_sec = crate::number::round_to_i64(duration_min * 60.0).unwrap_or(0);
    let start_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| crate::number::u128_to_i64_saturating(d.as_millis()));

    // ── 模式：自由路线 or 操场绕圈 ──
    let mode = f.mode.as_deref().unwrap_or("free");
    if f.stadium_spatial_order() {
        return json_err(request, "空间顺序模式需要在线打卡点；请登录后预演");
    }
    let lane = f.lane();

    // 离线预览用的是**固定尺寸**的标准跑道（`STRAIGHT` + `lane_radius`），
    // 而以你填的坐标当圆心。真正提交时走的是 `try_stadium_track`——拿打卡点
    // 反推场心、尺寸、朝向。两者不是同一条线，所以离线预览只能当「大概长这
    // 样」看；要看真轨迹得连上服务端（在线模式会跑一次 dry_run）。
    let (xy, _planner_len) = if mode == "stadium" {
        let spec = crate::track::StadiumSpec::new(lat, lng).with_lane(lane);
        let lap = crate::track::lap_length(lane);
        let laps = (total_m / lap).max(0.5);
        let pts = crate::track::stadium_track(&spec, laps, 5.0);
        let l = crate::track::geo::path_length(&pts);
        (pts, l)
    } else {
        let req = crate::track::PlanRequest {
            center_lat: lat,
            center_lng: lng,
            checkpoints: Vec::new(),
            total_distance_m: total_m,
            total_sec,
            start_ms,
            sport_type,
            // 5m 一个采样点。实测真机三条记录都是 4.8m/点
            // （1.93km/406 点、1.81km/375 点、2.04km/419 点），
            // 改成 10m 点数就只剩一半，反而和真机对不上。
            sample_step_m: 5.0,
            end: None,
        };
        use rand::SeedableRng;
        let mut rng =
            rand::rngs::StdRng::seed_from_u64(crate::number::i64_to_u64(start_ms).unwrap_or(0));
        let t = match crate::track::plan(&req, &mut rng) {
            Ok(t) => t,
            Err(e) => return json_err_kind(request, &e),
        };
        let pts: Vec<(f64, f64)> = t.points.iter().map(|p| (p.lat, p.lon)).collect();
        (pts, t.actual_length_m)
    };

    // ── 上报采样：等时间 5 秒（真机节奏）──
    //
    // 以前是「按 5m 密采样出点 → 由速度反推时间戳」，同一条 1683m/555s 的
    // 轨迹会在预览里画 337 个点、1.65 秒一个，真机是 114 个点、4.91 秒一个
    // ——预览和真正提交上去的那份数据不是一个节奏。这里跟 `flow::dry_run`
    // 走同一条采样路径（几何仍是 5m 密折线，上报点按 5 秒沿折线取）。
    // 这一支是「自由规划」预览，`PlanRequest.checkpoints` 是空的，
    // 所以没有点位可对齐（带点位的支路在 `flow::dry_run`）。
    let cp_pairs: Vec<(f64, f64)> = Vec::new();
    let times = crate::track::sample_times(total_sec, start_ms, crate::track::SAMPLE_INTERVAL_SEC);
    // 步行深谷全模式启用（计分跑与户外行为一致）：与 `simulate` 同一份 kin，
    // 两侧深谷/停顿位置由同一种子决定，逐点一致。
    let walk_kin = crate::track::KinParams {
        walk_gain: 1.0,
        ..crate::track::KinParams::default()
    };
    let track_points: Vec<crate::track::TrackPoint> = crate::track::sample_by_time(
        &xy,
        &times,
        crate::number::i64_to_u64(start_ms).unwrap_or(0),
        &walk_kin,
        1.0,
        8.0,
        &[],
        &cp_pairs,
    );
    if track_points.len() < 2 {
        return json_err(request, "时间戳生成失败");
    }
    let real_len = crate::track::geo::path_length(
        &track_points
            .iter()
            .map(|q| (q.lat, q.lon))
            .collect::<Vec<_>>(),
    )
    .round() as i64;
    let pts3: Vec<(f64, f64, i64)> = track_points
        .iter()
        .map(|q| (q.lat, q.lon, q.time_ms))
        .collect();

    // ── 生物力学合成 ──
    let sim_params = crate::track::SimParams {
        total_distance_m: real_len as f64,
        total_sec,
        start_ms,
        target_steps: steps,
        seed: crate::number::i64_to_u64(start_ms).unwrap_or(0),
        kin: walk_kin,
        ..Default::default()
    };
    let sim = match crate::track::simulate(&pts3, &sim_params) {
        Ok(s) => s,
        Err(e) => return json_err_kind(request, &e),
    };
    let steps = sim.total_steps;

    // ── 提交前自检 ──
    let cp_tuples: Vec<(f64, f64, String)> = Vec::new();
    let check = crate::track::Check {
        points: &track_points,
        sim: &sim,
        params: &sim_params,
        checkpoints: &cp_tuples,
        total_distance_m: real_len,
        total_time_sec: total_sec,
        total_steps: steps,
        start_time_ms: start_ms,
        stop_time_ms: start_ms + total_sec * 1000,
        pace_range: None,
        step_range: None,
        expected_interval_sec: Some(crate::track::SAMPLE_INTERVAL_SEC),
    };
    let report = crate::track::inspect(&check);

    // ── 报文 ──
    //
    // 这里原来把 jitter 写死成 vec![1.0; n] 再交给 build，结果所有桶权重
    // 相同，步数退化成常数序列（一阶自相关 ≈ 0），正是 README 说「一眼假」
    // 的那种机器指纹。现在 build 直接取 sim 的桶，不再吃 jitter。
    let params = crate::api::submit::SubmitParams {
        uid: "10000000".into(),
        unid: "0".into(),
        uuid: "00000000-0000-4000-8000-000000000000".into(),
        sport_type,
        total_distance_m: real_len,
        total_time_sec: total_sec,
        total_steps: steps,
        start_time_ms: start_ms,
        stop_time_ms: start_ms + total_sec * 1000,
        sel_distance_m: crate::number::f64_to_i64(real_len as f64 * 0.9).unwrap_or(0),
        sel_run_time_sec: crate::number::f64_to_i64(total_sec as f64 * 0.9).unwrap_or(0),
        policy: "0".into(),
        run_area_id: 0,
        alt_range: None,
        geo_fences_json: "[]".into(),
        total_ascent: 0,
    };

    let sub = match crate::api::submit::build(&params, &track_points, &[], &sim) {
        Ok(s) => s,
        Err(e) => return json_err_kind(request, &e),
    };
    let track = crate::track::PlanResult {
        points: track_points.clone(),
        checkpoints: Vec::new(),
        actual_length_m: real_len as f64,
    };

    // 轨迹点抽稀给前端画图（全量 400+ 点没必要都传）
    let step = (track.points.len() / 200).max(1);
    let coords: Vec<serde_json::Value> = track
        .points
        .iter()
        .step_by(step)
        .map(|p| json!([p.lat, p.lon]))
        .collect();

    let bucket_count = (total_sec / 10).max(1);
    let issues: Vec<String> = report.lines();
    let ac = {
        let c: Vec<f64> = sim
            .step_buckets
            .iter()
            .map(|b| f64::from(b.steps_num))
            .collect();
        if c.len() >= 4 {
            let m = c.iter().sum::<f64>() / c.len() as f64;
            let den: f64 = c.iter().map(|x| (x - m).powi(2)).sum();
            if den > 1e-9 {
                c.windows(2).map(|w| (w[0] - m) * (w[1] - m)).sum::<f64>() / den
            } else {
                0.0
            }
        } else {
            0.0
        }
    };
    json_ok(
        request,
        json!({
            "distance": distance_km,
            "duration": duration_min,
            "steps": steps,
            "predictedSpeed": sub.save_record["speed"],
            "predictedCalorie": sub.save_record["calorie"],
            "avgStepFreq": sub.save_record["avgStepFreq"],
            "complete": sub.save_record["complete"],
            "signature": sub.save_record["signature"],
            "payloadBytes": serde_json::to_string(&sub.save_record).map_or(0, |s| s.len()),
            "pointCount": track.points.len(),
            "actualLength": (track.actual_length_m * 100.0).round() / 100.0,
            "bucketCount": bucket_count,
            "checkpoints": track.checkpoints.len(),
            "coords": coords,
            "mode": mode,
            // 离线预览不是真实提交的几何：操场模式这里画的是固定尺寸标准跑道，
            // 在线提交时是从打卡点反推的椭圆。前端据此提示一句。
            "preview": true,
            "lane": lane,
            "avgCadence": (sim.avg_cadence * 10.0).round() / 10.0,
            "stepAutocorr": (ac * 1000.0).round() / 1000.0,
            "blocked": report.blocked(),
            "issueSummary": report.summary(),
            "issues": issues,
            "note": "本地预演，未提交到服务器",
        }),
    )
}

// ---------- 记分跑：学期进度 ----------

// ---------- 账号管理 ----------

/// 解析手绘轨迹。
///
/// 前端底图是高德，瓦片按 GCJ-02 网格切，Leaflet 拿到手的就是 GCJ-02，
/// 提交报文要 BD-09，所以逐点 `gcj02_to_bd09`。
/// 少于 2 个点当作没传，退回算法规划。
/// 手绘轨迹从 GCJ-02（Leaflet 拿到的高德网格）转到 BD-09（提交口径）。
pub(crate) fn custom_path_bd09(f: &PlanForm) -> Option<Vec<(f64, f64)>> {
    f.custom_path().map(|pts| {
        pts.into_iter()
            .map(|(lat, lng)| crate::api::coord::gcj02_to_bd09(lat, lng))
            .collect()
    })
}

/// 一次运行失败的原因。
///
/// 每个变体对应 `handle_run` 原来的一个出口，携带的文本逐字不变——
/// 这是重构的硬约束：同样的输入必须回同样的响应（见 `into_response`）。
pub(crate) enum RunFailure {
    /// 参数或前置条件不合法：`json_err`（HTTP 200 + `ok:false`）
    BadRequest(String),
    /// 类型化错误：状态码与 `kind` 由 `ErrorKind` 决定（`json_err_kind`）
    Typed(Error),
    /// 提交失败：消息后附流程日志，走 `json_err`
    Submit { error: Error, logs: Vec<String> },
}

impl RunFailure {
    /// 还原成原来的 HTTP 行为。三个分支各自对应的辅助函数与改动前一致。
    fn into_response(self, request: tiny_http::Request) -> Result<(), Error> {
        match self {
            RunFailure::BadRequest(msg) => json_err(request, &msg),
            RunFailure::Typed(e) => json_err_kind(request, &e),
            RunFailure::Submit { error, logs } => {
                json_err(request, &format!("{error}\n---\n{}", logs.join("\n")))
            }
        }
    }
}

/// 跑一次（生成轨迹 + 自检 + 提交），不接触 HTTP。
///
/// 返回的 `Value` 就是原来 `json_ok` 的 `data` 部分，字段与顺序不变。
/// 抽出来的目的：调度器可以不经网络直接调用，无需伪造一个 `tiny_http::Request`
/// （设计见 docs/24、docs/25）。
pub(crate) fn run_once(state: &Shared, f: &PlanForm) -> Result<Value, RunFailure> {
    let id = lock_state(state).current.clone().unwrap_or_default();
    run_once_for(state, &id, f)
}

/// 按显式账号跑一次，不读也不写 `state.current`。
///
/// 调度器用它按计划里的账号提交，网页上的手动提交仍走 [`run_once`]。
/// 错误顺序与拆分前逐字一致：`expectUid` 校验 → 距离/时长范围 →
/// 未登录 → 无可用会话。空 `id` 传进来会落到「请先登录」，外层不能先判空。
pub(crate) fn run_once_for(state: &Shared, id: &str, f: &PlanForm) -> Result<Value, RunFailure> {
    let distance_km = f.distance_km();
    let duration_min = f.duration_min();
    let center_in = f.center();
    let run_mode = f.run_mode();
    let start_at_ms = f.start_at_ms();
    let sport_type = f.sport_type();

    // 提交前核对账号。
    //
    // 出过两次事：为了对比登录过另一个号，回来忘了切，记录落到别人账号下，
    // 本地没有删除接口，只能去 App 里手动删。调用方给了 `expectUid` 就核对，
    // 对不上直接拒。**注意这个校验必须落在 `run_once` 里**——所有提交入口
    // （HTTP 与调度器）都经过它。
    if let Some(want) = f.expect_uid() {
        let now_str = if id.is_empty() {
            "（未登录）".to_string()
        } else {
            id.to_string()
        };
        if id != want {
            return Err(RunFailure::BadRequest(format!(
                "当前登录的是 {now_str}，不是 expectUid 指定的 {want}，已拒绝提交"
            )));
        }
    }

    if distance_km <= 0.0 || distance_km > 42.0 {
        return Err(RunFailure::BadRequest("距离需在 0~42 公里之间".into()));
    }
    if duration_min <= 0.0 || duration_min > 120.0 {
        return Err(RunFailure::BadRequest(
            "时长需在 0~120 分钟之间（超过服务端必然驳回）".into(),
        ));
    }

    // 先克隆 client 再放锁——后面 fetch_fences 是网络请求，持着 Mutex
    // 做 IO 会让 /api/accounts 之类的请求全部排队，页面看起来像服务死了。
    let client = {
        let st = lock_state(state);
        let logged_in = st
            .book
            .get(id)
            .is_some_and(crate::api::accounts::Account::logged_in);
        if !logged_in {
            return Err(RunFailure::BadRequest("请先登录".into()));
        }
        let Some(c) = st.client_of(id) else {
            return Err(RunFailure::BadRequest(
                "当前账号没有可用会话，请重新登录".into(),
            ));
        };
        c.clone()
    };

    // 中心点：表单坐标 → 配置锚点 → 围栏反推。
    //
    // 这里原来兜底成 `(30.5, 104.0)`（成都），而校区在东北某平原校区。围栏拉取
    // 一旦失败，闭环就变成「成都 → 各打卡点 → 成都」，规划器报
    // 「最短闭环 1777736m」，用户看到一条跨越半个中国的轨迹。
    //
    // 兜底坐标不该出现在业务路径上：拿不到真实位置就明确报错，别静默
    // 生成一条荒唐轨迹——错误信息比一条假轨迹有用。
    let (clat, clng) = match center_source(center_in, crate::api::fence::env_anchor()) {
        CenterSource::Input((a, b)) => match input_to_bd09(a, b, f.coord_sys()) {
            Ok(c) => c,
            Err(e) => return Err(RunFailure::Typed(e)),
        },
        CenterSource::Anchor(c) => c,
        CenterSource::Fences => {
            match crate::api::fence::fetch_fences(&client)
                .and_then(|fs| crate::api::fence::center_from_fences(&fs))
            {
                // 空围栏（geoFences=null）由 center_from_fences 报可诊断的错误，
                // 不能对空数组取 [0]（issue #36）。
                Ok(c) => c,
                // 错误信息自带诊断（geoFences 个数、各围栏点数、字段名），
                // 用户直接贴过来就能判断是「服务端没数据」还是「字段改名了」。
                Err(e) => {
                    return Err(RunFailure::Typed(e));
                }
            }
        }
    };

    let custom_path = custom_path_bd09(f);

    let p = crate::api::flow::RunParams {
        center_lat: clat,
        center_lng: clng,
        distance_m: distance_km * 1000.0,
        duration_sec: crate::number::round_to_i64(duration_min * 60.0).unwrap_or(0),
        sport_type,
        run_mode,
        free_run: sport_type != 1,
        start_at_ms,
        custom_path,
        alt_range: f.alt_range(),
        prefer_stadium: f.prefer_stadium(),
        stadium_order: if f.stadium_spatial_order() {
            crate::api::flow::StadiumOrder::Spatial
        } else {
            crate::api::flow::StadiumOrder::Service
        },
        prefer_roads: f.prefer_roads(),
        ..Default::default()
    };

    // 日志用共享容器，闭包借用结束后还能读
    let logs: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
        std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let logs2 = std::rc::Rc::clone(&logs);
    let mut log = move |s: &str| logs2.borrow_mut().push(s.to_string());
    let mut confirm = |_o: &crate::api::flow::RunOutcome| true;

    let result = crate::api::flow::run_full(&client, &p, &mut log, &mut confirm);
    drop(log);

    match result {
        Ok(o) => {
            // 记下这次提交的时刻。
            //
            // 这个字段原来从没被更新过——`last_submit_ms` 只在切换账号时
            // 保留旧值，永远是 0。于是静默窗口判断 `now - last_submit >= 600s`
            // 恒成立，客户端这边等于完全不拦；连续点几下全发给服务端，
            // 每次都要等它回 10603 才知道太频繁。
            if o.submitted {
                {
                    let mut st = lock_state(state);
                    let now = crate::crypto::envelope::now_ms();
                    if let Some(a) = st.book.get_mut(id) {
                        a.last_submit_ms = now;
                    }
                    st.persist();
                }
            }
            Ok(json!({
            "submitted": o.submitted,
            "recordId": o.record_id,
            "distance": o.real_length_m,
            "steps": o.total_steps,
            "cadence": o.avg_cadence,
            "points": o.track_points,
            "obsKeys": o.obs_keys.len(),
            "logs": logs.borrow().clone(),
            }))
        }
        Err(e) => Err(RunFailure::Submit {
            error: e,
            logs: logs.borrow().clone(),
        }),
    }
}

pub(crate) fn handle_run(
    request: tiny_http::Request,
    state: Shared,
    body: &Value,
) -> Result<(), Error> {
    let f = PlanForm::parse(body);
    match run_once(&state, &f) {
        Ok(data) => json_ok(request, data),
        Err(e) => e.into_response(request),
    }
}

#[cfg(test)]
mod tests {
    use super::{CenterSource, center_source, input_to_bd09};
    use crate::api::coord::{bd09_to_gcj02, gcj02_to_bd09};
    use crate::track::geo::distance;
    use crate::web::dto::run::PlanForm;

    /// 围栏环必须从 BD-09 转到 GCJ-02，且转换量级要**明显可见**。
    ///
    /// issue #3 里「电子围栏还是处于偏离状态」的根因就是这个：`Fence.ring`
    /// 是 BD-09，前端铺的是高德瓦片（GCJ-02），以前直接画，整圈偏几百米。
    /// 这条测试钉住两件事：
    ///
    /// 1. `ringGcj` 的每个点都等于 `bd09_to_gcj02(ring)`（不是原样拷贝）；
    /// 2. 偏移量在百米量级——如果哪天有人把转换删了，位移会变成 0，
    ///    这条立刻红。
    #[test]
    fn fence_ring_must_be_converted_to_gcj() {
        // 东北某平原校区一带（issue 里那位用户的学校）
        let ring_bd = [
            (47.3794, 103.9502),
            (47.3800, 103.9510),
            (47.3790, 103.9520),
        ];
        let ring_gcj: Vec<(f64, f64)> = ring_bd.iter().map(|&(a, b)| bd09_to_gcj02(a, b)).collect();

        assert_eq!(ring_gcj.len(), ring_bd.len(), "点数不能变");
        for (i, (&(ba, bo), &(ga, go))) in ring_bd.iter().zip(&ring_gcj).enumerate() {
            assert_ne!((ba, bo), (ga, go), "第 {i} 点没有转换（原样拷贝）");
            let d = crate::track::geo::distance((ba, bo), (ga, go));
            assert!(
                (80.0..=1200.0).contains(&d),
                "第 {i} 点 BD-09→GCJ-02 位移 {d:.1}m，不在百米量级——\n\
             这条判断的依据是真机围栏整体偏几百米；如果位移接近 0，\n\
             说明转换被删了，或者两个坐标系被搞混了"
            );
        }
    }

    /// 往返一次要回到原点。
    ///
    /// 容差 1e-5 度（≈1.1m）不是凑数：BD-09 ↔ GCJ-02 是有名的**近似**变换，
    /// 官方从不公开逆变换，业界这套多项式的往返误差本身就在 0.1~1m 量级
    /// （实测这里 1.6e-6 度 ≈ 0.18m）。容差设成 1e-6 是在要求这个近似算法
    /// 精确可逆，那做不到，也不该由这条测试来保证。
    #[test]
    fn fence_ring_roundtrip_rounds_back() {
        let p = (47.3794, 103.9502);
        let (ga, go) = bd09_to_gcj02(p.0, p.1);
        let (ba, bo) = gcj02_to_bd09(ga, go);
        assert!(
            (ba - p.0).abs() < 1e-5 && (bo - p.1).abs() < 1e-5,
            "往返 ({} {}) → ({} {}) 偏差过大",
            p.0,
            p.1,
            ba,
            bo
        );
    }

    // ---- merged from former `mod alt_range_tests` ----

    /// 合法的海拔区间原样返回。
    #[test]
    fn accepts_valid_range() {
        let v = serde_json::json!({"altMin": 100, "altMax": 140});
        assert_eq!(PlanForm::parse(&v).alt_range(), Some((100.0, 140.0)));
        // 沿海校区：区间窄但仍有意义（比 GPS 高程噪声 0.8m 宽就行）
        let v = serde_json::json!({"altMin": 5.0, "altMax": 9.0});
        assert_eq!(PlanForm::parse(&v).alt_range(), Some((5.0, 9.0)));
    }

    /// 上下界搞反、只填一个、超出地形范围，一律当没填（退回默认），
    /// 不报错——用户填这个是无所谓的，填错不该让整次生成失败。
    #[test]
    fn ignores_bad_input_without_failing() {
        let cases = [
            serde_json::json!({"altMin": 140, "altMax": 100}), // 反了
            serde_json::json!({"altMin": 100}),                // 缺一个
            serde_json::json!({"altMax": 100}),                // 缺一个
            serde_json::json!({}),                             // 都没填
            serde_json::json!({"altMin": -600, "altMax": 100}), // 死海以下
            serde_json::json!({"altMin": 100, "altMax": 12000}), // 高于珠峰
            serde_json::json!({"altMin": 100, "altMax": 100.5}), // 区间太窄
            serde_json::json!({"altMin": "高", "altMax": "低"}), // 不是数字
        ];
        for c in cases {
            assert_eq!(PlanForm::parse(&c).alt_range(), None, "该拒绝的没拒绝: {c}");
        }
    }

    // ---- merged from former `mod center_input_tests` ----

    /// 三个坐标系喂同一个地点，转成 BD-09 后彼此相差几百米——这正是
    /// 不转换的代价。若哪天有人把转换删了，这条会立刻炸。
    #[test]
    fn each_coord_system_lands_somewhere_different() {
        let (lat, lng) = (47.3864, 103.9586);
        let gcj = input_to_bd09(lat, lng, "gcj02").unwrap();
        let wgs = input_to_bd09(lat, lng, "wgs84").unwrap();
        let bd = input_to_bd09(lat, lng, "bd09").unwrap();

        // bd09 原样透传
        assert_eq!(bd, (lat, lng));

        // BD-09 相对 GCJ-02 的偏移随纬度变化（经度方向被 cos(lat) 压缩，
        // 这个纬度上实测 855m），所以只断言量级，不断言具体值。
        let d_gcj = distance((lat, lng), gcj);
        assert!(
            d_gcj > 100.0 && d_gcj < 1500.0,
            "gcj02→bd09 偏移异常: {d_gcj}m"
        );

        // WGS-84 多叠一层，和 GCJ-02 的结果必须真的不一样——两者若被
        // 当成同一套处理，说明转换链有一环没接上。
        let d_wgs = distance((lat, lng), wgs);
        assert!(
            d_wgs > 100.0 && d_wgs < 2000.0,
            "wgs84→bd09 偏移异常: {d_wgs}m"
        );
        assert!(
            (d_wgs - d_gcj).abs() > 50.0,
            "两套转换结果几乎重合，可能有一层没生效: {d_wgs}m vs {d_gcj}m"
        );
    }

    #[test]
    fn rejects_invalid_center() {
        // (0,0) 是几内亚湾，不是任何一所学校
        assert!(input_to_bd09(0.0, 0.0, "gcj02").is_err());
        assert!(input_to_bd09(91.0, 123.0, "gcj02").is_err());
        assert!(input_to_bd09(47.0, 181.0, "gcj02").is_err());
        assert!(input_to_bd09(-91.0, 0.0, "wgs84").is_err());
    }

    #[test]
    fn unknown_system_falls_back_to_gcj02() {
        // 前端下拉以外的值不该让整个请求炸掉，按最常见的 GCJ-02 处理
        let a = input_to_bd09(47.3864, 103.9586, "whatever").unwrap();
        let b = input_to_bd09(47.3864, 103.9586, "gcj02").unwrap();
        assert_eq!(a, b);
    }

    /// 表单坐标优先于配置锚点，配置锚点优先于服务端围栏。
    #[test]
    fn center_source_prefers_input_then_anchor_then_fences() {
        let input = Some((47.3864, 103.9586));
        let anchor = Some((47.3794, 103.9502));
        assert_eq!(
            center_source(input, anchor),
            CenterSource::Input((47.3864, 103.9586))
        );
        assert_eq!(
            center_source(None, anchor),
            CenterSource::Anchor((47.3794, 103.9502))
        );
        assert_eq!(center_source(None, None), CenterSource::Fences);
    }
}
