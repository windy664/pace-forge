#![allow(
    clippy::cast_precision_loss,
    reason = "整数转浮点用于里程、配速、时长与海拔计算，值域远小于 2^53"
)]
#![allow(
    clippy::cast_possible_truncation,
    reason = "小时、分钟与海拔取整后的值域远小于 i64/u32 边界"
)]
#![allow(clippy::cast_sign_loss, reason = "时间取模后均为非负数再转 u32")]
#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是路由处理器接口约定"
)]
#![allow(
    clippy::too_many_lines,
    reason = "全维度智能配参求解器一次性联立规则、生物力学、历史防雷同、海拔与时段，拆散反而割裂上下文"
)]

//! 全维度智能配参接口：`GET /api/recommend`。
//!
//! 联立六组真实约束，一键给出「零致命、零警告、防体检雷同」的整套表单配置：
//! 1. **学校策略硬约束**：`minDistance`、`daily_cap_m`、`minRunTime`、`pace_range`、`step_range`；
//! 2. **起步窗口 + 采样弦长折损**：计入 15.5% 起步压缩与 ~10% 采样折损，留足双侧配速余量；
//! 3. **生物力学零警告包络**：推算步幅严格 ≤ `1.02 m`（低于 `1.03 m` 告警线），清空固定步数避免 `GAIT_MISMATCH`；
//! 4. **历史记录防审计雷同**：参考近期记录的里程/配速变异系数与起跑整点集中度，自动错峰与微调防 `AUDIT_*`；
//! 5. **真实海拔区间**：优先提取历史记录实测海拔，否则按经纬度地理高程分区推算，告别写死 150m；
//! 6. **安全起跑时刻 / 锚点 / 跑道道次 / 路网开关**：深夜自动切回白天安全时段、反填坐标自动纠正、缺锚点自动从围栏或历史记录补全。

use crate::api::policy::PolicyInfo;
use crate::api::{audit, coord, crosscheck, fence, gmttime, policy, records};
use crate::error::Error;
use crate::track::biomech::gait;
use crate::track::{REAL_DEVICE_STARTUP_DIST_RATIO, startup_sec};
use crate::web::http::{json_ok, query_param};
use crate::web::state::{Shared, lock_state};
use serde_json::{Value, json};

/// 主体配速 / 平均配速的换算系数。
///
/// 主干第五代引擎的起步窗口是**固定 40 秒**（`startup_sec`，短记录按总时长
/// 1/10 封顶）加 1.1% 的里程预算，不再按 15.5% 比例外推。所以系数随时长变化：
/// `(1 - 起步秒/总秒) / (1 - 0.011)`。12 分钟的跑步约 0.955，41 分钟约 0.993。
fn body_pace_factor(total_sec: i64) -> f64 {
    let total = total_sec.max(1) as f64;
    let startup = startup_sec(total_sec).max(0) as f64;
    ((1.0 - startup / total) / (1.0 - REAL_DEVICE_STARTUP_DIST_RATIO)).clamp(0.5, 1.0)
}

/// 5 秒等时间采样 + 起步压缩 + 弯道弦长折损的实测里程保留比例（规划阶段已含 +3.5%~4% 余量）。
const CHORD_RETENTION: f64 = 0.98;

/// 轨迹实测长度相对目标距离的典型上浮系数（规划余量 + 绕行摆动约 +5%），
/// 用于在步幅上界侧留足安全余量，防止实测略长把步幅推过 1.03m 触发 `STRIDE_OUT`。
const OVERSHOOT_FACTOR: f64 = 1.05;

/// 前端自然浮动上界（km）：`+0.04 ~ +0.22 km`。
const NATURAL_JITTER_MAX_KM: f64 = 0.22;

/// 生物力学步幅零警告上界（m）：低于 `preflight` 的 `1.03 m`，为疲劳与 OU 步频波动留足余量。
const MAX_CLEAN_STRIDE_M: f64 = 1.012;

/// 生物力学步幅零警告下界（m）：高于 `preflight` 的 `0.40 m`。
const MIN_CLEAN_STRIDE_M: f64 = 0.48;

/// 跑步区理想慢跑名义锚点（分/km ≈ 7'42"/km；实测 0.98×~1.05× 下步幅均稳在 0.98~1.02 m，
/// 主体配速约 6'35"/km，在直道、路网与绕圈几何下均零 `STRIDE_OUT` / `PACE_OUT_BODY` 警告）。
const IDEAL_RUN_PACE: f64 = 7.70;

/// 慢走跑区理想锚点（当学校仅允许 >8.5 分/km 慢配速时使用）。
const IDEAL_SLOW_PACE: f64 = 8.95;

/// 默认配速策略（服务端未下发时使用）。
const DEFAULT_PACE_RANGE: (f64, f64) = (3.0, 10.0);

/// 默认步频策略（与 `preflight` / `policy` 口径一致）。
const DEFAULT_STEP_RANGE: (i64, i64) = (60, 250);

/// 历史记录体检摘要（供智能配参防雷同与错峰使用）。
#[derive(Debug, Clone, Default)]
pub(crate) struct HistoryContext {
    /// 近期有效参与统计的记录条数。
    pub count: usize,
    /// 近期平均里程（km）。
    pub dist_mean_km: f64,
    /// 近期里程变异系数。
    pub dist_cv: f64,
    /// 近期配速变异系数。
    pub pace_cv: f64,
    /// 最集中的起跑整点（0..23）。
    pub top_hour: u32,
    /// 最集中整点占比（0..1）。
    pub hour_share: f64,
    /// 当前连续打卡天数。
    pub streak_cur: usize,
    /// 从最近记录中提取的实测海拔区间 `(min, max)`（米）。
    pub history_alt: Option<(i64, i64)>,
    /// 从最近记录 `reasonList` 读取的顺序约束：`Some(true)` 含 `type=9` 按序通过点位，
    /// `Some(false)` 明确不含 `type=9`（可安全使用空间环序消除自交），`None` 未知。
    pub requires_point_order: Option<bool>,
}

/// 智能起跑时刻建议。
#[derive(Debug, Clone)]
pub(crate) struct StartTimeAdvice {
    /// 前端 `whenMode`：`now` / `at`。
    pub when_mode: &'static str,
    /// 当 `when_mode == "at"` 时的 `HH:MM`。
    pub at_time: String,
    /// 当 `when_mode == "at"` 时的前推天数（0=今天，1=昨天）。
    pub days_ago: i64,
    /// 供 `ago` 模式备用的前推分钟数。
    pub ago_min: i64,
    /// 简短中文原因。
    pub note: String,
}

/// 全维度智能配参求解结果。
#[derive(Debug, Clone)]
pub(crate) struct Recommendation {
    /// 最终建议填入的基准距离（km）。
    pub distance_km: f64,
    /// 学校规则下推荐的最小安全基准距离（km）。
    pub min_safe_distance_km: f64,
    /// 建议配速下界（较快端，分/km）。
    pub pace_min: f64,
    /// 建议配速上界（较慢端，分/km）。
    pub pace_max: f64,
    /// 按平均配速自动推算的参考时长（分钟）。
    pub duration_min: f64,
    /// 建议海拔区间 `(最低, 最高)`（米）。
    pub alt_min: i64,
    /// 建议海拔上限（米）。
    pub alt_max: i64,
    /// 海拔推算来源（`history` / `geo` / `default`）。
    pub alt_source: &'static str,
    /// 建议起跑时刻策略。
    pub start_time: StartTimeAdvice,
    /// 建议操场道次（1~4 轮换，降低轨迹重合）。
    pub lane: i64,
    /// 建议开启真实路网拟合（对应前端 `noRoads = false`）。
    pub prefer_roads: bool,
    /// 是否提示用户可偶尔点击「一键反向跑」。
    pub suggest_reverse: bool,
    /// 使用的学校规则最快允许配速（分/km）。
    pub policy_pace_fast: f64,
    /// 使用的学校规则最慢允许配速（分/km）。
    pub policy_pace_slow: f64,
    /// 使用的学校规则步频区间（步/分）。
    pub policy_step_range: (i64, i64),
    /// 预计平均配速（秒/km）。
    pub expected_avg_pace_sec: i64,
    /// 预计主体配速（秒/km）。
    pub expected_body_pace_sec: i64,
    /// 预计典型步频（步/分）。
    pub expected_cadence: f64,
    /// 预计步幅（米）。
    pub expected_stride_m: f64,
    /// 预计起步窗口秒数。
    pub expected_startup_sec: i64,
    /// 是否需要放宽步幅偏好（仅在学校配速上限极快、无法兼顾 ≤1.03m 时为 true）。
    pub stride_relaxed: bool,
    /// 给用户看的中文配参说明。
    pub reasons: Vec<String>,
}

fn round_tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn ceil_tenth(v: f64) -> f64 {
    (v * 10.0 - 1e-9).ceil() / 10.0
}

fn floor_tenth(v: f64) -> f64 {
    (v * 10.0 + 1e-9).floor() / 10.0
}

fn fmt_pace(min_per_km: f64) -> String {
    let total = crate::number::round_to_i64(min_per_km * 60.0).unwrap_or(0);
    format!("{}′{:02}″", total / 60, total % 60)
}

fn is_biomech_clean(nominal_pace: f64, step_lo: i64, step_hi: i64) -> bool {
    let check_pace = |p: f64, fatigue: f64, stride_cap: f64| -> bool {
        let v = 1000.0 / (p * 60.0);
        let g = gait(v, fatigue);
        let stride_ok = (MIN_CLEAN_STRIDE_M..=stride_cap).contains(&g.stride);
        let cad_lo = (step_lo as f64 + 12.0).min(step_hi as f64);
        let cad_hi = (step_hi as f64 - 12.0).max(step_lo as f64);
        stride_ok && g.cadence >= cad_lo && g.cadence <= cad_hi
    };
    // 同时守住实测略短（0.98×）与实测略长（1.05× + 疲劳衰减）两端，避免 STRIDE_OUT
    let slow_pace = nominal_pace / CHORD_RETENTION;
    let fast_pace = nominal_pace / OVERSHOOT_FACTOR;
    check_pace(slow_pace, 0.0, MAX_CLEAN_STRIDE_M)
        && check_pace(nominal_pace, 0.15, MAX_CLEAN_STRIDE_M)
        && check_pace(fast_pace, 0.20, 1.022)
}

/// 将有序采样点按相邻间隔 `<= 0.11` 切分成连续区间，并返回距离目标锚点最近的那个区间。
fn pick_best_band(candidates: &[f64]) -> Option<(f64, f64, f64)> {
    if candidates.is_empty() {
        return None;
    }
    let mut bands: Vec<(f64, f64)> = Vec::new();
    let mut start = candidates[0];
    let mut prev = candidates[0];
    for &p in candidates.iter().skip(1) {
        if p - prev > 0.11 {
            bands.push((start, prev));
            start = p;
        }
        prev = p;
    }
    bands.push((start, prev));

    let mut best: Option<(f64, f64, f64, f64)> = None;
    for (lo, hi) in bands {
        let is_slow_band = lo >= 8.35;
        let anchor = if is_slow_band {
            IDEAL_SLOW_PACE
        } else {
            IDEAL_RUN_PACE
        };
        let clamped = anchor.clamp(lo, hi);
        let penalty = (clamped - anchor).abs() + if is_slow_band { 1.5 } else { 0.0 };
        let replace = match best {
            None => true,
            Some((_, _, _, best_pen)) => penalty < best_pen,
        };
        if replace {
            best = Some((lo, hi, clamped, penalty));
        }
    }
    best.map(|(lo, hi, center, _)| (lo, hi, center))
}

/// 按中国常见地理地形分区推算合理的校园海拔区间 `(min_m, max_m)`。
#[must_use]
pub(crate) fn estimate_altitude_from_geo(lat: f64, lng: f64) -> (i64, i64) {
    // 青藏高原
    if (27.0..=38.5).contains(&lat) && (78.0..=101.5).contains(&lng) && (lng < 99.5 || lat > 31.5) {
        return (3615, 3645);
    }
    // 云贵高原
    if (22.0..=28.5).contains(&lat) && (98.0..=108.0).contains(&lng) {
        return if lng > 105.0 {
            (1075, 1105)
        } else {
            (1855, 1885)
        };
    }
    // 四川盆地（成都 / 重庆）
    if (28.5..=32.5).contains(&lat) && (102.5..=107.8).contains(&lng) {
        return (485, 510);
    }
    // 西北 / 新疆
    if (36.0..=49.5).contains(&lat) && (73.0..=96.5).contains(&lng) {
        return (820, 848);
    }
    // 黄土高原 / 关中 / 晋陕甘
    if (33.5..=41.5).contains(&lat) && (103.0..=113.5).contains(&lng) {
        return if lng < 107.0 {
            (1485, 1515)
        } else {
            (405, 430)
        };
    }
    // 东北平原
    if lat >= 41.5 && lng >= 119.0 {
        return (138, 156);
    }
    // 华南沿海 / 珠三角
    if lat < 24.5 && lng >= 108.5 {
        return (18, 34);
    }
    // 华东 / 黄淮 / 长三角平原（含徐州、南京、上海、合肥、济南等）
    if (27.5..=37.0).contains(&lat) && lng >= 114.0 {
        return (32, 48);
    }
    // 华北平原（京津冀鲁北）
    if (37.0..=41.5).contains(&lat) && lng >= 114.0 {
        return (42, 58);
    }
    // 华中（武汉 / 长沙 / 郑州 / 南昌）
    if (24.5..=36.5).contains(&lat) && (108.0..=114.0).contains(&lng) {
        return (65, 83);
    }
    (45, 62)
}

/// 推算防深夜红线 + 防单整点集中的起跑时刻策略。
#[must_use]
pub(crate) fn solve_start_time(
    now_ms: i64,
    tz_offset_sec: i64,
    history: &HistoryContext,
) -> StartTimeAdvice {
    let local_sec = (now_ms / 1000) + tz_offset_sec;
    let sec_in_day = local_sec.rem_euclid(86_400);
    let cur_hour = (sec_in_day / 3600) as u32;
    let cur_min = ((sec_in_day % 3600) / 60) as u32;
    // 选自然非整点分钟（07..=53），避免 :00/:30 机器感
    let varied_min = ((local_sec.unsigned_abs() / 60) % 47 + 7) as u32;

    let in_safe_window = (cur_hour > 6 || (cur_hour == 6 && cur_min >= 30))
        && (cur_hour < 21 || (cur_hour == 21 && cur_min <= 20));
    let concentrated = history.count >= 4 && history.hour_share >= 0.55;

    if !in_safe_window {
        // 深夜或清晨时段外：自动切到最近一个安全白天时段（严格早于当前时刻，防 TIME_FUTURE）
        let days_ago = i64::from(cur_hour < 7);
        let candidates: &[u32] = &[17, 19, 8, 16, 10, 20, 7];
        let picked_hour = candidates
            .iter()
            .copied()
            .find(|&h| !concentrated || h != history.top_hour)
            .unwrap_or(17);
        let at_time = format!("{picked_hour:02}:{varied_min:02}");
        let day_label = if days_ago == 0 { "今天" } else { "昨天" };
        return StartTimeAdvice {
            when_mode: "at",
            at_time: at_time.clone(),
            days_ago,
            ago_min: 60,
            note: format!(
                "当前 {cur_hour:02}:{cur_min:02} 处于学校非跑步时段或深夜敏感窗口，已自动切换至{day_label} {at_time}（避开深夜与时段外风险）"
            ),
        };
    }

    if concentrated && cur_hour == history.top_hour {
        // 当前就在历史高频整点上：优先找今天更早的安全整点，避免落到未来时间
        let earlier = [17u32, 16, 10, 8, 7, 19]
            .into_iter()
            .find(|&h| h >= 7 && h < cur_hour && h != history.top_hour);
        if let Some(h) = earlier {
            let at_time = format!("{h:02}:{varied_min:02}");
            return StartTimeAdvice {
                when_mode: "at",
                at_time: at_time.clone(),
                days_ago: 0,
                ago_min: 60,
                note: format!(
                    "近期 {:.0}% 的记录集中在 {:02} 点，已自动错峰至今天 {at_time}（避免 AUDIT_HOUR）",
                    history.hour_share * 100.0,
                    history.top_hour
                ),
            };
        }
    }

    StartTimeAdvice {
        when_mode: "now",
        at_time: format!("{cur_hour:02}:{cur_min:02}"),
        days_ago: 0,
        ago_min: 60,
        note: format!("当前 {cur_hour:02}:{cur_min:02} 处于安全白天窗口，可直接「现在开始」"),
    }
}

/// 单条历史记录详情中提取出的 `(海拔区间, 锚点坐标)`。
type DetailAltAndAnchor = (Option<(i64, i64)>, Option<(f64, f64)>);

/// 从单条历史记录详情中提取有效海拔区间 `(min, max)` 与首点 GCJ-02 坐标。
fn extract_detail_alt_and_anchor(detail: &Value) -> DetailAltAndAnchor {
    let raw_points = detail
        .get("allLocJson")
        .or_else(|| detail.get("points"))
        .or_else(|| detail.get("track"));
    let parsed_owned: Option<Value> = match raw_points {
        Some(Value::String(s)) => serde_json::from_str(s).ok(),
        _ => None,
    };
    let arr = match raw_points {
        Some(Value::Array(a)) => Some(a.as_slice()),
        _ => parsed_owned
            .as_ref()
            .and_then(Value::as_array)
            .map(Vec::as_slice),
    };
    let Some(items) = arr else {
        return (None, None);
    };

    let mut alts: Vec<f64> = Vec::new();
    let mut first_gcj: Option<(f64, f64)> = None;
    for item in items {
        if first_gcj.is_none() {
            let glat = item
                .get("gLat")
                .or_else(|| item.get("glat"))
                .and_then(Value::as_f64);
            let glng = item
                .get("gLng")
                .or_else(|| item.get("glon"))
                .or_else(|| item.get("glng"))
                .and_then(Value::as_f64);
            if let (Some(a), Some(o)) = (glat, glng)
                && (-90.0..=90.0).contains(&a)
                && (-180.0..=180.0).contains(&o)
                && (a.abs() > 1.0 && o.abs() > 1.0)
            {
                first_gcj = Some((a, o));
            } else {
                let lat = item
                    .get("lat")
                    .or_else(|| item.get("latitude"))
                    .and_then(Value::as_f64);
                let lon = item
                    .get("lon")
                    .or_else(|| item.get("lng"))
                    .or_else(|| item.get("longitude"))
                    .and_then(Value::as_f64);
                if let (Some(a), Some(o)) = (lat, lon)
                    && (-90.0..=90.0).contains(&a)
                    && (-180.0..=180.0).contains(&o)
                    && (a.abs() > 1.0 && o.abs() > 1.0)
                {
                    first_gcj = Some(coord::bd09_to_gcj02(a, o));
                }
            }
        }
        let alt = item
            .get("bdA")
            .or_else(|| item.get("altitude"))
            .or_else(|| item.get("alt"))
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
            });
        if let Some(a) = alt
            && a.is_finite()
            && a > -50.0
            && a < 5500.0
            && a.abs() > 0.5
        {
            alts.push(a);
        }
    }

    let alt_range = if alts.len() >= 5 {
        alts.sort_by(f64::total_cmp);
        let p10 = alts[alts.len() / 10];
        let p90 = alts[(alts.len() * 9) / 10];
        let mut lo = crate::number::round_to_i64(p10 - 2.0).unwrap_or(40);
        let mut hi = crate::number::round_to_i64(p90 + 2.0).unwrap_or(56);
        if hi - lo < 8 {
            let mid = i64::midpoint(lo, hi);
            lo = mid - 5;
            hi = mid + 5;
        } else if hi - lo > 30 {
            let mid = i64::midpoint(lo, hi);
            lo = mid - 12;
            hi = mid + 12;
        }
        Some((lo, hi))
    } else {
        None
    };

    (alt_range, first_gcj)
}

/// 从单条历史记录详情的 `reasonList` 中识别学校是否要求按点位数组顺序通过（`type=9`）。
///
/// 返回 `Some(true)` 表示规则包含 `type=9` / 「按顺序」约束，必须保持数组顺序；
/// 返回 `Some(false)` 表示存在明确规则项且不含 `type=9`（例如仅要求 `type=2` 必经点 + `type=3` 普通点），
/// 此时改用 `stadium_spatial` 空间环序既满足打卡点要求又能彻底消除锯齿穿场自交。
fn extract_order_requirement(detail: &Value) -> Option<bool> {
    let list = detail
        .get("reasonList")
        .or_else(|| detail.get("data").and_then(|d| d.get("reasonList")))
        .and_then(Value::as_array)?;
    if list.is_empty() {
        return None;
    }
    let has_order_rule = list.iter().any(|item| {
        let is_type9 = item.get("type").and_then(Value::as_i64) == Some(9);
        let mentions_order = item
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("按顺序"));
        is_type9 || mentions_order
    });
    Some(has_order_rule)
}

/// 根据学校策略、期望里程、坐标与历史体检摘要，求解全维度「零致命、零警告」最优参数。
#[must_use]
pub(crate) fn solve_recommendation(
    pol: &PolicyInfo,
    requested_distance_km: Option<f64>,
    anchor_gcj: Option<(f64, f64)>,
    history: &HistoryContext,
    now_ms: i64,
    tz_offset_sec: i64,
) -> Recommendation {
    let mut reasons = Vec::new();

    // 1. 解析规则边界
    let min_dist_m = pol.min_distance.max(500);
    let daily_cap_m = pol.daily_cap_m.max(0);
    let min_run_time_sec = pol.min_run_time.max(0);

    let (pace_fast, pace_slow) = pol.pace_range.map_or(DEFAULT_PACE_RANGE, |(a, b)| {
        let fast = a.min(b).clamp(2.5, 18.0);
        let slow = a.max(b).clamp(fast + 0.6, 20.0);
        (fast, slow)
    });
    let (step_lo, step_hi) = pol.step_range.map_or(DEFAULT_STEP_RANGE, |(a, b)| {
        let lo = a.min(b).max(30);
        let hi = b.max(a).max(lo + 20);
        (lo, hi)
    });

    // 2. 计算安全里程区间（留足 +80m 安全余量并计入 0.98× 采样折损，防止实测里程跌破学校下限）
    let min_rule_km = min_dist_m as f64 / 1000.0;
    let raw_safe_min_km = ceil_tenth((min_dist_m as f64 + 80.0) / (1000.0 * CHORD_RETENTION));
    let max_safe_km = if daily_cap_m > 0 {
        let cap_km = daily_cap_m as f64 / 1000.0;
        floor_tenth((cap_km - NATURAL_JITTER_MAX_KM).max(min_rule_km))
    } else {
        21.0
    };
    let min_safe_distance_km = if daily_cap_m > 0 && raw_safe_min_km > max_safe_km {
        ceil_tenth(min_rule_km).min(max_safe_km.max(min_rule_km))
    } else {
        raw_safe_min_km
    };

    let mut distance_km = match requested_distance_km {
        Some(d) if d.is_finite() && d > 0.0 => {
            if d < min_safe_distance_km - 1e-6 {
                reasons.push(format!(
                    "原里程 {d:.1} km 贴近或低于学校下限 {min_dist_m} m，已自动上调至 {min_safe_distance_km:.1} km（留足采样折损余量）"
                ));
                min_safe_distance_km
            } else if daily_cap_m > 0 && d > max_safe_km + 1e-6 {
                reasons.push(format!(
                    "原里程 {d:.1} km 加上自然浮动后可能超过每日有效上限 {daily_cap_m} m，已自动回调至 {max_safe_km:.1} km"
                ));
                max_safe_km
            } else {
                round_tenth(d)
            }
        }
        _ => min_safe_distance_km,
    };

    // 2.5 历史里程防雷同微调（若近期多次里程几乎一模一样，主动错开 +0.2 km）
    if history.count >= 3
        && history.dist_cv < 0.05
        && history.dist_mean_km > 0.5
        && (distance_km - history.dist_mean_km).abs() < 0.12
    {
        let nudged = if distance_km + 0.2 <= max_safe_km {
            round_tenth(distance_km + 0.2)
        } else if distance_km - 0.2 >= min_safe_distance_km {
            round_tenth(distance_km - 0.2)
        } else {
            distance_km
        };
        if (nudged - distance_km).abs() >= 0.09 {
            reasons.push(format!(
                "近期历史里程过于一致（均值 {:.2} km，变异系数 {:.1}%），已自动微调至 {nudged:.1} km 避免 AUDIT_DIST_FLAT",
                history.dist_mean_km,
                history.dist_cv * 100.0
            ));
            distance_km = nudged;
        }
    }

    // 3. 计算规则与主体配速安全区间（同时防止 PACE_OUT / PACE_OUT_BODY / BUCKET_PACE_OUT）
    let span = pace_slow - pace_fast;
    let margin_fast = (span * 0.17).clamp(0.25, 0.85);
    let margin_slow = (span * 0.18).clamp(0.30, 1.10);

    // 时长此时还没定，用策略区间中值估一条，够用来定配速边界。
    let est_total_sec = (distance_km * f64::midpoint(pace_fast, pace_slow) * 60.0).round() as i64;
    let body_factor = body_pace_factor(est_total_sec);
    let mut policy_lo = ((pace_fast + margin_fast) / body_factor)
        .max(3.2)
        .max(pace_fast + 0.2);
    let mut policy_hi = ((pace_slow - margin_slow) * CHORD_RETENTION)
        .min(pace_slow - margin_slow)
        .min(pace_slow - 0.2);
    if policy_lo >= policy_hi {
        let mid = f64::midpoint(pace_fast, pace_slow);
        policy_lo = (mid - 0.15).max(pace_fast + 0.1);
        policy_hi = (mid + 0.15).min(pace_slow - 0.1);
    }

    // 4. 满足最短时长 minRunTime（必要时适度增加里程，避免把配速逼出上限）
    let mut min_time_pace = if min_run_time_sec > 0 {
        (min_run_time_sec as f64 + 30.0) / (60.0 * distance_km)
    } else {
        0.0
    };
    if min_run_time_sec > 0 && min_time_pace > policy_hi - 0.3 {
        let target_pace = (policy_hi - 0.4).max(policy_lo);
        let needed_km = ceil_tenth((min_run_time_sec as f64 + 30.0) / (60.0 * target_pace));
        let bumped = needed_km.clamp(min_safe_distance_km, max_safe_km);
        if bumped > distance_km + 1e-6 {
            reasons.push(format!(
                "学校要求最短时长 {min_run_time_sec} s，已将里程调至 {bumped:.1} km 以便在舒适配速下达标"
            ));
            distance_km = bumped;
            min_time_pace = (min_run_time_sec as f64 + 30.0) / (60.0 * distance_km);
        }
    }

    let eff_lo = policy_lo.max(min_time_pace).min(pace_slow - 0.15);
    let eff_hi = policy_hi.max(eff_lo);

    // 5. 在有效配速区间内以 0.05 分/km 网格搜索「生物力学零警告」解集
    let mut strict_clean = Vec::new();
    let mut soft_clean = Vec::new();
    let steps = crate::number::round_to_i64(((eff_hi - eff_lo) / 0.05).max(0.0)).unwrap_or(0);
    for idx in 0..=steps {
        let p = (eff_lo + (idx as f64) * 0.05).min(eff_hi);
        if is_biomech_clean(p, step_lo, step_hi) {
            soft_clean.push(p);
            let eff_p = p / CHORD_RETENTION;
            if !(8.15..=8.55).contains(&eff_p) && !(8.15..=8.55).contains(&p) {
                strict_clean.push(p);
            }
        }
    }

    // 若历史配速变异系数过低，在安全区内适当加宽随机区间避免 AUDIT_PACE_FLAT
    let desired_half = if history.count >= 3 && history.pace_cv < 0.025 {
        0.45
    } else {
        0.35
    };
    let mut stride_relaxed = false;
    let (pace_min, pace_max) = if let Some((lo, hi, center)) =
        pick_best_band(&strict_clean).or_else(|| pick_best_band(&soft_clean))
    {
        let mut a = (center - desired_half).max(lo);
        let b = (a + 2.0 * desired_half).min(hi);
        if b - a < 2.0 * desired_half {
            a = (b - 2.0 * desired_half).max(lo);
        }
        let pm = ceil_tenth(a).min(floor_tenth(hi).max(round_tenth(center)));
        let px = floor_tenth(b).max(pm);
        (pm, px)
    } else {
        stride_relaxed = true;
        let px = floor_tenth(eff_hi).max(ceil_tenth(eff_lo));
        let pm = (px - 0.6).max(ceil_tenth(eff_lo)).min(px);
        reasons.push(format!(
            "学校最慢允许配速为 {pace_slow:.1} 分/km，已优先确保主体配速不越界并尽量压低步幅"
        ));
        (pm, px)
    };

    // 6. 海拔区间自动配置（优先历史实测，其次地理高程估算）
    let (alt_min, alt_max, alt_source) = if let Some((lo, hi)) = history.history_alt {
        (lo, hi, "history")
    } else if let Some((la, ln)) = anchor_gcj {
        let (lo, hi) = estimate_altitude_from_geo(la, ln);
        (lo, hi, "geo")
    } else {
        (40, 56, "default")
    };

    // 7. 起跑时刻与道次智能调配
    let start_time = solve_start_time(now_ms, tz_offset_sec, history);
    let lane = ((now_ms.unsigned_abs() / 60_000) % 4 + 1).cast_signed();
    let suggest_reverse = history.count >= 2;

    // 8. 计算推荐区间的预期物理指标（计入约 10% 折损的实测口径，与自检报告一致）
    let avg_pace = f64::midpoint(pace_min, pace_max);
    let duration_min = round_tenth(avg_pace * distance_km);
    let total_sec = crate::number::round_to_i64(duration_min * 60.0)
        .unwrap_or(600)
        .max(60);
    let exp_startup = startup_sec(total_sec);
    let eff_dist_km = distance_km * CHORD_RETENTION;
    let avg_v = (eff_dist_km * 1000.0) / total_sec as f64;
    let exp_gait = gait(avg_v, 0.0);
    let exp_avg_pace_sec = crate::number::round_to_i64(avg_pace * 60.0).unwrap_or(408);
    let exp_body_pace_sec =
        crate::number::round_to_i64((total_sec - exp_startup).max(1) as f64 / distance_km)
            .unwrap_or(345);

    // 9. 生成清晰可读的全维度中文说明
    let mut rule_parts = vec![
        format!("最低里程 {min_dist_m} m"),
        format!("配速 {pace_fast:.1}~{pace_slow:.1} 分/km"),
        format!("步频 {step_lo}~{step_hi} 步/分"),
    ];
    if min_run_time_sec > 0 {
        rule_parts.push(format!("最短时长 {min_run_time_sec} s"));
    }
    if daily_cap_m > 0 {
        rule_parts.push(format!("日上限 {daily_cap_m} m"));
    }
    reasons.insert(
        0,
        format!("已按学校规则联立求解：{}", rule_parts.join(" · ")),
    );

    reasons.push(format!(
        "配速 {pace_min:.1}~{pace_max:.1} 分/km（平均 {}，主体约 {}），步幅 ≤ {:.2} m 且目标步数自动推导，消除 PACE_OUT_BODY / GAIT_MISMATCH / STRIDE_OUT",
        fmt_pace(avg_pace),
        fmt_pace(exp_body_pace_sec as f64 / 60.0),
        exp_gait.stride
    ));

    let alt_desc = match alt_source {
        "history" => "历史真机记录实测",
        "geo" => "校区地理高程推算",
        _ => "默认平原基准",
    };
    reasons.push(format!(
        "海拔已按{alt_desc}配置为 {alt_min}~{alt_max} m；{}",
        start_time.note
    ));

    if history.streak_cur >= 4 {
        reasons.push(format!(
            "提示：当前已连续打卡 {} 天，建议近期安排 1 天休跑避免连续天数过长",
            history.streak_cur
        ));
    }

    Recommendation {
        distance_km,
        min_safe_distance_km,
        pace_min,
        pace_max,
        duration_min,
        alt_min,
        alt_max,
        alt_source,
        start_time,
        lane,
        prefer_roads: true,
        suggest_reverse,
        policy_pace_fast: pace_fast,
        policy_pace_slow: pace_slow,
        policy_step_range: (step_lo, step_hi),
        expected_avg_pace_sec: exp_avg_pace_sec,
        expected_body_pace_sec: exp_body_pace_sec,
        expected_cadence: (exp_gait.cadence * 10.0).round() / 10.0,
        expected_stride_m: (exp_gait.stride * 1000.0).round() / 1000.0,
        expected_startup_sec: exp_startup,
        stride_relaxed,
        reasons,
    }
}

/// 智能配参接口：`GET /api/recommend?sportType=1&distance=2.0&lat=34.22&lng=117.20`。
pub(crate) fn handle_recommend(
    request: tiny_http::Request,
    state: Shared,
    query: &str,
) -> Result<(), Error> {
    let sport_type = query_param(query, "sportType")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(1);
    let run_mode = if sport_type == 1 { 1 } else { 2 };
    let requested_distance = query_param(query, "distance")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);

    // 解析前端已填坐标（同时支持自动识别经纬度填反）
    let raw_lat = query_param(query, "lat").and_then(|v| v.parse::<f64>().ok());
    let raw_lng = query_param(query, "lng").and_then(|v| v.parse::<f64>().ok());
    let (mut anchor_gcj, mut anchor_source) = match (raw_lat, raw_lng) {
        (Some(a), Some(b)) if a.is_finite() && b.is_finite() => {
            if a > 60.0 && b > 0.0 && b < 60.0 {
                (Some((b, a)), "swapped_fix")
            } else if (-90.0..=90.0).contains(&a)
                && (-180.0..=180.0).contains(&b)
                && (a.abs() > 0.1 || b.abs() > 0.1)
            {
                (Some((a, b)), "input")
            } else {
                (None, "none")
            }
        }
        _ => (None, "none"),
    };

    let maybe_client = {
        let st = lock_state(&state);
        if st.logged_in() {
            st.client().cloned()
        } else {
            None
        }
    };

    // 1. 拉取实时学校策略
    let (pol, policy_source, policy_note) = if let Some(ref client) = maybe_client {
        match policy::fetch_policy_for(client, run_mode) {
            Ok(p) => (p, "live", "已读取当前学校实时规则".to_string()),
            Err(primary_err) => {
                if run_mode == 2 {
                    (
                        policy::fallback_policy(),
                        "default",
                        format!("实时规则暂不可用（{primary_err}），已使用保守默认规则"),
                    )
                } else {
                    match policy::fetch_policy_for(client, 2) {
                        Ok(p) => (
                            p,
                            "outdoor_fallback",
                            format!("记分跑时段外（{primary_err}），已改用户外跑规则参考"),
                        ),
                        Err(_) => (
                            policy::fallback_policy(),
                            "default",
                            format!("实时规则暂不可用（{primary_err}），已使用保守默认规则"),
                        ),
                    }
                }
            }
        }
    } else {
        (
            policy::fallback_policy(),
            "default",
            "尚未登录账号，按通用保守规则生成建议".to_string(),
        )
    };

    // 2. 读取服务器校时 + 最近历史记录摘要（防雷同、提取真实海拔、缺失时自动补全校区坐标）
    let mut history = HistoryContext::default();
    let mut now_ms = crate::crypto::envelope::now_ms();
    if let Some(ref client) = maybe_client {
        let (server_now, _) = gmttime::server_now_ms(client);
        now_ms = server_now;

        let sport_u32 = u32::try_from(sport_type).unwrap_or(1);
        if let Ok(list_val) = records::list_records(client, 1, 10, sport_u32) {
            let parsed = crosscheck::parse_records(&list_val);
            if !parsed.is_empty() {
                let m = audit::metrics(&parsed);
                history.count = m.count;
                history.dist_mean_km = m.dist_mean / 1000.0;
                history.dist_cv = m.dist_cv;
                history.pace_cv = m.pace_cv;
                history.top_hour = m.hour;
                history.hour_share = m.hour_share;
                history.streak_cur = m.streak_cur;
            }
            // 仅查最近 1 条详情：获取实测海拔；若未填锚点且无围栏，顺带反推校区坐标
            let latest_rrid = list_val
                .as_array()
                .or_else(|| {
                    list_val
                        .get("records")
                        .or_else(|| list_val.get("list"))
                        .or_else(|| list_val.get("rows"))
                        .and_then(Value::as_array)
                })
                .and_then(|rows| rows.first())
                .and_then(|row| {
                    row.get("rrid")
                        .or_else(|| row.get("recordId"))
                        .or_else(|| row.get("id"))
                        .and_then(Value::as_i64)
                })
                .unwrap_or(0);
            if latest_rrid > 0
                && let Ok(detail) = records::get_record(client, latest_rrid)
            {
                let (hist_alt, hist_anchor) = extract_detail_alt_and_anchor(&detail);
                history.history_alt = hist_alt;
                history.requires_point_order = extract_order_requirement(&detail);
                if anchor_gcj.is_none()
                    && let Some(pt) = hist_anchor
                {
                    anchor_gcj = Some(pt);
                    anchor_source = "history";
                }
            }
        }

        // 若前端坐标为空且历史也没拿到，则尝试从学校官方围栏中心补全
        if anchor_gcj.is_none()
            && let Ok(fs) = fence::fetch_fences(client)
            && let Ok((bd_lat, bd_lng)) = fence::center_from_fences(&fs)
        {
            anchor_gcj = Some(coord::bd09_to_gcj02(bd_lat, bd_lng));
            anchor_source = "fence";
        }
    }

    let frozen = pol.freeze_run_time.is_some_and(|t| t > now_ms);
    let tz_offset_sec = crosscheck::tz_offset_sec();
    let mut rec = solve_recommendation(
        &pol,
        requested_distance,
        anchor_gcj,
        &history,
        now_ms,
        tz_offset_sec,
    );
    match anchor_source {
        "swapped_fix" => rec
            .reasons
            .push("检测到起终点经纬度填反，已自动纠正为正确的「纬度, 经度」".into()),
        "fence" => rec
            .reasons
            .push("未填写坐标，已自动读取学校官方围栏中心作为起跑锚点（GCJ-02）".into()),
        "history" => rec.reasons.push(
            "未填写坐标且学校无围栏，已自动从最近一条历史记录反推校区起跑锚点（GCJ-02）".into(),
        ),
        _ => {}
    }

    let recommended_mode = if sport_type == 1 && history.requires_point_order == Some(false) {
        rec.reasons.push(
            "本校近期裁定不含「按顺序通过点位（type=9）」约束，已自动推荐「操场绕圈 · 空间环序（平滑闭环）」，消除自由模式锯齿穿场自交（TRACK_SELF_CROSSING）".into(),
        );
        Some("stadium_spatial")
    } else {
        if sport_type == 1 && history.requires_point_order == Some(true) {
            rec.reasons.push(
                "本校近期裁定包含「按顺序通过点位（type=9）」约束，保持按编号顺序规划".into(),
            );
        }
        None
    };

    json_ok(
        request,
        json!({
            "distance": rec.distance_km,
            "minSafeDistance": rec.min_safe_distance_km,
            "paceMin": rec.pace_min,
            "paceMax": rec.pace_max,
            "durationMin": rec.duration_min,
            "steps": Value::Null,
            "autoDur": true,
            "naturalJitter": true,
            "altMin": rec.alt_min,
            "altMax": rec.alt_max,
            "altSource": rec.alt_source,
            "whenMode": rec.start_time.when_mode,
            "atTime": rec.start_time.at_time,
            "daysAgo": rec.start_time.days_ago,
            "agoMin": rec.start_time.ago_min,
            "startTimeNote": rec.start_time.note,
            "lane": rec.lane,
            "preferRoads": rec.prefer_roads,
            "recommendedMode": recommended_mode,
            "requiresPointOrder": history.requires_point_order,
            "suggestReverse": rec.suggest_reverse,
            "anchor": anchor_gcj.map(|(la, ln)| json!({
                "lat": (la * 1_000_000.0).round() / 1_000_000.0,
                "lng": (ln * 1_000_000.0).round() / 1_000_000.0,
                "coord": "gcj02",
                "source": anchor_source,
            })),
            "policySource": policy_source,
            "policyNote": policy_note,
            "strideRelaxed": rec.stride_relaxed,
            "historyUsed": history.count > 0,
            "policy": {
                "minDistance": pol.min_distance,
                "minRunTime": pol.min_run_time,
                "dailyCapM": pol.daily_cap_m,
                "validTime": pol.valid_time,
                "paceFast": rec.policy_pace_fast,
                "paceSlow": rec.policy_pace_slow,
                "stepBottom": rec.policy_step_range.0,
                "stepTop": rec.policy_step_range.1,
                "frozen": frozen,
            },
            "expected": {
                "avgPaceSec": rec.expected_avg_pace_sec,
                "bodyPaceSec": rec.expected_body_pace_sec,
                "cadence": rec.expected_cadence,
                "strideM": rec.expected_stride_m,
                "startupSec": rec.expected_startup_sec,
            },
            "reasons": rec.reasons,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 东八区 2026-12-08 15:20:00 的 UTC 毫秒戳（白天安全窗口内）。
    const DAYTIME_MS: i64 = 1_796_714_400_000;
    /// 东八区 2026-12-08 23:40:00 的 UTC 毫秒戳（深夜敏感窗口）。
    const MIDNIGHT_MS: i64 = 1_796_744_400_000;
    const TZ_CST: i64 = 8 * 3600;

    fn policy_with(
        min_distance: i64,
        pace_range: Option<(f64, f64)>,
        step_range: Option<(i64, i64)>,
        min_run_time: i64,
        daily_cap_m: i64,
    ) -> PolicyInfo {
        PolicyInfo {
            min_distance,
            pace_range,
            step_range,
            min_run_time,
            daily_cap_m,
            ..PolicyInfo::default()
        }
    }

    #[test]
    fn default_campus_policy_hits_zero_warning_band() {
        let pol = policy_with(1500, Some((3.0, 10.0)), Some((40, 300)), 0, 0);
        let rec = solve_recommendation(
            &pol,
            None,
            Some((34.22, 117.20)),
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert_eq!(rec.distance_km, 1.7);
        assert!(!rec.stride_relaxed);
        // 第五代起步窗口是固定 40 秒（不再按 15.5% 外推），主体配速余量比
        // 老口径宽，安全带整体下移约 0.1~0.2 分/公里。
        assert!(rec.pace_min >= 7.0 && rec.pace_max <= 8.1);
        assert!(rec.pace_max > rec.pace_min);
        assert!(rec.expected_stride_m <= 1.012);
        assert!(rec.expected_body_pace_sec > 300);
        assert_eq!((rec.alt_min, rec.alt_max), (32, 48));
        assert_eq!(rec.alt_source, "geo");
        assert_eq!(rec.start_time.when_mode, "now");
    }

    #[test]
    fn narrow_5_to_10_policy_leaves_body_pace_margin() {
        let pol = policy_with(2000, Some((5.0, 10.0)), Some((60, 250)), 0, 3000);
        let rec = solve_recommendation(
            &pol,
            Some(3.5),
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert_eq!(rec.distance_km, 2.7);
        assert!(!rec.stride_relaxed);
        assert!(rec.expected_body_pace_sec >= 340);
        assert!(rec.expected_stride_m <= 1.03);
    }

    #[test]
    fn keeps_valid_user_distance_and_bumps_too_short_distance() {
        let pol = policy_with(1500, Some((3.0, 10.0)), Some((40, 300)), 0, 0);
        let kept = solve_recommendation(
            &pol,
            Some(2.4),
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert_eq!(kept.distance_km, 2.4);

        let bumped = solve_recommendation(
            &pol,
            Some(1.2),
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert_eq!(bumped.distance_km, 1.7);
    }

    #[test]
    fn fast_only_policy_prioritizes_school_pace_limit() {
        let pol = policy_with(1500, Some((3.0, 6.5)), Some((60, 250)), 0, 0);
        let rec = solve_recommendation(
            &pol,
            None,
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert!(rec.stride_relaxed);
        assert!(rec.pace_min >= 3.0 && rec.pace_max <= 6.5);
        assert!(rec.expected_body_pace_sec >= 195);
    }

    #[test]
    fn slow_only_policy_uses_slow_jog_branch() {
        let pol = policy_with(1500, Some((8.5, 12.0)), Some((60, 250)), 0, 0);
        let rec = solve_recommendation(
            &pol,
            None,
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert!(!rec.stride_relaxed);
        assert!(rec.pace_min >= 8.5 && rec.pace_max <= 12.0);
        assert!(rec.expected_stride_m <= 1.03);
    }

    #[test]
    fn high_min_run_time_is_satisfied() {
        let pol = policy_with(1500, Some((3.0, 10.0)), Some((60, 250)), 960, 0);
        let rec = solve_recommendation(
            &pol,
            Some(2.0),
            None,
            &HistoryContext::default(),
            DAYTIME_MS,
            TZ_CST,
        );
        assert!(
            rec.duration_min * 60.0 >= 960.0,
            "时长 {:.1}s 必须满足最短时长 960s",
            rec.duration_min * 60.0
        );
    }

    #[test]
    fn midnight_switches_to_safe_daytime_and_avoids_flat_history() {
        let pol = policy_with(1500, Some((3.0, 10.0)), Some((40, 300)), 0, 0);
        let hist = HistoryContext {
            count: 6,
            dist_mean_km: 2.0,
            dist_cv: 0.01,
            pace_cv: 0.01,
            top_hour: 17,
            hour_share: 0.80,
            streak_cur: 5,
            history_alt: Some((35, 49)),
            requires_point_order: Some(false),
        };
        let rec = solve_recommendation(
            &pol,
            Some(2.0),
            Some((34.22, 117.20)),
            &hist,
            MIDNIGHT_MS,
            TZ_CST,
        );
        // 深夜自动切回安全白天时段，且避开历史最集中的 17 点
        assert_eq!(rec.start_time.when_mode, "at");
        assert!(!rec.start_time.at_time.starts_with("17:"));
        // 历史里程过于雷同（cv=0.01），自动错开 +0.2 km
        assert_eq!(rec.distance_km, 2.2);
        // 优先采纳历史实测海拔
        assert_eq!((rec.alt_min, rec.alt_max), (35, 49));
        assert_eq!(rec.alt_source, "history");
    }

    #[test]
    fn order_requirement_detects_type9_and_non_ordered_schools() {
        let non_ordered = json!({
            "reasonList": [
                {"type": 2, "reason": "经过必经点位"},
                {"type": 3, "reason": "至少通过2个普通点位"},
                {"type": 1, "reason": "最少要跑2.00公里"}
            ]
        });
        assert_eq!(extract_order_requirement(&non_ordered), Some(false));

        let ordered = json!({
            "reasonList": [
                {"type": 9, "reason": "按顺序通过所有点位"},
                {"type": 1, "reason": "最少要跑2.00公里"}
            ]
        });
        assert_eq!(extract_order_requirement(&ordered), Some(true));

        assert_eq!(extract_order_requirement(&json!({})), None);
    }
}
