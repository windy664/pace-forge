//! 打卡点匹配：轨迹点 ↔ 服务端下发点位。
//!
//! 判断每个点位落在哪个采样点附近、是否算经过、没经过时给出原因。

use super::fixed::FIXED_POINT_HIT_M;
use crate::track::TrackPoint;

/// 每个必到点在轨迹点数组里**首次**被经过的下标（没经过的不出现在结果里）。
///
/// 这是纯内部量：`allLocJson` 的 `type` 字段要在经过打卡点的采样点附近标 2
/// （服务端 `validPoint` 打分靠点数密度），所以需要知道「落在第几个采样点」。
/// 它**不是** `fivePointJson` 的 `position`，两者语义不同，不能混用。
#[must_use]
pub fn checkpoint_track_indexes(track: &[TrackPoint], coords: &[(f64, f64)]) -> Vec<usize> {
    checkpoint_track_indexes_reserved(track, coords, &std::collections::HashSet::new())
}

/// 同 `checkpoint_track_indexes`，但避开 `reserved` 里的采样下标。
///
/// `type` 是按 if-else 顺序赋的，起点（7）、终点（6）、第二个点（5）、
/// 起步灰点（-1）都排在 `type=2` 前面。打卡点一旦落在这些下标上，
/// `type=2` 就被抢走——实测起点正好压在第一个打卡点上时，5 个必到点只
/// 标出 4 个 `type=2`，App 详情页于是少画一个点位。这里让打卡点绕开
/// 那些下标，取最近一个可用的采样点。
/// 单个必到点的匹配结果。
///
/// 早先这里返回 `Vec<usize>`，没命中的点被 `filter_map` 直接丢掉——调用方
/// 只能拿「返回长度」猜丢了几个、丢的是哪个，配对 `fixed[i]` 时还会错位。
/// 现在每个点都占一位，命中方式也分开写：
/// - `Hit`：10 米内、且没被起点/终点/灰点占住（正常情形）
/// - `Relaxed`：半径内全被占住，放开半径取了最近的非占用采样点（兜底）
/// - `Missing`：没有可用采样点（严格模式下没放开半径，或轨迹压根没经过）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MarkMatch {
    /// 10 米内、且没被起点/终点/灰点占住（正常情形）。
    Hit {
        /// 命中的采样点下标。
        index: usize,
        /// 离必到点的距离（米）。
        dist_m: f64,
    },
    /// 半径内全被占住，放开半径取了最近的非占用采样点（兜底）。
    Relaxed {
        /// 放开半径后取到的采样点下标。
        index: usize,
        /// 离必到点的距离（米）。
        dist_m: f64,
    },
    /// 没有可用采样点，原因见 [`MissReason`]。
    Missing(MissReason),
}

impl MarkMatch {
    /// 命中的采样点下标；没命中返回 `None`。
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        match self {
            MarkMatch::Hit { index, .. } | MarkMatch::Relaxed { index, .. } => Some(*index),
            MarkMatch::Missing(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
/// 没匹配上必到点的原因。
pub enum MissReason {
    /// 轨迹点数组为空
    EmptyTrack,
    /// 严格模式下半径内没有可用采样点（不放开半径）
    StrictRadius,
    /// 非严格模式也找不到任何采样点（理论上只有空轨迹）
    NoCandidate,
}

/// 逐个必到点匹配采样下标，返回与 `coords` 等长的结果。
///
/// `strict = true` 时只做第一轮（10 米内、避开保留点），够不着就报
/// `Missing(StrictRadius)`，不自动放宽距离——给「宁可少标也不偏标」的
/// 用法留一条明确路径。默认（`PACE_FIXED_STRICT` 未开）保持原兜底行为。
#[must_use]
pub fn match_checkpoints(
    track: &[TrackPoint],
    coords: &[(f64, f64)],
    reserved: &std::collections::HashSet<usize>,
    strict: bool,
) -> Vec<MarkMatch> {
    if track.is_empty() {
        return coords
            .iter()
            .map(|_| MarkMatch::Missing(MissReason::EmptyTrack))
            .collect();
    }
    coords
        .iter()
        .map(|&pt| {
            // 第一轮：10 米内、且不在 reserved 里。
            //
            // 取**最近**的采样点，不是「第一个进入半径的采样点」。
            //
            // 命中半径 10m、采样间距 5~15m，所以点位前面那个点也常常落在
            // 半径内：取第一个的话，标记会整体往前挪一个采样点（实测点位在
            // 第 25 点、却被标到第 24 点）。真机是一点一个标记，标到的必须
            // 是真正经过它的那个点。
            let mut best: Option<(f64, usize)> = None;
            for (i, t) in track.iter().enumerate() {
                if reserved.contains(&i) {
                    continue;
                }
                let d = crate::track::geo::distance((t.lat, t.lon), pt);
                if d < FIXED_POINT_HIT_M && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, i));
                }
            }
            if let Some((dist_m, index)) = best {
                return MarkMatch::Hit { index, dist_m };
            }
            if strict {
                return MarkMatch::Missing(MissReason::StrictRadius);
            }
            // 第二轮：10 米内全被 reserved 占了（起步窗口够长时很常见——
            // 前十几个采样点都是 -1，而轨迹又正好从第一个打卡点起步）；
            // 或者轨迹离这个点位本来就远（画错围栏 / 人在围栏外）。
            // 放开半径，在**所有**非 reserved 下标里取最近的：宁可标记点
            // 偏几米，也不能整个标记消失（App 会少画一个点位）。
            let mut near: Option<(f64, usize)> = None;
            for (i, t) in track.iter().enumerate() {
                if reserved.contains(&i) {
                    continue;
                }
                let d = crate::track::geo::distance((t.lat, t.lon), pt);
                if near.is_none_or(|(bd, _)| d < bd) {
                    near = Some((d, i));
                }
            }
            match near {
                Some((dist_m, index)) => MarkMatch::Relaxed { index, dist_m },
                None => MarkMatch::Missing(MissReason::NoCandidate),
            }
        })
        .collect()
}

/// 与 [`match_checkpoints`] 同口径，但只返回命中下标（丢掉没命中的点）。
///
/// 保留这个签名是为了兼容老调用方；新代码请直接用 `match_checkpoints`，
/// 那样才能知道哪个必到点没标上。
#[must_use]
pub fn checkpoint_track_indexes_reserved(
    track: &[TrackPoint],
    coords: &[(f64, f64)],
    reserved: &std::collections::HashSet<usize>,
) -> Vec<usize> {
    match_checkpoints(track, coords, reserved, false)
        .iter()
        .filter_map(MarkMatch::index)
        .collect()
}
