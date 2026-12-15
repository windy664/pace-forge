//! 派生量自检。
//!
//! 拿**已组装好的报文**反解一遍：解析轨迹与 10 秒桶，核对顶层派生字段
//! （累计爬升、卡路里、平均功率、配速），并按点位重建圈来核对总量。
//!
//! 不覆盖逐点速度字段，也不比对实际上传的分段——那两处由构造侧保证。

use serde_json::Value;

use super::DEFAULT_WEIGHT_KG;
use super::points::build_laps_from_points;
use super::speed::{avg_power_for, calorie_for, speed_field, total_ascent_from_points};
use crate::error::{Error, ErrorKind};
use crate::track::TrackPoint;

/// 从**已组装好的报文**反解出校验视图。
///
/// 这是「自检守 A、提交发 B」的根治手段：不再让 preflight 吃内存里的
/// `sim`，而是先把报文 JSON 造出来、再反解回来校验。检查对象和发送对象
/// 从此物理上是同一份数据——不管以后谁在 `build()` 里塞新东西，只要它进了
/// 报文就会被检查到，进不了报文的东西也不会被误认为已检查。
#[derive(Debug, Clone)]
pub struct VerifyView {
    /// 从报文点位反解出的轨迹（时间戳来自 totalTime）。
    pub points: Vec<TrackPoint>,
    /// 报文里的总里程（米）。
    pub total_distance_m: f64,
    /// 报文里的总时长（秒）。
    pub total_time_sec: i64,
    /// 报文里的总步数。
    pub total_steps: i32,
    /// 报文里的起跑时间（毫秒）。
    pub start_time_ms: i64,
    /// 报文里的结束时间（毫秒）。
    pub stop_time_ms: i64,
    /// 报文里的步数桶（原样）。
    pub step_buckets: Vec<crate::track::StepBucket>,
    /// 报文里的速度桶（原样）。
    pub speed_buckets: Vec<crate::track::SpeedBucket>,
    /// 报文声明的配速字段（分/公里 × 1000）。
    pub speed_field: i64,
    /// 点位条数。
    pub point_count: usize,
}

impl VerifyView {
    /// 包成 preflight 要的 `SimResult` 形状。
    ///
    /// 只填能从报文读到的东西；读不到的（瞬时速度、步幅）留空，
    /// 让相关检查自己跳过，而不是拿内存里的值冒充。
    #[must_use]
    pub fn as_sim(&self) -> crate::track::SimResult {
        crate::track::SimResult {
            speeds: Vec::new(),
            cadences: Vec::new(),
            strides: Vec::new(),
            total_steps: self.total_steps,
            avg_cadence: if self.total_time_sec > 0 {
                f64::from(self.total_steps) / (self.total_time_sec as f64 / 60.0)
            } else {
                0.0
            },
            speed_buckets: self.speed_buckets.clone(),
            step_buckets: self.step_buckets.clone(),
            actual_length_m: self.total_distance_m,
        }
    }
}

/// 从提交报文反解出校验视图。字段名和 `point_json_full` / `build` 一一对应。
///
/// # Panics
///
/// 只在内部不变量被破坏时 panic（下标依赖调用方已校验的长度）；
/// 通过公开入口的正常输入不会走到。
pub fn verify_view(body: &Value, pts: &[Value]) -> Result<VerifyView, Error> {
    // 报文里的 allLocJson 现在是空串（轨迹只走 OBS），点位由调用方传进来
    let start_ms = body
        .get("startTime")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            pts.first()
                .and_then(|p| p.get("flag"))
                .and_then(serde_json::Value::as_i64)
        })
        .ok_or_else(|| ErrorKind::client("报文缺 startTime".into()))?;
    let stop_ms = body
        .get("stopTime")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);

    let arr: Vec<Value> = pts.to_vec();
    if arr.is_empty() {
        return Err(ErrorKind::client("点位列是空的".into()));
    }

    let mut points: Vec<TrackPoint> = Vec::with_capacity(arr.len());
    for (i, q) in arr.iter().enumerate() {
        // 真实坐标在 gLat/gLng（GCJ-02）；lat/lng 是 -1 占位
        let glat = q
            .get("gLat")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        let glng = q
            .get("gLng")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if glat == 0.0 || glng == 0.0 {
            return Err(ErrorKind::client(format!("第 {i} 个点缺 gLat/gLng")));
        }
        let (lat, lon) = crate::api::coord::gcj02_to_bd09(glat, glng);
        let total_time = q
            .get("totalTime")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        points.push(TrackPoint {
            lat,
            lon,
            time_ms: start_ms + total_time * 1000,
        });
    }

    #[expect(
        clippy::unwrap_used,
        reason = "non-empty is guaranteed by the guard above"
    )]
    let last = arr.last().unwrap();
    let total_distance_m = last
        .get("totalDis")
        .and_then(serde_json::Value::as_f64)
        .ok_or_else(|| ErrorKind::client("末点缺 totalDis".into()))?;
    let total_time_sec = last
        .get("totalTime")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| ErrorKind::client("末点缺 totalTime".into()))?;
    // 真机点位里没有 steps 字段（步数只在 segment_json / laps_json 里），
    // 所以总步数优先从报文顶层的 totalSteps 取，占位点位上带的 steps 只作兜底。
    let total_steps = last
        .get("steps")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| body.get("totalSteps").and_then(serde_json::Value::as_i64))
        .ok_or_else(|| ErrorKind::client("报文缺 totalSteps，点位也没有 steps".into()))?
        as i32;

    let parse_buckets = |key: &str| -> Vec<Value> {
        match body.get(key) {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
            _ => Vec::new(),
        }
    };

    let step_buckets: Vec<crate::track::StepBucket> = parse_buckets("stepsPerTenSec")
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();
    let speed_buckets: Vec<crate::track::SpeedBucket> = parse_buckets("speedPerTenSec")
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();

    Ok(VerifyView {
        point_count: points.len(),
        points,
        total_distance_m,
        total_time_sec,
        total_steps,
        start_time_ms: start_ms,
        stop_time_ms: if stop_ms > 0 {
            stop_ms
        } else {
            start_ms + total_time_sec * 1000
        },
        step_buckets,
        speed_buckets,
        speed_field: body
            .get("speed")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    })
}

/// 派生字段互校：报文里由轨迹派生出来的几个数必须与点位自洽。
///
/// 这一层存在的理由：`totalAscent`、`calorie`、`avgPower`、`speed` 都是
/// 「看着报文体随便填也不会报错」的字段，一旦哪个分支回退成常量
/// （0 爬升、62 kcal/km、0 功率），报文仍然能提交成功，只在服务端那边
/// 表现为「这项数据来源可疑」。所以每次提交前，用**已组装好的报文体**
/// 反算一遍，跟声明值比——检查对象与发送对象是同一份。
///
/// 返回空 vec 表示自洽；非空表示必须拦下（不是提示）。
#[must_use]
pub fn audit_derived(body: &Value, pts: &[Value]) -> Vec<String> {
    let mut probs: Vec<String> = Vec::new();
    if pts.is_empty() {
        return vec!["点位列是空的，派生字段无从校验".into()];
    }
    let pts: Vec<Value> = pts.to_vec();
    let dis = body
        .get("totalDis")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let time_sec = body
        .get("totalTime")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);

    // 1) 累计爬升 = 点位 bdA 正增量之和
    let expect_ascent = i64::from(total_ascent_from_points(&pts));
    let declared_ascent = body
        .get("totalAscent")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(i64::MIN);
    if (declared_ascent - expect_ascent).abs() > 1 {
        probs.push(format!(
            "totalAscent 声明 {declared_ascent} 与点位反算 {expect_ascent} 不符"
        ));
    }

    // 2) 卡路里必须走 MET 折算，不能是固定 kcal/km
    let expect_cal = calorie_for(dis as f64, time_sec, DEFAULT_WEIGHT_KG);
    let declared_cal = body
        .get("calorie")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(i64::MIN);
    if (declared_cal - expect_cal).abs() > 2 {
        probs.push(format!(
            "calorie 声明 {declared_cal} 与 MET 折算 {expect_cal} 不符"
        ));
    }

    // 3) 平均功率非零且与速度成比例（整数瓦特，服务端 avgPower 是整型）
    let expect_pow = avg_power_for(dis as f64, time_sec, DEFAULT_WEIGHT_KG);
    let declared_pow = body
        .get("avgPower")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(i64::MIN);
    if declared_pow != expect_pow {
        probs.push(format!(
            "avgPower 声明 {declared_pow} 与折算 {expect_pow} 不符（必须是整数）"
        ));
    }

    // 4) speed 是配速×1000，不是速度×1000
    let expect_speed = speed_field(dis as f64, time_sec);
    let declared_speed = body
        .get("speed")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(i64::MIN);
    if declared_speed != expect_speed {
        probs.push(format!(
            "speed 声明 {declared_speed} 与配速换算 {expect_speed} 不符"
        ));
    }

    // 5) 圈数据存在时，圈里程和 / 圈时长和必须与总量一致
    let laps = build_laps_from_points(
        &pts,
        body.get("startTime")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
        body.get("totalSteps")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    );
    if !laps.is_empty() {
        let sum_d: f64 = laps.iter().filter_map(|l| l["distance"].as_f64()).sum();
        if (sum_d - dis as f64).abs() > 1.5 {
            probs.push(format!("圈里程和 {sum_d:.1}m 与 totalDis {dis}m 不符"));
        }
        let sum_t: i64 = laps.iter().filter_map(|l| l["duration"].as_i64()).sum();
        if (sum_t - time_sec).abs() > laps.len() as i64 {
            probs.push(format!("圈时长和 {sum_t}s 与 totalTime {time_sec}s 不符"));
        }
        let last_ok = laps
            .last()
            .map(|l| l["isFullLap"].as_bool() == Some(false) || (dis % 1000 == 0));
        if last_ok == Some(false) {
            probs.push("末圈标注为整圈，但总里程不是 1000m 的整数倍".into());
        }
    }

    probs
}
