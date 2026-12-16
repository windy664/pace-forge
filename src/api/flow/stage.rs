//! 分阶段准备：策略、围栏、点位、轨迹规划。
//!
//! 依次取服务端规则、围栏与打卡点，再规划几何轨迹。每个阶段只做一件事
//! 并把结果交出来，降级规则集中在 `plan_stage`。

use super::route::{try_route_on_roads, try_route_on_tiles};
use super::stadium::{
    satellite_stadium_track, should_try_stadium, stadium_spatial_track, try_stadium_track,
};
use super::{Log, RunParams, StadiumOrder};
use crate::api::client::Client;
use crate::api::fence::{self, FencePick};
use crate::api::points::{self, PointsContext};
use crate::api::policy::{self, PolicyInfo};
use crate::error::{Error, ErrorKind};
use crate::track::{Checkpoint, PlanRequest, PlanResult, TrackPoint, plan};

/// 「现在跑」这一档的起跑时刻：按「刚跑完」处理。
///
/// 结束时刻 = `server_now - margin_ms`，起跑时刻再倒推一整个时长，所以
/// `stop = start + duration*1000 <= now - margin` 恒成立（只要时间合同时长
/// 与时长一致）。抽成纯函数是为了能直接单测这条不等式——它原来藏在
/// `dry_run` 里，只能靠读代码发现 `+` 号写反了。
pub(super) fn start_for_immediate_run(server_now: i64, duration_sec: i64, margin_ms: i64) -> i64 {
    server_now - duration_sec * 1000 - margin_ms
}

/// 补跑时刻搬到服务器时间轴上。
///
/// `skew = 服务器 - 本机`，由 [`crate::api::gmttime::server_now_ms`] 给出。
/// 补跑的 `t` 是前端 `Date.now()` 算出来的，带本机误差；本机快 10 分钟时
/// 直接发就会落到服务器未来轴，被「开始 + 时长 ≤ 现在」驳回——和「现在跑」
/// 是同一条判据的两个入口。抽成纯函数，免得 `skew` 又被只写进日志。
pub(super) fn rerun_start_ms(local_t: i64, skew: Option<i64>) -> i64 {
    local_t + skew.unwrap_or(0)
}

/// 沿边界绕圈前先说清「这个围栏最多能跑多少」（#21）。
///
/// 圈数上限是 3 圈，目标超过 `3 × 内缩周长` 就一定生成不到。以前只在结果里
/// 打「偏差 -29.9%」，用户分不清是围栏就这么大还是生成器坏了；这行日志在
/// 提交之前给出可调的目标值。只提示，不拒绝、不自动改目标。
pub(super) fn log_fence_capacity(fence: &[(f64, f64)], want_m: f64, inset_m: f64, log: &mut Log) {
    let (one_lap, cap) = crate::track::fence_route::along_fence_capacity(fence, inset_m);
    if one_lap > 0.0 && want_m > cap {
        log(&format!(
            "[track] 围栏内缩后周长 {:.2}km，最多 {} 圈 ≈ {:.2}km；目标 {:.2}km 超出，沿边界只能生成约 {:.2}km",
            one_lap / 1000.0,
            crate::track::fence_route::MAX_FENCE_LAPS,
            cap / 1000.0,
            want_m / 1000.0,
            cap / 1000.0
        ));
    }
}

/// ① 拉取策略串（记分跑在时段外会 11016，允许按配置兜底）。
///
/// 提出来是为了让 [`super::dry_run`] 只剩「哪一步、什么顺序」，降级规则留在这里。
pub(super) fn stage_policy(
    client: &Client,
    p: &RunParams,
    log: &mut Log,
) -> Result<PolicyInfo, Error> {
    log(&format!("[policy] 拉取策略 runMode={}…", p.run_mode));
    // 记分跑在时段外会直接 11016，连策略串都拿不到。但提交报文只要
    // policy 这个字符串（实测恒为 "0"），timestamp 不进签名，点位又走
    // 独立的 /api/points，所以拿不到策略不等于不能提交。
    // 配置 run.strict_policy（PACE_STRICT_POLICY=1）可以关掉兜底，保留原来的硬失败行为。
    let strict = crate::config::global().run.strict_policy;
    let pol = match policy::fetch_policy_for(client, p.run_mode) {
        Ok(v) => {
            log(&format!(
                "√ [policy] ts={} policy={} minDistance={} validTime={} freezeRunTime={}",
                v.timestamp,
                v.policy,
                v.min_distance,
                v.valid_time,
                // 冻结期是服务端唯一的硬性阻断（App 里开始按钮会变倒计时），
                // 之前只打在 run_full 的闸里，dry 阶段看不到 ⇒ 排查「能不能跑」时瞎着。
                // 三态：没下发要报「未知」，不能报「无」——#73 就是被这句骗的。
                match v.freeze_run_time {
                    None => "未下发（未知）".to_owned(),
                    Some(0) => "无".to_owned(),
                    Some(t) if t > crate::crypto::envelope::now_ms() => format!(
                        "{t}（剩余 {} 秒）",
                        (t - crate::crypto::envelope::now_ms()) / 1000
                    ),
                    Some(t) => format!("{t}（已结束）"),
                }
            ));
            v
        }
        Err(e) if !strict => {
            let fb = policy::fallback_policy();
            log(&format!("⚠ [policy] 拉取失败（{e}）"));
            log(&format!(
                "⚠ [policy] 改用兜底：policy={} minDistance={} validTime={}，\
照常提交看服务端是否接受",
                fb.policy, fb.min_distance, fb.valid_time
            ));
            fb
        }
        Err(e) => return Err(e),
    };
    Ok(pol)
}

/// ② 拉围栏并选锚点所在的圈；计分跑拿不到围栏就是硬失败（issue #8）。
pub(super) fn stage_fence(
    client: &Client,
    p: &RunParams,
    log: &mut Log,
) -> Result<Option<FencePick>, Error> {
    // 自由跑 / 户外跑：runMode=2 服务端本来就不下发围栏（geoFence=null），
    // 跳过拉取，直接走「无围栏」支路（轨迹绕锚点自由生成）。
    let fences = if p.free_run {
        log("[fence] 自由跑：跳过围栏拉取");
        Ok(Vec::new())
    } else {
        log("[fence] 拉取围栏…");
        fence::fetch_fences(client)
    };
    let pick = match fences {
        Ok(fs) if !fs.is_empty() => {
            match fence::select_by_anchor(&fs, (p.center_lat, p.center_lng), -1) {
                Ok(pk) => {
                    if pk.fallback {
                        log(&format!(
                            "⚠ [fence] 锚点不在任何围栏内，按最近「{}」兜底（{:.0}m）",
                            pk.selected.name, pk.distance_m
                        ));
                    } else {
                        log(&format!(
                            "√ [fence] 命中「{}」id={:?}，共 {} 个围栏",
                            pk.selected.name,
                            pk.selected.fence_id,
                            fs.len()
                        ));
                    }
                    Some(pk)
                }
                Err(e) => {
                    log(&format!("⚠ [fence] 选择失败，按自由跑继续: {e}"));
                    None
                }
            }
        }
        Ok(_) => {
            // 学校真没配围栏（null / 空数组 / [null]，见 fence::geo_fences_unconfigured）。
            // 计分跑没有官方边界可用，轨迹退回「按打卡点 + 校区中心」的几何规划
            // ——service 端判定项里本来就没有「围栏」这一条（#34 的结论），
            // 所以这不是失败，是一次要说清楚的降级（#76 南华、#77 另一校）。
            if p.run_mode == 1 {
                log(
                    "⚠ [fence] 该校未配置电子围栏（服务端返回空）：计分跑没有官方边界，\
按打卡点和校区中心生成轨迹。提交若被拒，把这条日志和 reasonList 贴回 issue #76",
                );
            } else {
                log("· [fence] 服务端未配置围栏，按自由跑继续");
            }
            None
        }
        Err(e) => {
            // 计分跑必须知道自己学校的围栏才谈得上「围栏内计分」。接口失败时
            // 静默按自由跑提交，结果是服务端按自由跑处理、用户白烧一次额度，
            // 还看不到哪一步降级了（issue #8）。这里只拦「拿不到」，学校确实
            // 没配围栏是 `Ok(空)`，仍按原行为继续。
            if p.run_mode == 1 {
                return Err(ErrorKind::client(format!(
                    "计分跑必须拿到官方围栏，但接口失败：{e}\n                     这不是重试能绕过的问题——先确认登录态和校区选择，再重新生成"
                )));
            }
            log(&format!("⚠ [fence] 接口失败，按自由跑继续: {e}"));
            None
        }
    };
    Ok(pick)
}

/// ③ 拉打卡点：接口空数组时退回围栏下发的必经点，失败则无点位继续。
pub(super) fn stage_points(
    client: &Client,
    p: &RunParams,
    pick: Option<&FencePick>,
    log: &mut Log,
) -> PointsContext {
    // 自由跑 / 户外跑：没有打卡点，跳过拉取（neko 的自由跑同样不拉点位）。
    match if p.free_run {
        log("[points] 自由跑：跳过打卡点拉取，轨迹将绕锚点自由生成");
        Ok(PointsContext::default())
    } else {
        log("[points] 拉取打卡点…");
        // 目标距离要传给点位接口：有的学校只在带真实距离时才下发点位。
        // 先按 distance/1 拉，空集才用目标距离重试（见 points::fetch_points_cached_at）。
        points::fetch_points_cached_at(
            client,
            p.center_lat,
            p.center_lng,
            pick.as_ref()
                .map(|k| k.selected.run_area_id.to_string())
                .as_deref(),
            Some(p.distance_m.round() as i64),
        )
    } {
        // 点位接口返回 200 但空数组：有的学校把必经点只放在围栏里，
        // 这时点位接口本来就是空的，不是「这个校区没有打卡点」。
        Ok(c) if c.points.is_empty() => {
            if let Some(k) = pick.as_ref().filter(|k| !k.selected.pass_points.is_empty()) {
                let (items, bd, gcj) = fence::pass_point_items(&k.selected.pass_points);
                log(&format!(
                    "√ [points] 点位接口为空，改用围栏「{}」下发的 {} 个必经点",
                    k.selected.name,
                    items.len()
                ));
                PointsContext {
                    points: items,
                    coords: bd,
                    gcj_coords: gcj,
                }
            } else {
                log("· [points] 点位接口为空，且所选围栏未下发必经点");
                c
            }
        }
        Ok(c) => {
            log(&format!(
                "√ [points] {} 个点位，分布跨度 {:.0}m",
                c.coords.len(),
                points::span_m(&c.coords)
            ));
            // 「按顺序通过所有点位」判定失败时，得知道服务端给的正式顺序
            if let Some(first) = c.points.first() {
                let keys: Vec<&String> = first
                    .as_object()
                    .map(|o| o.keys().collect())
                    .unwrap_or_default();
                log(&format!("[points] 原始字段: {keys:?}"));
                log(&format!("[points] 首点: {first}"));
                // 每个点位的 isFixed / 名字都要看：服务端的 type 3
                // 「至少通过2个普通点位」要求有 isFixed=0 的点可供通过
                for (i, raw) in c.points.iter().enumerate() {
                    let fixed = raw
                        .get("isFixed")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(-1);
                    let name = raw.get("pointName").and_then(|v| v.as_str()).unwrap_or("");
                    log(&format!("[points]  #{i} isFixed={fixed} {name}"));
                }
            }
            c
        }
        Err(e) => {
            log(&format!(
                "⚠ [points] 接口失败（可能限流），无打卡点继续: {e}"
            ));
            PointsContext::default()
        }
    }
}

/// ④ 规划：手绘 > 操场 > 围栏路线/自由规划，产出 `track` 与支路标记。
///
/// 这一段原来占 `dry_run` 500 行，分支判断（终点优先于操场、操场点位顺序闸、
/// 手绘不缩放）都留在这里；`dry_run` 只拿到结果，不再看过程。
pub(super) fn plan_stage(
    p: &RunParams,
    pt: &PointsContext,
    pick: Option<&FencePick>,
    start_ms: i64,
    log: &mut Log,
) -> Result<TrackStage, Error> {
    // 子阶段计时（手绘/操场），与 `dry_run` 的整段计时互不影响。
    let mut stage_t = std::time::Instant::now();
    let cps: Vec<Checkpoint> = pt
        .coords
        .iter()
        .enumerate()
        .map(|(i, &(lat, lng))| Checkpoint {
            lat,
            lng,
            // 顺带把 GCJ-02 带上：前端高德地图按这套坐标摆点位，
            // 长度可能和 coords 不一致，取不到就退回 BD-09
            glat: pt.gcj_coords.get(i).map_or(lat, |v| v.0),
            glon: pt.gcj_coords.get(i).map_or(lng, |v| v.1),
            name: format!("P{}", i + 1),
        })
        .collect();
    // 有围栏就在围栏内铺路：早先不管围栏形状，按中心点画固定半径的圆，
    // 围栏一大轨迹就有一半在外面，服务端判越界，整条记录作废（距离 0.00km）。
    let fence_ring: Vec<(f64, f64)> = pick
        .as_ref()
        .map(|k| {
            // 多个多边形取最大的那块，避免拼成跨越围栏的直线
            k.selected
                .polygons
                .iter()
                .max_by(|a, b| a.len().cmp(&b.len()))
                .cloned()
                .unwrap_or_default()
        })
        .unwrap_or_default();

    // 手绘轨迹优先。
    //
    // OSM 在该校区零建筑数据，「按序串点」只能靠弧线连点，必然从楼里穿过去。
    // 用户知道哪栋楼在哪，手画一条绕开的路线比任何算法都准，所以这里直接
    // 采用，连围栏内缩和打卡点吸附都不做——点位已经在用户画的线上了。
    // 记分跑优先尝试操场绕圈。`None` 表示打卡点外框不像操场（散在校园
    // 各处），自动回退到下面的路线规划——不是所有学校都绕操场跑。
    // 请求了操场却没成，必须让界面知道（`stadium_fallback`），否则用户以为
    // 自己跑的是标准跑道，实际走的是绕楼路线。
    //
    // 只有用户**明确选了操场**才试（`prefer_stadium`）。选「自动规划」时
    // 不走这条：打卡点围成长方形是常见布局（教学楼四角、宿舍区），几何判据
    // 会把它认成跑道，然后在不是操场的地方画椭圆。
    let mut stadium_fallback = false;
    let want_stadium = should_try_stadium(p.run_mode, p.prefer_stadium);
    let spatial_order = p.stadium_order == StadiumOrder::Spatial;
    if spatial_order && !want_stadium {
        return Err(ErrorKind::fence(
            "空间顺序模式仅支持校园跑的操场路线".into(),
        ));
    }
    // 指定了终点就别绕操场：操场是「按圈长铺满里程」的固定闭环，跑完自然回到
    // 起点，没有收在某个点的说法。硬要收尾只能从环上拉一条直线过去，那是跳变。
    // 所以这里的优先级是：**终点 > 操场**，并把原因写进日志。
    let oval: Option<Vec<(f64, f64)>> = if spatial_order && p.end.is_some() {
        return Err(ErrorKind::fence("空间顺序绕圈不能指定终点".into()));
    } else if want_stadium && p.end.is_some() {
        if let Some((elat, elng)) = p.end {
            log(&format!(
                "[track] 指定了终点（{elat:.6},{elng:.6}），跳过操场绕圈——操场是按圈长铺满的固定闭环，收不到终点"
            ));
        }
        None
    } else if want_stadium {
        let seed0 = if p.seed != 0 { p.seed } else { start_ms as u64 };
        // 顺序闸已经下沉到 try_stadium_track 的两个分支里（椭圆用 20m、
        // 样条环用 10m，半径不同），这里不再用统一半径复查一遍。
        let got = if spatial_order {
            // 空间环序也先试卫星椭圆：多数校园的打卡点数组序不是沿跑道环绕
            // 的，按点位序铺椭圆必然被判逆序、退回样条环；空间环序不依赖
            // 数组序，正好用得上识别出的跑道尺寸。识别不到再退回样条闭环。
            satellite_stadium_track(&cps, p.distance_m, p.sample_step_m, seed0, true, log).or_else(
                || {
                    stadium_spatial_track(
                        &cps,
                        &fence_ring,
                        p.distance_m,
                        p.sample_step_m,
                        seed0,
                        log,
                    )
                },
            )
        } else {
            // 优先用卫星影像量跑道外沿；识别不到、放不下打卡点或首次经过
            // 顺序与数组序不一致时，再按打卡点几何反推。
            satellite_stadium_track(&cps, p.distance_m, p.sample_step_m, seed0, false, log).or_else(
                || try_stadium_track(&cps, &fence_ring, p.distance_m, p.sample_step_m, seed0, log),
            )
        };
        if spatial_order && got.is_none() {
            return Err(ErrorKind::fence(
                "操场空间顺序路线生成失败；请查看流程日志".into(),
            ));
        }
        stadium_fallback = got.is_none();
        got
    } else {
        None
    };

    // 本次用于避让的障碍轮廓（楼体 + 水面 + 本地禁区）。
    //
    // 上报采样要拿它当**穿墙判据**：5m 采样时楼体两端至少有一个点落在里面，
    // `avoid_blockers` 的逐点推出能兜住；上报点变成 15m 一步之后，会出现
    // 「两端都在楼外、中间穿过楼」的弦，只能在这一层补点绕开。
    // 只有围栏支路会算这份（操场/手绘/无围栏都没有障碍数据）。
    let mut blockers_used: Vec<Vec<(f64, f64)>> = Vec::new();

    // 实际走了哪条支路。请求里的 `run_mode` 只是「想走操场」，能不能真绕成
    // 操场还要看打卡点像不像操场（`try_stadium_track` 会拒），所以界面必须
    // 显示**实际**结果，否则用户只知道「我选了操场」，不知道退回了路线规划。
    let mut track_mode: &'static str = "route";
    let track = if let Some(custom) = p.custom_path.as_ref().filter(|v| v.len() >= 2) {
        track_mode = "draw";
        log(&format!("[track] 采用手绘轨迹 {} 个控制点", custom.len()));
        // 不传 must：手绘的整条价值就是用户自己控制形状，把没画到的点位
        // 强行插进去只会在原地拉出几百米的跳变（GEO_JUMP），把线撕烂。
        // 漏了点位由前端实时提示，用户自己补笔画。
        let mut pts =
            crate::track::fence_route::resample_with_checkpoints(custom, p.sample_step_m, &[], 0.0);
        // 首尾离得近就接上，否则一圈画完终点回到起点会算成一次瞬移
        if pts.len() >= 2 {
            let (first, last) = (pts[0], pts[pts.len() - 1]);
            let gap = crate::track::geo::distance(first, last);
            if gap > 1.0 && gap < 120.0 {
                let steps = ((gap / p.sample_step_m).ceil() as usize).max(2);
                for k in 1..steps {
                    let t = k as f64 / steps as f64;
                    pts.push((
                        last.0 + (first.0 - last.0) * t,
                        last.1 + (first.1 - last.1) * t,
                    ));
                }
                log(&format!("[track] 首尾相距 {gap:.0}m，已自动接上"));
            }
        }
        // 手绘轨迹不缩放到目标里程。
        //
        // 缩放看着很省事，但它会破坏手绘唯一的优点。用户画的时候地图上
        // 摆着 5 个点位，他是照着点位划的，所以**原尺度下点位天然就在
        // 线上**。一旦按 目标/实际 等比放大（常到 2.5~3 倍），路径整体
        // 放大而点位坐标是固定的，这个性质当场失效：点位会飘出几十米，
        // 之后无论怎么吸附都是打补丁——
        //
        //   · 吸附后 position 乱序 → 服务端「按顺序通过」false
        //   · 按顺序吸附 + 阈值收紧 → 靠后的点位直接 CP_MISS
        //   · 阈值放大到 250m → 能命中，但单点被拽 83m，detect 判异常
        //   · 缩放后重采样 → 点距回到 3m 了，点位又飘出去了
        //
        // 而且围栏是 1020×883m，绕一圈本来就有 3km 以上，正常照着点位
        // 画一圈绝不会短于 1.5km 的下限。真画短了，如实报错让用户补笔，
        // 比偷偷拉伸成一条穿过建筑物的假线要好。
        let drawn = crate::track::geo::path_length(&pts);
        if drawn < p.distance_m * 0.75 {
            log(&format!(
                "[track] 手绘 {drawn:.0}m，明显短于目标 {:.0}m；不自动拉伸（拉伸会让点位脱离轨迹），\
请在地图上画得更长一些",
                p.distance_m
            ));
        }

        // 原尺度下点位就在线边，按顺序取最近点即可精确命中
        let mut search_from = 0usize;
        for c in &cps {
            let target = (c.lat, c.lng);
            let mut best = usize::MAX;
            let mut best_d = f64::MAX;
            for (i, q) in pts.iter().enumerate().skip(search_from) {
                let d = crate::track::geo::distance(*q, target);
                if d < best_d {
                    best_d = d;
                    best = i;
                }
            }
            // 原尺度下 40m 内就算画到了；超出的交给前端提示补笔画
            if best != usize::MAX && best_d < 40.0 {
                pts[best] = target;
                search_from = best + 1;
            }
        }
        let n = pts.len();
        let times = crate::track::planner::assign_times(n, start_ms, p.duration_sec);
        let actual = crate::track::geo::path_length(&pts);
        log(&format!(
            "[track] 手绘轨迹缩放后 {actual:.0}m（原 {drawn:.0}m），{n} 点"
        ));
        crate::track::PlanResult {
            points: pts
                .into_iter()
                .zip(times)
                .map(|((lat, lng), t)| crate::track::TrackPoint {
                    lat,
                    lon: lng,
                    time_ms: t,
                })
                .collect(),
            checkpoints: cps.clone(),
            actual_length_m: actual,
        }
    } else if let Some(pts) = oval {
        track_mode = if spatial_order {
            "stadium_spatial"
        } else {
            "stadium"
        };
        // 操场绕圈：打卡点在跑道上，椭圆天然穿过它们；时间戳先按均匀分配，
        // 后面 retime 会按速度模型重排，这里只需要一个合法初值。
        let n = pts.len();
        let times = crate::track::planner::assign_times(n, start_ms, p.duration_sec);
        let actual = crate::track::geo::path_length(&pts);
        log(&format!("[track] 操场轨迹 {actual:.0}m / {n} 点"));
        crate::track::PlanResult {
            points: pts
                .into_iter()
                .zip(times)
                .map(|((lat, lng), t)| crate::track::TrackPoint {
                    lat,
                    lon: lng,
                    time_ms: t,
                })
                .collect(),
            checkpoints: cps.clone(),
            actual_length_m: actual,
        }
    } else if fence_ring.len() >= 3 {
        // 终点在下面的收尾处接（第 1265 行附近），不在这里改分支——
        // 路网（OSM → 瓦片 → 几何三级）只接在这条路上，绕开它就没路网了。
        log(&format!(
            "[track] 围栏内规划 {}m，{} 个必经点…",
            p.distance_m,
            cps.len()
        ));
        use rand::SeedableRng;
        let mut rng =
            rand::rngs::StdRng::seed_from_u64(if p.seed != 0 { p.seed } else { start_ms as u64 });
        let _ = &mut rng;

        let must: Vec<(f64, f64)> = cps.iter().map(|c| (c.lat, c.lng)).collect();
        // 路网规划的必经点里要带上终点：否则路网跑完还在边界上，收尾只能从
        // 末端拉一条直线过去（实测 632m，既不在路上又容易被判跳变）。
        // 终点只进**路网**的 must，不进 `resample_with_checkpoints` 的吸附列表——
        // 它不是打卡点，不该被 15m 阈值拽动。
        let mut route_must = must.clone();
        if let Some(e) = p.end {
            route_must.push(e);
        }
        // 路线优先级：
        //   ① 沿围栏边界内缩跑——围墙边界一定是能走的路，绝不会落在湖面
        //      或楼里；形状也像人绕着校园跑。
        //   ② 几何蛇形填充——边界周长不够或内缩失败时的兜底。
        //
        // 之前只有 ②，纯几何不看地形，轨迹直接从水面划过去。
        // 服务端判「按顺序通过所有点位」用的是点位数组顺序，那个顺序不是
        // 地理上的环形顺序（实测是锯齿）。所以骨架必须按数组顺序穿点，
        // 绕圈再漂亮也没用——顺序错一条记录就废。
        let seed = if p.seed != 0 { p.seed } else { start_ms as u64 };

        // 优先走真实道路。OSM 在部分校区完全没有数据（实测某校整个 bbox
        // 只有 1 个 landuse 标签），所以这是「能走就走」，失败静默降级到
        // 几何规划——不能因为查不到路网就不跑了。
        // 障碍轮廓：建筑 + 水体。路线生成完后再避让，不能让轨迹从楼里穿过。
        // 数据源是 Overpass（30 天缓存），拉不到就跳过，不阻断跑单。
        // 纯几何模式（`prefer_roads=false`）：网络连不上 OSM / 瓦片时，
        // 这一步要白等三次超时才拿不到任何东西。用户明确不要路网，就只读
        // 本地标注禁区，形状与「Overpass 失败后」完全一致。
        let blockers: Vec<Vec<(f64, f64)>> = if p.prefer_roads {
            let bbox = crate::track::roadnet::bbox_of(&fence_ring, 60.0);
            log("[block] 查 OSM 建筑/水体轮廓…");
            let mut v: Vec<Vec<(f64, f64)>> = Vec::new();
            // **三套坐标系必须归一到 BD-09 才能放进同一个几何判断。**
            // 这里原来是直接 `v.extend(...)`，把三种坐标混在一个平面上：
            //   OSM 建筑/水体   ← Overpass，WGS84（原始，无转换）
            //   本地手绘禁区    ← 前端 Leaflet × 高德瓦片，GCJ-02
            //   轨迹点/围栏环   ← fence.rs 已转成 BD-09
            // 华南一带 GCJ-02 → BD-09 要偏 900 米以上（实测河源 950 m），
            // 于是避让一直在执行，只是绕的是几百米外另一块地——看起来就是
            // 「禁区完全没用，挪走也不变」。
            let to_bd =
                |poly: &Vec<(f64, f64)>, f: fn(f64, f64) -> (f64, f64)| -> Vec<(f64, f64)> {
                    poly.iter().map(|&(la, ln)| f(la, ln)).collect()
                };
            match crate::track::roadnet::fetch_buildings(bbox) {
                Ok(b) if !b.is_empty() => {
                    log(&format!("[block] 建筑轮廓 {} 栋", b.len()));
                    v.extend(b.iter().map(|p| to_bd(p, crate::api::coord::wgs84_to_bd09)));
                }
                Ok(_) => log("[block] 这一带没有建筑数据"),
                Err(e) => log(&format!("[block] 建筑轮廓没拿到（{e}），本次不避让")),
            }
            if let Ok(w) = crate::track::roadnet::fetch_water(bbox)
                && !w.is_empty()
            {
                log(&format!("[block] 水域 {} 片", w.len()));
                v.extend(w.iter().map(|p| to_bd(p, crate::api::coord::wgs84_to_bd09)));
            }
            // 本地手绘禁区。OSM 在国内校园基本是空白（实测某校区整个 bbox
            // 只有 15 个 way、76 个 node，一栋楼都没有），Overpass 拿不到轮廓
            // 时只能靠人自己在地图上圈。这份标注全账号共享，长期有效。
            // 前端底图是高德瓦片，存下来的多边形是 GCJ-02，读取时转 BD-09。
            let local = crate::track::roadnet::load_local_blockers();
            if !local.is_empty() {
                log(&format!("[block] 本地标注禁区 {} 块", local.len()));
                v.extend(
                    local
                        .iter()
                        .map(|p| to_bd(p, crate::api::coord::gcj02_to_bd09)),
                );
            }
            v
        } else {
            log("[block] 纯几何模式：跳过 OSM 建筑/水体查询");
            let local = crate::track::roadnet::load_local_blockers();
            let v: Vec<Vec<(f64, f64)>> = local
                .iter()
                .map(|poly| {
                    poly.iter()
                        .map(|&(la, ln)| crate::api::coord::gcj02_to_bd09(la, ln))
                        .collect()
                })
                .collect();
            if !v.is_empty() {
                log(&format!("[block] 本地标注禁区 {} 块", v.len()));
            }
            v
        };

        log(&format!(
            "[耗时] 建筑/水体 {:.1}s",
            stage_t.elapsed().as_secs_f64()
        ));
        stage_t = std::time::Instant::now();

        // 路网来源两级：OSM 优先（有真实道路等级和拓扑），拿不到再试高德
        // 瓦片。两级都失败才退回几何规划。
        let on_roads = if p.prefer_roads {
            match try_route_on_roads(&fence_ring, &route_must, p.distance_m, seed, &mut *log) {
                Some(r) => Some(r),
                None => try_route_on_tiles(
                    &fence_ring,
                    &route_must,
                    p.distance_m,
                    seed,
                    &mut *log,
                    p.end.is_some(),
                ),
            }
        } else {
            None
        };
        log(&format!(
            "[耗时] 拉路网 {:.1}s",
            stage_t.elapsed().as_secs_f64()
        ));

        let route = if let Some(r) = on_roads {
            r
        } else if must.len() >= 2 {
            match crate::track::fence_route::route_through_in_order(
                &fence_ring,
                p.distance_m,
                &route_must,
                seed,
            ) {
                Ok(r) => {
                    log(&format!(
                        "[track] 按打卡点顺序串 {} 段，{:.0}m",
                        r.lines, r.length_m
                    ));
                    r
                }
                Err(e) => {
                    log(&format!("[track] 按序串点失败（{e}），退回沿边界绕圈"));
                    log_fence_capacity(&fence_ring, p.distance_m, 25.0, log);
                    crate::track::fence_route::route_along_fence(
                        &fence_ring,
                        p.distance_m,
                        25.0,
                        &must,
                    )?
                }
            }
        } else {
            log("[track] 没有打卡点，沿围栏内缩 25m 跑");
            log_fence_capacity(&fence_ring, p.distance_m, 25.0, log);
            crate::track::fence_route::route_along_fence(&fence_ring, p.distance_m, 25.0, &must)?
        };
        // 沿边界是贴着围墙的稀疏折线，拐角磨圆 + 轻微摆动，别像尺子画的。
        //
        // 但沿路网生成的路径本身就是密集点（瓦片图游走平均 1.2m 一个点），
        // 再跑圆角会把每个点都当成拐角，点数爆炸、长度翻倍（实测 2000m
        // 被拉成 4098m）。按平均间距判断：够密就说明本来就贴着真实道路，
        // 什么都不用做。
        let avg_step = if route.points.is_empty() {
            f64::MAX
        } else {
            route.length_m / route.points.len() as f64
        };
        let dense = avg_step < 10.0;
        let rounded = if dense {
            route.points.clone()
        } else {
            crate::track::fence_route::round_corners(&route.points, 20.0, 6)
        };
        let wandered = if dense {
            // 沿路的骨架是直线段，光跳过圆角会显得又硬又直。磨圆 + 微摆动，
            // 幅度压在路宽以内。
            crate::track::tileroad::soften(
                &rounded,
                2,
                2.6,
                if p.seed != 0 { p.seed } else { start_ms as u64 },
            )
        } else {
            crate::track::fence_route::add_wander(
                &rounded,
                6.0,
                120.0,
                if p.seed != 0 { p.seed } else { start_ms as u64 },
            )
        };
        // 建筑避让放在摆动之后：add_wander 会把点横推 ±6m，先避让再摆动
        // 等于白做。这里逐点推出楼体 + 逐段插贴边绕行，外扩 3m 当作墙根。
        blockers_used = blockers.clone();
        let wandered = if blockers.is_empty() {
            wandered
        } else {
            let before = wandered.len();
            let avoided = crate::track::fence_route::avoid_blockers(&wandered, &blockers, 3.0);
            let pushed = avoided.len().saturating_sub(before);
            if pushed > 0 {
                log(&format!("[block] 绕开建筑/水面，多插 {pushed} 个点"));
            }
            avoided
        };
        // 打卡点回钉会撤销上面的避让：`pin_checkpoints` 是无条件
        // `insert(best_i+1, m)`，不管路径有没有刚绕过楼。所以只要有一块
        // 禁区盖住了打卡点，绕行必然被钉回去——实测「避让后 0 点在楼里，
        // 钉完 6 点在楼里」。这不是能两边都满足的事：打卡点必须经过，
        // 禁区不该穿。与其静默失效，不如把话说清楚。
        if !blockers.is_empty() && !must.is_empty() {
            for (i, &m) in must.iter().enumerate() {
                for poly in &blockers {
                    if crate::track::fence_route::contains(poly, m.0, m.1) {
                        log(&format!(
                            "! [block] 第 {} 个打卡点落在某块禁区内部——这个点必须经过，\
                             那块禁区的避让对它无效（把禁区缩小或挪开才能绕）",
                            i + 1
                        ));
                        break;
                    }
                }
            }
        }
        // 服务端点位按数组次序回钉（`_in_order`）：
        //
        // 无序遍历是「每个点各自找全程最近的那一段」，于是去 #2 的路上擦过
        // #4 时把 #4 钉在前面，首过次序变成 1→4→3→2，服务端「按顺序通过
        // 所有点位」直接判失败（实测 5 个点位就是这样）。按序回钉保证后面
        // 的点只可能钉在前一个点之后；钉不上的（距离过远）当场报出来。
        let (mut sampled, pin_dists) =
            crate::track::fence_route::resample_with_checkpoints_in_order(
                &wandered,
                p.sample_step_m,
                &must,
                15.0,
            );
        for (i, d) in pin_dists.iter().enumerate() {
            if *d > 30.0 {
                let name = cps.get(i).map_or("", |c| c.name.as_str());
                log(&format!(
                    "! [points] 点位 #{} {} 按次序钉不进路线，只能钉在 {d:.0}m 外（会拉一段直线）",
                    i + 1,
                    name
                ));
            }
        }
        // 指定终点：把末点钉在终点上。
        //
        // 围栏路线是「沿边界/路网跑满里程」，末端自然落在路上，不一定是用户
        // 选的终点。这里直接替换末点，等于最后一段从路网末端走到终点。
        // 距离远会打日志——那段是直线，太长会被服务端的「相邻点跳变」挑。
        if let Some(e) = p.end
            && let Some(last) = sampled.last().copied()
        {
            let gap = crate::track::geo::distance(last, e);
            if let Some(slot) = sampled.last_mut() {
                *slot = e;
            }
            log(&format!(
                "[track] 终点：末段从路网末端接过 {gap:.0}m（>200m 那段是直线，可能被判跳变）"
            ));
        }
        // 时间戳先占位：⑤ 的 retime 会按速度剖面重算并整体覆盖，
        // 这里算一遍是白算（原来 assign_times 的结果直接被丢弃，
        // 还让人误以为时间来自两处）。占位填 start_ms 即可。
        let pts: Vec<TrackPoint> = sampled
            .iter()
            .map(|&(lat, lng)| TrackPoint {
                lat,
                lon: lng,
                time_ms: start_ms,
            })
            .collect();
        let actual = crate::track::geo::path_length(&sampled);
        PlanResult {
            points: pts,
            checkpoints: cps.clone(),
            actual_length_m: actual,
        }
    } else {
        log(&format!(
            "[track] 规划 {}m，{} 个必经点…",
            p.distance_m,
            cps.len()
        ));
        let req = PlanRequest {
            center_lat: p.center_lat,
            center_lng: p.center_lng,
            checkpoints: cps.clone(),
            total_distance_m: p.distance_m,
            total_sec: p.duration_sec,
            start_ms,
            sport_type: p.sport_type,
            sample_step_m: p.sample_step_m,
            end: p.end,
        };
        use rand::SeedableRng;
        let mut rng =
            rand::rngs::StdRng::seed_from_u64(if p.seed != 0 { p.seed } else { start_ms as u64 });
        let _ = &mut rng;
        plan(&req, &mut rng)?
    };
    // 指定了终点就核对一下末点：planner 里已经钉住了，但 flow 后面还有
    // 避让/采样/吸附几道处理，任何一道都可能把末点挪开。这里的日志是给
    // 「App 里没跑到终点」这类反馈用的第一手证据。
    if let Some((elat, elng)) = p.end
        && let Some(last) = track.points.last()
    {
        let d = crate::track::geo::distance((last.lat, last.lon), (elat, elng));
        log(&format!(
            "[track] 终点核对：末点 ({:.6},{:.6}) 与设定终点 ({elat:.6},{elng:.6}) 相距 {d:.1}m",
            last.lat, last.lon
        ));
        if d > 30.0 {
            log(
                "! [track] 末点没落在设定终点上：后续避让/吸附把它挪开了，检查 blockers 是否盖住终点",
            );
        }
    }

    log(&format!(
        "√ [track] {} 点，实测 {:.1}m（目标 {:.0}m，偏差 {:.2}%）",
        track.points.len(),
        track.actual_length_m,
        p.distance_m,
        (track.actual_length_m - p.distance_m).abs() / p.distance_m * 100.0
    ));
    Ok(TrackStage {
        cps,
        blockers_used,
        track,
        track_mode,
        stadium_fallback,
    })
}

/// [`plan_stage`] 的产出：后续 ⑤ 采样、⑥ 仿真、⑦ 自检都要用。
pub(super) struct TrackStage {
    /// 打卡点（含 GCJ-02 坐标与 `P{i}` 名字）。
    pub(super) cps: Vec<Checkpoint>,
    /// 本次避让用的障碍轮廓；只有围栏支路会填。
    pub(super) blockers_used: Vec<Vec<(f64, f64)>>,
    /// 规划出来的几何。
    pub(super) track: crate::track::PlanResult,
    /// `"draw"` / `"stadium"` / `"route"`。
    pub(super) track_mode: &'static str,
    /// 请求了操场但回退到路线规划。
    pub(super) stadium_fallback: bool,
}
