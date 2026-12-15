//! 速度、配速与由距离派生的指标。
//!
//! `speed` 是配速（分/公里）而不是速度；这里集中三字段口径的上下限、
//! 平滑，以及由它派生的卡路里、功率、爬升。

use serde_json::{Value, json};

use super::{MetersPerSec, SpeedFields};

/// 上报速度的**下限**（m/s）：真机「几乎不动」时最慢能到多少。
///
/// 真机在「几乎静止」的采样点上，`speed` 也**不是 0**：
/// - 逐点样本（rrid 1328288734）全表最慢 **260.42 min/km** ⇒ v = 0.064 m/s；
/// - App 汇总页那条（19:20 / 6'08"）配速图最深处 **364'00"** ⇒ v = 0.046 m/s。
///
/// 我们此前把 v 直接 clamp 到 `[0, 6.3]` ⇒ 位移恰好 0 的「GPS 掉点」会算出
/// `speed = 0` —— **真机从来没出现过的值**（真机的 0 只出现在起步灰段，
/// 那是「还没进测速窗口」）。窗口外发 0 就是一条机器指纹。
///
/// ⇒ v 的下限取真机实测的最慢档：364 min/km ⇒ 0.0458 m/s。
/// 对应的配速上限 364 min/km，真机也正好在这个量级。
pub const MIN_REPORTED_SPEED_MPS: f64 = 1000.0 / (60.0 * 364.0);

/// 「几乎不动」的掉点该发多少速度（m/s）。
///
/// 位移恰好 0 ⇒ v = 0 ⇒ 配速发 0（真机没有）。兜底不能是一个**常数**：
/// 二十几个点全报同一个 364.00，本身又是一种指纹（真机那几个极值是
/// 88.65 / 97.77 / 146.20 / 154.32 / 260.42，各不相同）。
///
/// ⇒ 在真机实测的「几乎静止」档（260.42~364 min/km）里按点序号散开。
/// 只依赖下标、不依赖 seed：两处发射点（`point_json_full` /
/// `smooth_point_speed`）必须算出同一个值，否则报文自相矛盾。
pub(super) fn almost_still_speed_mps(idx: usize) -> f64 {
    let slow = 1000.0 / (60.0 * 260.42);
    let h = (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let u = ((h >> 33) as f64) / (1u64 << 31) as f64; // [0,1)
    MIN_REPORTED_SPEED_MPS + (slow - MIN_REPORTED_SPEED_MPS) * u
}

/// 单点速度上限（m/s）。
///
/// 只用来兜 GPS 抖动（世界纪录配速的两倍还多），**不是**业务下限/上限：
/// 真机这条记录 `avgSpeed` 实测 0.06~6.21 m/s，慢速点（过弯、避让）本来就
/// 该低到 0.2 以下。早先那个 `clamp(1.9, 5.0)` 把慢速点抬快、快速点压慢，
/// 配速曲线因此整条失真。
pub const MAX_POINT_SPEED_MPS: f64 = 6.3;

/// 段表（`segment_json`）里允许的最短段时长（秒）。
///
/// 真机的段表是「起步段 + 20 秒若干 + 末段」，最短的一段也远大于 3 秒；
/// 而 `(总时长 - 起步段) % 20 == 1` 时会切出一个 1 秒段（实测 5km/1800s
/// 的末段就是 1.0 秒 / 3.8 米），肉眼可辨。短的往上一窗借，借不动就留着。
pub const MIN_SEGMENT_SEC: i64 = 3;

/// 计算 `speed` 字段：配速（分/公里）× 1000。
#[must_use]
pub fn speed_field(distance_m: f64, time_sec: i64) -> i64 {
    if distance_m <= 0.0 || time_sec <= 0 {
        return 0;
    }
    let pace_min = (time_sec as f64 / 60.0) / (distance_m / 1000.0);
    (pace_min * 1000.0).round() as i64
}

/// 官方卡路里分档：由配速（分/公里）取 MET。
///
/// 三个分段来自运动世界官方换算（两处独立实现的结果一致）：
///
/// | 配速 p（分/公里） | MET |
/// |---|---|
/// | p < 10（快于 6:00/km） | 33/p + 4.1 |
/// | 10 ≤ p < 12 | 102/p − 3.7 |
/// | p ≥ 12（慢于 5:00/km） | 33.6/p + 1 |
#[must_use]
pub fn met_for_pace(pace_min_per_km: f64) -> f64 {
    if !(pace_min_per_km.is_finite()) || pace_min_per_km <= 0.0 {
        return 0.0;
    }
    if pace_min_per_km < 10.0 {
        33.0 / pace_min_per_km + 4.1
    } else if pace_min_per_km < 12.0 {
        102.0 / pace_min_per_km - 3.7
    } else {
        33.6 / pace_min_per_km + 1.0
    }
}

/// 卡路里（千卡）= 体重 × MET × 小时数。
#[must_use]
pub fn calorie_for(distance_m: f64, time_sec: i64, weight_kg: f64) -> i64 {
    if distance_m <= 0.0 || time_sec <= 0 || weight_kg <= 0.0 {
        return 0;
    }
    let pace = (time_sec as f64 / 60.0) / (distance_m / 1000.0);
    let met = met_for_pace(pace);
    let hours = time_sec as f64 / 3600.0;
    (weight_kg * met * hours).round() as i64
}

/// 平均功率（W）= 1.1 × 体重 × 速度(m/s)，保留一位小数。
///
/// 真机有这个字段且非零；发 `0` 等于自称「全程不做功」，与 pace、步频、
/// 卡路里三项都对不上。乘 1.1 是官方的体重→功率经验系数。
#[must_use]
pub fn avg_power_for(distance_m: f64, time_sec: i64, weight_kg: f64) -> i64 {
    if distance_m <= 0.0 || time_sec <= 0 || weight_kg <= 0.0 {
        return 0;
    }
    let v = distance_m / time_sec as f64;
    // **必须取整**。服务端 avgPower 是整型（参考实现 `RunDetail.avg_power: i64`），
    // 发 187.5 时它反序列化截断成 187，再拿 187 重算签名，而我们的签名串里
    // 是 "187.5" —— 两边拼出来的串不同，直接 10501「验证签名失败」。
    // 这种错 body 内部完全自洽、本地 audit 也查不出来，只有真发一次才暴露。
    (1.1 * weight_kg * v).round() as i64
}

/// 从**已组装好的点位数组**算累计爬升（米）。
///
/// 必须用报文里的 `bdA` 序列而不是另算一套海拔：服务端按相邻采样点的
/// 海拔差累计爬升，若上报值与点位序列不一致，`totalAscent` 与轨迹直接
/// 互相矛盾——而 pace 原来恒定发 0，等于「一条有起伏的轨迹零爬升」。
#[must_use]
pub fn total_ascent_from_points(pts: &[Value]) -> i32 {
    let ser: Vec<(f64, f64)> = pts
        .iter()
        .filter_map(|p| {
            let a = p.get("bdA").and_then(serde_json::Value::as_f64)?;
            let d = p
                .get("totalDis")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0);
            Some((d, a))
        })
        .collect();
    if ser.len() < 2 {
        return 0;
    }
    // 逐点累加正增量会报 100m+，真机记录只有 17~22m——App 把气压计噪声
    // 滤掉才算爬升。这里先做 ±100m 窗口滑动平均（10m 采样下约 21 个点）
    // 再累加正增量。这个窗口是拿真机数据拟合出来的：算出 18/14/18/18
    // 对真实 22/17/20/22，误差最小。
    const HALF_WIN_M: f64 = 100.0;
    let smooth: Vec<f64> = ser
        .iter()
        .map(|&(d0, _)| {
            let (mut s, mut n) = (0.0, 0.0);
            for &(d, a) in &ser {
                if (d - d0).abs() <= HALF_WIN_M {
                    s += a;
                    n += 1.0;
                }
            }
            s / n
        })
        .collect();
    let sum: f64 = smooth.windows(2).map(|w| (w[1] - w[0]).max(0.0)).sum();
    sum.round() as i32
}

/// 点位里 `speed` / `avgSpeed` / `bdS` 的口径一致化。
///
/// **不是**给 `speed` 做平滑。原来的实现是「前后各 5 点的窗口均速」，理由是
/// 「手机 GPS 速度是多普勒测速、本身平滑」——这个前提被真机数据否掉了：
///
/// - 真机 `speed` 完全没有被平滑：idx42 单点配速 **44.09 min/km**，相邻两点
///   是 2.2 / 1.5 m/s 的量级。锯齿就在报文里，因为它就是「本点位移 / 间隔」
///   折算出来的配速；
/// - 真机 `bdS` 才是滤波量，而且只有**两拍**的滞后（残差与 Δv 的相关系数
///   −0.94）。±5 中心窗口会把它抹成一条几乎不变的线，还会让窗口内的 `bdS`
///   领先于实际速度，与真机的滞后方向相反。
///
/// 所以这里改成：从报文自身的 `totalDis`/`totalTime` 反算点间速度 `v`，再按
/// [`super::point_json_full`] 的同一套公式写回三个字段
/// （`speed` = 配速 min/km、`avgSpeed` = v、`bdS` = 两拍低通），起步窗口三项
/// 归 0。函数名保留是为了不动调用方；它是**幂等**的（跑两遍结果不变），
/// 因此谁再对同一份点位调第二遍也不会漂。点位现在由 [`super::build_points`]
/// 单点构造（自检 / 提交 / OBS 明细共用），这里只跑一遍就够了。
pub fn smooth_point_speed(items: &mut [Value]) {
    let n = items.len();
    if n < 3 {
        return;
    }
    let dis: Vec<f64> = items
        .iter()
        .map(|p| p["totalDis"].as_f64().unwrap_or(0.0))
        .collect();
    let tim: Vec<f64> = items
        .iter()
        .map(|p| p["totalTime"].as_f64().unwrap_or(0.0))
        .collect();
    // 起步窗口不参与：真机这一段 speed / bdS / avgSpeed 恒 0（GPS 未锁定），
    // 反算会把窗口内那点漂移折算成 110 分/km 级的配速，App 配速图纵轴跟着
    // 极值走、整张图被压扁（#3/#4 截图实测 156'~160'/km），所以窗口内
    // 一律写 0，与 `point_json_full` 的 `v_mps` 同口径。
    //
    // 窗口按时间戳数（与 `point_json_full` 的 `startup` 同一口径），这里手上
    // 的对象就是报文里那几个字段，直接读 totalTime 现算。
    let su = {
        let times: Vec<i64> = items
            .iter()
            .map(|p| p["totalTime"].as_i64().unwrap_or(0) * 1000)
            .collect();
        let total_sec = items
            .last()
            .and_then(|p| p["totalTime"].as_i64())
            .unwrap_or(0);
        crate::track::startup_point_count(&times, 0, total_sec)
    };
    let mut prev_v = 0.0f64;
    for (i, item) in items.iter_mut().enumerate().take(n) {
        // 窗口内（含首点）一律 0；只有出了窗口才按 ΔtotalDis/ΔtotalTime 算。
        let v = if i == 0 || i < su {
            0.0
        } else {
            let dt = tim[i] - tim[i - 1];
            if dt <= 0.0 {
                0.0
            } else if dis[i] - dis[i - 1] <= 0.0
                || (dis[i] - dis[i - 1]) / dt < MIN_REPORTED_SPEED_MPS
            {
                // GPS 掉点（位移恰好 0），或者小到算出的速度低于真机最慢档：
                // 后者以前漏掉了（只判 `<= 0.0`），0.2m/5s 这种「极小非零」
                // 位移会算出 600 分/公里以上。两类都走真机实测的「几乎静止」档。
                // 兜底档与 `point_json_full` 同一套、只依赖下标 ⇒ 两处一致。
                almost_still_speed_mps(i)
            } else {
                ((dis[i] - dis[i - 1]) / dt).clamp(MIN_REPORTED_SPEED_MPS, MAX_POINT_SPEED_MPS)
            }
        };
        // 与 `point_json_full` 共用 typed 的 `SpeedFields`，两处口径不会分叉（#38）。
        let sp = SpeedFields::from_mps(MetersPerSec(v), MetersPerSec(prev_v));
        prev_v = v;
        item["speed"] = json!(sp.speed_json());
        item["avgSpeed"] = json!(sp.avg_speed_json());
        item["bdS"] = json!(sp.bd_s_json());
    }
}
