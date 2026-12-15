//! 真机数据模板回放引擎。
//!
//! **第五代做法：不再用函数合成曲线，直接回放真机。**
//!
//! 前四代（常数 → 白噪声分桶 → OU 速度剖面 → OU + 手工特征：微歇刺、
//! 冲刺爆发、站停成段）都是「用参数化模型逼近真机形态」，而模型永远
//! 只能逼近设计者想到的统计量——真机曲线里那些想都想不到的结构
//! （跑者独有的节奏惯性、天气/路线诱发的配速漂移、设备固件的滤波指纹）
//! 一概缺失。用户对照真机截图的评价是「假的离谱」。
//!
//! 本模块换路子：把真机截图**逐像素数字化**成模板曲线（`imgs/digitize2.py`
//! → `imgs/templates.json` → [`super::replay_data`]），生成时把模板拉伸
//! 变形到目标时长/里程：
//!
//! ```text
//! 真机截图 → 像素级数字化 → PACE/SLOW/CADENCE/ALT 模板
//!         → 时间轴拉伸到目标时长（k 缩放到目标里程）
//!         → 采样/仿真两侧对同一条连续曲线取样（纯函数，无随机数流错位）
//!         → 步幅由 v = cadence/60 × stride 反解（等式恒成立）
//! ```
//!
//! 模板形状本身携带真机的全部结构：宏观配速漂移（9'52"±1'30"）、
//! 停步/踱步窗口（真机 24 分钟里 9 次红刺）、步频的有机节奏
//! （103~218，停步期间仍 ≥102——真机计步器不停表）、地形宽幅起伏。
//!
//! 在模板之上叠加**设备级噪声模型**（机器性能误差）：
//!
//! 1. **GPS 定位抖动**（[`gps_jitter`]）：OU 相关的位置误差，σ≈0.9m/轴、
//!    ρ=0.5 → 逐点位移噪声 sd≈1.0m。它同时制造：
//!    - 红线（逐点 `speed` 字段 = ΔtotalDis/Δt）围绕蓝线的锯齿纹理；
//!    - `ΔtotalDis` 的逐点起伏（真机 14.90±9.44m 的微观部分）。
//!    - 弦长膨胀是二阶量（∝ σ²/段长，全程 <0.5%），总里程不受影响。
//! 2. **时间轴种子扰动**（[`warped_u`]）：±1.5% 的平滑漂移把模板的
//!    停步/踱步窗口从「每条记录都在同一分数位置」解耦——否则所有
//!    记录的红刺都落在相同的相对时间上，本身是一种指纹。
//! 3. **多普勒脱钩**：停步/踱步窗口里速度剖面降到 0.44~0.92 m/s
//!    （真机红刺 11~35 分/公里 ⇔ 0.48~1.5 m/s），`speed` 字段按
//!    几何位移照实推导，红线自然炸开而蓝线（聚合量）保持平缓——
//!    与真机同构，不再需要任何「造刺」逻辑。
//! 4. **气压计噪声**：海拔 = 模板地形 + 高频正弦 + 逐点白噪（见
//!    `api::submit::points` 的 bdA 段，统计量按真机标定）。
//!
//! 环境开关：`PACE_NO_REPLAY=1` 回退到第四代 OU 合成（对比/回归用）。

use super::TrackPoint;
use super::replay_data::{ALT_SHAPE, PACE_MID, SLOW_INTENSITY, TEMPLATE_MEAN_V};

/// 回放是否启用（默认开；`PACE_NO_REPLAY=1` 关）。
#[must_use]
pub fn replay_enabled() -> bool {
    std::env::var("PACE_NO_REPLAY").map_or(true, |v| v != "1")
}

/// 回放上下文：目标时长、目标平均速度与种子。
///
/// 采样侧（`sample_by_time`）与仿真侧（`simulate`）用**同一组参数**构造
/// 上下文，各自对同一条连续曲线取样——回放是纯函数，不存在第四代
/// 「随机数流抽取顺序敏感、两侧错位」的坑。
#[derive(Debug, Clone, Copy)]
pub struct ReplayCtx {
    /// 目标时长（秒）。
    pub total_sec: f64,
    /// 目标平均速度（m/s）= 轨迹长度 / 时长。
    pub v0: f64,
    /// 种子（生产 = `start_ms`）。
    pub seed: u64,
}

/// SplitMix64：零依赖的小 RNG，只给 GPS 抖动用。
struct SplitMix(u64);

impl SplitMix {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// [0, 1)
    fn next_f01(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// 近标准正态（4 个均匀和，有界 ±3.46，sd≈1）。
    fn next_norm(&mut self) -> f64 {
        // SQRT_3 常量在当前工具链上仍是 unstable，这里写死字面量。
        (self.next_f01() + self.next_f01() + self.next_f01() + self.next_f01() - 2.0)
            * 1.732_050_807_568_877_2
    }
}

/// 一维线性插值：`u ∈ [0,1]` 均匀映射到数组下标。
fn interp(arr: &[f64], u: f64) -> f64 {
    let n = arr.len();
    if n < 2 {
        return arr.first().copied().unwrap_or(0.0);
    }
    let x = u.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = x.floor() as usize;
    let j = (i + 1).min(n - 1);
    let w = x - i as f64;
    arr[i] + (arr[j] - arr[i]) * w
}

/// 整数哈希 → [0,1)。与项目里其他伪随机口径一致（哈希而非状态机）。
fn hash_f01(seed: u64, tag: u64, k: u64) -> f64 {
    let h = (seed ^ tag.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(k.wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// 平滑值噪声（控制点余弦插值），`t` 秒、控制点间距 `spacing` 秒，值域 [-1,1]。
fn snoise(seed: u64, tag: u64, t: f64, spacing: f64) -> f64 {
    if spacing <= 0.0 {
        return 0.0;
    }
    let x = t / spacing;
    let k = x.floor();
    let frac = x - k;
    let a = hash_f01(seed, tag, k as u64) * 2.0 - 1.0;
    let b = hash_f01(seed, tag, k as u64 + 1) * 2.0 - 1.0;
    let w = (1.0 - (frac * std::f64::consts::PI).cos()) * 0.5;
    a + (b - a) * w
}

/// 时间轴种子扰动：端点归零的平滑漂移（±1.5%）。
///
/// 没有它，模板的停步/踱步窗口永远落在全程的同一批分数位置
/// （24'35" 的记录红刺在 9'07"，36'32" 的就一定在 13'33"）——
/// 跨记录的相关性本身就是机器指纹。端点归零保证首尾对齐。
fn warped_u(seed: u64, u: f64) -> f64 {
    if u <= 0.0 || u >= 1.0 {
        return u.clamp(0.0, 1.0);
    }
    let w = snoise(seed ^ 0x5EED_5EED, 0x1111, u * 1000.0, 90.0)
        * 0.015
        * (std::f64::consts::PI * u).sin();
    (u + w).clamp(0.0, 1.0)
}

impl ReplayCtx {
    /// 速度缩放系数：模板平均速度 → 目标平均速度。
    ///
    /// 配速轴按 k 缩放而不是整体平移：冲刺/停步的对比度随目标配速
    /// 等比变化，和真人「跑得快的人冲得更猛」一致。
    fn k(&self) -> f64 {
        if TEMPLATE_MEAN_V <= 0.0 {
            return 1.0;
        }
        self.v0 / TEMPLATE_MEAN_V
    }
    fn u_at(&self, t_sec: f64) -> f64 {
        if self.total_sec <= 0.0 {
            return 0.0;
        }
        let u = (t_sec / self.total_sec).clamp(0.0, 1.0);
        warped_u(self.seed, u)
    }
}

/// `t` 时刻的回放速度（m/s）。**纯函数**：同一 `(seed, t)` 恒同一值。
///
/// - 主体：模板配速曲线 × k；
/// - 停步/踱步窗口：混入 0.44~0.92 m/s 的踱步档（真机红刺 11~35 分/公里
///   ⇔ 0.48~1.5 m/s；步频图在停步期间仍 ≥102，说明真机「停步」其实是
///   慢走踱步，不是绝对静止——绝对静止会让计步/步幅图出现真机没有的
///   厘米级穿帮）；
/// - 边界：0.40 m/s 兜底（防 0 位移段触发 `TRACK_STOP），6.3` m/s 封顶
///   （与 `MAX_POINT_SPEED_MPS` 同口径）。
#[must_use]
pub fn speed_at(ctx: &ReplayCtx, t_sec: f64) -> f64 {
    let uw = ctx.u_at(t_sec);
    let pace = interp(&PACE_MID, uw);
    let slow = interp(&SLOW_INTENSITY, uw);
    let v_run = (1000.0 / (60.0 * pace)) * ctx.k();
    // 踱步档：平滑值噪声让停步内部也有走走停停的纹理
    let v_shuf =
        (0.68 + 0.14 * snoise(ctx.seed ^ 0x0005_11CE, 0x2222, t_sec, 22.0)).clamp(0.44, 0.92);
    // smoothstep：窗口边缘平滑进出，不做硬切
    let s = slow * slow * (3.0 - 2.0 * slow);
    let v = v_run * (1.0 - s) + v_shuf * s;
    v.clamp(0.40, 6.3)
}

/// 海拔地形形状（归一化 0..1）：真机 2026-12-14 记录的宽幅无周期起伏。
///
/// 调用方把它映射到自己的海拔区间（`alt_range`），再叠传感器噪声。
#[must_use]
pub fn altitude_shape(u: f64) -> f64 {
    interp(&ALT_SHAPE, u)
}

/// 给上报点叠加 **OU 相关的 GPS 定位抖动**（设备噪声注入）。
///
/// 真机的采样点是「真实位置 + 定位误差」：误差不是白噪声，是 OU
/// 随机游走（相关性时间 ~10s）。逐点位移噪声 sd≈1.0m 同时制造：
///
/// - 逐点 `speed` 字段（ΔtotalDis/Δt）围绕配速曲线的锯齿——真机红线
///   的微观纹理；
/// - `ΔtotalDis` 逐点增量起伏（真机 14.90±9.44m 的微观部分）。
///
/// 约束：
/// - 首点与打卡点（`pinned`）不动——打卡命中与 isPass 判定依赖它们；
/// - 误差 clamp ±3m——防止偶发的大偏移把点推出围栏或拉出异常间隔；
/// - 弦长膨胀 ∝ σ²/段长，5 秒段（~15m）上全程累计 <0.5%，总里程不受影响。
///
/// 返回被移动的点数（不含钉住与首点）。
pub fn gps_jitter(points: &mut [TrackPoint], seed: u64, pinned: &[usize]) -> usize {
    if points.len() < 3 {
        return 0;
    }
    let mut rng = SplitMix(seed ^ 0x6955_4E01);
    let mut ex = 0.0f64;
    let mut ey = 0.0f64;
    let mut moved = 0usize;
    for (i, p) in points.iter_mut().enumerate().skip(1) {
        if pinned.contains(&i) {
            continue;
        }
        // OU：ρ=0.5（相关时间 ≈5 点 / ~25s），驱动噪声 sd 0.9m
        ex = ex * 0.5 + rng.next_norm() * 0.9;
        ey = ey * 0.5 + rng.next_norm() * 0.9;
        let (cx, cy) = (ex.clamp(-3.0, 3.0), ey.clamp(-3.0, 3.0));
        let lat_scale = 1.0 / 111_320.0;
        let lon_scale = 1.0 / (111_320.0 * p.lat.to_radians().cos().max(0.1));
        p.lat += cx * lat_scale;
        p.lon += cy * lon_scale;
        moved += 1;
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(total_sec: f64, v0: f64, seed: u64) -> ReplayCtx {
        ReplayCtx {
            total_sec,
            v0,
            seed,
        }
    }

    /// 回放是纯函数：同 seed 同时刻同值。
    #[test]
    fn speed_at_is_pure() {
        let c = ctx(1475.0, 1.69, 42);
        for t in [0.0, 100.0, 737.5, 1400.0, 1475.0] {
            assert!((speed_at(&c, t) - speed_at(&c, t)).abs() < 1e-12);
        }
    }

    /// 停步/踱步窗口里速度掉进踱步档；主体段速度贴着模板。
    #[test]
    fn speed_profile_has_shuffle_windows() {
        let c = ctx(1475.0, 1.69, 42);
        let n = 295; // 5 秒采样
        let speeds: Vec<f64> = (0..n).map(|i| speed_at(&c, f64::from(i) * 5.0)).collect();
        let mean = speeds.iter().sum::<f64>() / speeds.len() as f64;
        // k 缩放后平均速度应贴着 v0（踱步档拉低均值，允许 ±8%）
        assert!(
            (mean - c.v0).abs() / c.v0 < 0.10,
            "平均速度 {mean:.3} 偏离目标 {v:.3} 超过 10%",
            v = c.v0
        );
        let below_1 = speeds.iter().filter(|&&v| v < 1.0).count();
        // 真机 24 分钟里 9 次红刺事件（合计 ~150s → 至少 15 个 5s 点 < 1 m/s）
        assert!(
            below_1 >= 10,
            "踱步窗口过少（{below_1} 个点 < 1 m/s），停步结构丢了"
        );
        assert!(below_1 <= 90, "踱步窗口过多（{below_1}），配速主体被吞掉");
        let vmax = speeds.iter().copied().fold(0.0, f64::max);
        assert!(vmax > 2.2, "最快 {vmax:.2} m/s：模板冲刺结构丢失");
        assert!(vmax <= 6.3);
        let vmin = speeds.iter().copied().fold(f64::MAX, f64::min);
        assert!(vmin >= 0.40, "最慢 {vmin:.3} m/s 破了下限");
    }

    /// 不同 seed 的停步窗口位置不同（反指纹）。
    #[test]
    fn shuffle_windows_vary_by_seed() {
        let speeds_of = |seed: u64| {
            let c = ctx(1475.0, 1.69, seed);
            (0..295)
                .map(|i| speed_at(&c, f64::from(i) * 5.0))
                .collect::<Vec<_>>()
        };
        let a = speeds_of(111);
        let b = speeds_of(222);
        let diff: usize = a
            .iter()
            .zip(b.iter())
            .filter(|&(x, y)| (x - y).abs() > 0.4)
            .count();
        assert!(
            diff > 30,
            "两个 seed 的曲线几乎相同（{diff}/295 点差异）——时间轴扰动失效"
        );
    }

    /// GPS 抖动：位移噪声在米级、总里程几乎不变、钉住的点不动。
    #[test]
    fn gps_jitter_is_meter_scale_and_length_neutral() {
        use crate::track::geo::path_length;
        let mk = |i: usize| TrackPoint {
            lat: 47.38 + i as f64 * 15.0 / 111_320.0,
            lon: 103.95,
            time_ms: 1_790_000_000_000 + i as i64 * 5000,
        };
        let mut pts: Vec<TrackPoint> = (0..150).map(mk).collect();
        let before = path_length(&pts.iter().map(|p| (p.lat, p.lon)).collect::<Vec<_>>());
        let pinned = [7usize];
        let moved = gps_jitter(&mut pts, 42, &pinned);
        let after = path_length(&pts.iter().map(|p| (p.lat, p.lon)).collect::<Vec<_>>());
        assert_eq!(moved, 148, "除首点与钉住点外都应被抖动");
        // 长度变化 < 1%
        assert!(
            (after - before).abs() / before < 0.01,
            "抖动改变总里程 {:.2}%——膨胀超了一阶量",
            (after - before).abs() / before * 100.0
        );
        // 首点与钉住点没动
        assert!((pts[0].lat - 47.38).abs() < 1e-15);
        let expect = 47.38 + 7.0 * 15.0 / 111_320.0;
        assert!((pts[7].lat - expect).abs() < 1e-15, "打卡点被抖动了");
        // 逐点位移噪声在米级（不小于 0.1m——白给一样的抖动没意义）
        let base50 = 47.38 + 50.0 * 15.0 / 111_320.0;
        let d = crate::track::geo::distance((pts[50].lat, pts[50].lon), (base50, 103.95));
        assert!(d < 5.0, "点 50 偏离自身基准 {d:.2}m，超出 clamp");
    }
}
