#![allow(
    clippy::cast_precision_loss,
    reason = "整数转浮点是距离、像素与计数口径，值域远小于 2^53"
)]
#![allow(
    clippy::cloned_instead_of_copied,
    reason = "元素类型不是 Copy（含 String / Map），copied 编译不过"
)]

//! 生物力学：配速、步频、步幅的非线性耦合。
//!
//! 硬约束：`v = (cadence / 60) · stride`（v: m/s，cadence: 步/分，stride: 米）
//!
//! **这个约束必须始终成立**。早期实现里步频和步数是各自随机生成的，两者与
//! 速度对不上——服务端只要拿 `totalSteps / totalTime` 和 `totalDis / totalTime`
//! 一除就能看出矛盾：步频 192 步/分 × 步幅必然推出的速度，与报文里的配速不符。
//!
//! 步频公式由真实记录回归得到，不是拍脑袋常数。四条样本（配速 5:31 /
//! 6:40 / 7:02 / 8:19）回归出的斜率与截距，拟合误差 ≤2 步/分。

/// 标准正态抽样（Box-Muller）。
///
/// 不引 `rand_distr`：它要额外拉依赖，而这里只需要一个标准正态。
fn normal_sample(rng: &mut impl rand::RngExt) -> f64 {
    let u1 = rng.random::<f64>().max(1e-12);
    let u2 = rng.random::<f64>();
    (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

/// 解析步频回归系数：读不到 / 不合法就用默认值。
fn parse_cad_coeffs(intercept: Option<f64>, slope: Option<f64>) -> (f64, f64) {
    // 值的**语法**校验交给配置层（`parse_cad_coefficient`，非法值在启动时报错）；
    // 这里只挡非有限数——配置也能被程序注入，那条路没有语法校验。
    // 默认 (65.4, 37.4)：2026-12 设备实测标定（见 `gait` 文档），老设备口径
    // 用 PACE_CAD_INTERCEPT=34.4 / PACE_CAD_SLOPE=44.5 恢复。
    let pick = |raw: Option<f64>, default: f64| raw.filter(|v| v.is_finite()).unwrap_or(default);
    (pick(intercept, 65.4), pick(slope, 37.4))
}

/// 步频回归的系数（`cadence = intercept + slope * v`）。
///
/// **默认就是原来那对常数**（34.4 / 44.5，来自 4 条真实记录的回归）⇒
/// 不设环境变量时行为逐字节不变。
///
/// 为什么要能配：回归是**从某个人的 4 条记录**拟合的，而服务端的判定看的是
/// **账号画像**——同一个公式在不同账号身上的「像不像本人」不一样。
/// 某账号自己的真实步频比公式高 5~13% 时，公式生成的步频偏低、步幅就偏长
/// （步幅 = 速度×60/步频），报文的步态与该账号的历史记录对不上。
/// `PACE_CAD_INTERCEPT` / `PACE_CAD_SLOPE` 让部署方按**自己账号的历史**标定。
///
/// ⚠️ **实测更正（2026-11-27）**：某个账号被判「运动数据有问题」的 3 条记录
/// 步幅是 1.06~1.09 m，同账号被判干净的 8 条是 0.911~1.007 m（中间是空的）。
/// 一开始把前者归因到**这个公式**（6'00"/km 时公式确实算出 1.052 m），
/// 但把 `PACE_CAD_INTERCEPT` 按该账号回归值设成 45.3 之后，步幅反而掉到
/// 0.822~0.880 m——**掉出账号的历史区间**，比默认更差 ⇒ 生产上撤掉了这个标定。
///
/// 真正的根因是**轨迹长度**：新版规划器的轨迹跑不满目标距离（3.0 km 的目标
/// 实测 2.66~2.98 km）且含慢速段（<2.0 m/s 走慢跑锚点 179 步/分），
/// 距离短 + 步频高 ⇒ 步幅 0.889~0.961 m，正好落在账号的干净区间里。
/// 产出 1.06~1.09 m 的是**旧版规划器**（轨迹刚好跑满目标距离、全程 ≥2.0 m/s
/// ⇒ 走回归段 ⇒ 步幅 = 公式值）。
///
/// ⇒ 用这两个开关之前先量一量自己账号的步幅分布，别照抄别人的常数。
///
/// 用 `OnceLock` 缓存：热路径（每个轨迹点）读环境变量太贵。
fn cad_coeffs() -> (f64, f64) {
    static COEFFS: std::sync::OnceLock<(f64, f64)> = std::sync::OnceLock::new();
    *COEFFS.get_or_init(|| {
        // 走配置快照：`PACE_CAD_INTERCEPT` / `PACE_CAD_SLOPE` 已登记进配置注册表，
        // 由配置层统一读（env 与 config.toml 都支持，且非法值在启动时就报错）。
        let cfg = crate::config::global();
        parse_cad_coeffs(cfg.run.cad_intercept, cfg.run.cad_slope)
    })
}

/// 步态：步频与步幅。
#[derive(Clone, Copy, Debug)]
pub struct Gait {
    /// 每分钟落步次数。
    pub cadence: f64,
    /// 一步跨出的长度（米）。
    pub stride: f64,
}

/// 按当前速度与疲劳系数推出步态组合，恒等式 `v = cadence/60 * stride` 必须成立。
///
/// 步频公式来自真实记录的线性回归：`cadence = intercept + slope * v`。
///
/// **当前默认系数（65.4 / 37.4）来自 2026-12 设备的实测标定**（fork 重标），
/// 过一次（9'50"/km 处 129 步/分、步幅 0.79m）：
///
/// | 配速 | 实测（截图） | 公式预测 |
/// |------|---------|---------|
/// | 9'50"/km (1.70 m/s) | 129 | 129 |
/// | 全场最小 (≈0.9 m/s) | 106 | 99 |
/// | 全场最大 (≈4.0 m/s 冲刺) | 220 | 215 |
///
/// 旧默认（34.4 / 44.5）来自另一台设备的 4 条记录（2.0 m/s → 125），
/// 在 1.7 m/s 只给出 110 步/分、步幅被等式推到 0.93m——与 2026-12 设备的
/// 129 / 0.79m 明显不符。两台设备的计步口径不同，按新设备重标；
/// 老设备的口径仍可用 `PACE_CAD_INTERCEPT=34.4` / `PACE_CAD_SLOPE=44.5` 恢复。
///
/// 全程一个统一公式，不再分「回归段 / 慢速段」：真机在走跑交替的全 speeds
/// 区间里步频都跟速度线性走，步幅由等式 `v = cadence/60 × stride` 反解；
/// 步幅越界（<0.5m 慢走 / >1.7m 冲刺）时反解步频保持等式成立——慢走段
/// 步频因此自然下降（计步器口径：慢走少计步、步幅不缩到厘米级）。
pub const GAIT_REGRESSION_FLOOR_MPS: f64 = 2.0;

/// 按速度（m/s）和疲劳度（0~1）给出步频与步幅；恒等式始终成立。
#[must_use]
pub fn gait(v: f64, fatigue: f64) -> Gait {
    let (intercept, slope) = cad_coeffs();
    let target_cad = (intercept + slope * v) * (1.0 - 0.05 * fatigue);
    let mut cadence = target_cad.clamp(100.0, 210.0);
    let mut stride = if cadence > 0.0 {
        v * 60.0 / cadence
    } else {
        0.0
    };

    // 步幅越界时反解步频，保持等式成立。下界 0.5m 同时承担「慢走计步
    // 口径」：0.9 m/s 以下步幅按 0.5m 封底，步频随速度线性掉（真机
    // 慢走段步频显示 106+、步幅 ≥0.54m，正是这个形态）。
    if stride > 1.7 || stride < 0.5 {
        stride = stride.clamp(0.5, 1.7);
        cadence = (v * 60.0 / stride).max(30.0);
    }
    Gait { cadence, stride }
}

/// 由速度与疲劳度取步幅（米）。
#[must_use]
pub fn stride_for(v: f64, fatigue: f64) -> f64 {
    gait(v, fatigue).stride
}

/// 由速度与步幅反解步频（步/分）。
#[must_use]
pub fn cadence_for(v: f64, stride: f64) -> f64 {
    (60.0 * v / stride.max(1e-6)).clamp(110.0, 220.0)
}

/// 由步频与步幅计算速度（m/s）。
#[must_use]
pub fn speed_from(cadence: f64, stride: f64) -> f64 {
    (cadence / 60.0) * stride
}

/// 疲劳度（0..0.6）：已跑 0.5km 后开始线性抬升，封顶 0.6。
#[must_use]
pub fn fatigue_from_km(km: f64) -> f64 {
    if km <= 0.5 {
        0.0
    } else {
        ((km - 0.5) * 1.5).min(0.6)
    }
}

/// 步频的 OU（Ornstein-Uhlenbeck）均值回归序列。
///
/// ```text
/// c_{t+1} = c_t + θ(target_t − c_t)·Δt + σ·√Δt·Z,   Z ~ N(0,1)
/// ```
///
/// 为什么不用均匀随机抖动：真实步频有**惯性**——既不会逐点乱跳，也不会
/// 一直贴在均值上，而是带着自相关地向目标回归。OU 过程正好描述这个，
/// 均匀随机数做不到（相邻点独立，序列看起来像白噪声）。
#[must_use]
pub fn ou_cadence_series(
    cad_targets: &[f64],
    dts: &[f64],
    seed: u64,
    reversion: f64,
    volatility: f64,
    floor: f64,
    ceil: f64,
) -> Vec<f64> {
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    let mut rng = StdRng::seed_from_u64(seed);
    let mut series = Vec::with_capacity(cad_targets.len());
    let mut c = cad_targets.first().copied().unwrap_or(150.0);

    for (i, &target) in cad_targets.iter().enumerate() {
        let dt = dts.get(i).copied().unwrap_or(1.0);
        c += reversion * (target - c) * dt + volatility * dt.sqrt() * normal_sample(&mut rng);
        c = c.clamp(floor, ceil);
        series.push(c);
    }
    series
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 步频必须匹配真实记录（2026-12 设备标定），而不是旧的 `150 + 12v`。
    #[test]
    fn cadence_matches_real_records() {
        for (pace_s, want) in [
            (590.0, 129.0), // 9'50"/km：2026-12 真机截图均值 129、步幅 0.79m
            (500.0, 140.0), // 65.4 + 37.4×2.0 = 140.2
            (331.0, 178.0), // 5'31"/km：65.4 + 37.4×3.02 = 178.2
        ] {
            let v = 1000.0 / pace_s;
            let g = gait(v, 0.0);
            assert!(
                (g.cadence - want).abs() <= 3.0,
                "配速 {pace_s:.0}s/km 步频 {:.0} 偏离实测 {want} 超过 3 步",
                g.cadence
            );
            assert!(
                (0.60..=1.30).contains(&g.stride),
                "配速 {pace_s:.0}s/km 步幅 {:.2}m 超出真实跑者区间",
                g.stride
            );
        }
    }

    /// 慢走口径（v < 1.0）：步幅 0.5m 封底、步频随速度下降（0.5 m/s → 60
    /// 步/分一带，真机慢走段步幅 ≥0.54m 且从不出现厘米级步幅）；
    /// 等式恒成立，且在 1.0 处与回归段连续。
    #[test]
    fn walk_cadence_scales_down_below_one_mps() {
        let g = gait(0.5, 0.0);
        assert!(
            (50.0..=70.0).contains(&g.cadence),
            "0.5 m/s 慢走步频 {:.1}，应落在 60 一带（步幅 0.5m 封底反解）",
            g.cadence
        );
        assert!(
            (0.49..=0.51).contains(&g.stride),
            "0.5 m/s 慢走步幅 {:.3}，应封在 0.5m",
            g.stride
        );
        assert!(
            ((g.cadence / 60.0) * g.stride - 0.5).abs() < 1e-6,
            "等式被破坏：{:.4} ≠ 0.5",
            (g.cadence / 60.0) * g.stride
        );
        // 连续性：0.999 与 1.001 的步频差不超过 1 步
        let lo = gait(0.999, 0.0).cadence;
        let hi = gait(1.001, 0.0).cadence;
        assert!(
            (lo - hi).abs() < 1.0,
            "1.0 处步频不连续：{lo:.1} vs {hi:.1}"
        );
        // 新标定锚点：9'50"/km（1.70 m/s）实测 129 步/分、步幅 0.79m
        let jog = gait(1.70, 0.0);
        assert!(
            (126.0..=132.0).contains(&jog.cadence),
            "1.70 m/s 步频 {:.1} 偏离 129 锚点（2026-12 设备实测）",
            jog.cadence
        );
        assert!(
            (0.76..=0.82).contains(&jog.stride),
            "1.70 m/s 步幅 {:.3}m 偏离 0.79m 锚点",
            jog.stride
        );
    }

    /// 等式约束必须始终成立，否则服务端一除就露馅。
    #[test]
    fn identity_always_holds() {
        for v in [1.5, 2.0, 2.5, 3.0, 3.5, 4.0] {
            for fatigue in [0.0, 0.5, 1.0] {
                let g = gait(v, fatigue);
                let back = g.cadence / 60.0 * g.stride;
                assert!(
                    (back - v).abs() < 1e-9,
                    "v={v} fatigue={fatigue} 重建速度 {back} 不符"
                );
            }
        }
    }

    /// **默认系数锁定**：`PACE_CAD_*` 没设时就是 65.4 / 37.4（2026-12 设备标定）。
    #[test]
    fn default_coefficients_are_unchanged() {
        let (intercept, slope) = parse_cad_coeffs(None, None);
        assert_eq!(intercept, 65.4);
        assert_eq!(slope, 37.4);
        // 非有限数也回落到默认（配置层会先挡掉语法非法值，这条是程序注入路径的兜底）。
        assert_eq!(
            parse_cad_coeffs(Some(f64::NAN), Some(f64::INFINITY)),
            (65.4, 37.4)
        );
    }

    /// 配了系数就用它：步频变高 ⇒ 步幅变短（步幅 = 速度×60/步频）。
    #[test]
    fn coefficients_can_be_overridden() {
        let (intercept, slope) = parse_cad_coeffs(Some(85.0), Some(44.5));
        assert_eq!(intercept, 85.0);
        assert_eq!(slope, 44.5);
        // 默认公式在 2.78 m/s 给 169.3 步/分（步幅 0.985m）；
        // 标定后 208.7 步/分 ⇒ 步幅 0.799m。
        let default_cad = 65.4 + 37.4 * 2.78;
        let calibrated_cad = intercept + slope * 2.78;
        assert!(calibrated_cad > default_cad);
        assert!(2.78 * 60.0 / calibrated_cad < 2.78 * 60.0 / default_cad);
    }

    #[test]
    fn gait_stays_in_envelope() {
        for v in [1.9f64, 2.5, 3.5, 5.0, 6.3] {
            for fat in [0.0f64, 0.3, 0.6] {
                let g = gait(v, fat);
                assert!((0.5..=1.7).contains(&g.stride), "stride={}", g.stride);
                assert!((110.0..=230.0).contains(&g.cadence), "cad={}", g.cadence);
                assert!((speed_from(g.cadence, g.stride) - v).abs() < 1e-6);
            }
        }
    }

    /// 慢速走跑段的口径：步幅 0.5m 封底（计步器慢走少计步的显示口径），
    /// 步频随速度线性下降。9'50" 锚点（1.70 m/s → 129 / 0.79m）不受影响。
    #[test]
    fn slow_jog_matches_real_anchor() {
        let g = gait(1000.0 / 720.0, 0.0); // 12:00/km = 1.39 m/s
        assert!(
            (112.0..=122.0).contains(&g.cadence),
            "12:00/km 步频 {:.1} 应在 117 一带（2026-12 设备标定）",
            g.cadence
        );
        assert!(
            (0.68..=0.74).contains(&g.stride),
            "12:00/km 步幅 {:.3}m 应在 0.71 一带",
            g.stride
        );
        // 等式：步频×步幅必须能还原速度
        let back = g.cadence / 60.0 * g.stride;
        assert!((back - 1000.0 / 720.0).abs() < 1e-9, "等式被破坏：{back}");
    }

    /// 慢走口径：0.45 m/s 时步幅封在 0.5m、步频随之下降（真机慢走段
    /// 步幅 ≥0.54m、从不出现厘米级步幅）。
    #[test]
    fn walk_stride_floor_holds() {
        let g = gait(0.45, 0.0);
        assert!(
            (0.49..=0.51).contains(&g.stride),
            "慢走步幅 {:.3} 应封在 0.5m",
            g.stride
        );
        assert!(
            (40.0..=70.0).contains(&g.cadence),
            "慢走步频 {:.1} 应随速度下降",
            g.cadence
        );
        assert!(
            ((g.cadence / 60.0) * g.stride - 0.45).abs() < 1e-6,
            "等式被破坏"
        );
    }

    #[test]
    fn ou_series_is_bounded_and_deterministic() {
        let n = 200;
        let targets: Vec<f64> = (0..n).map(|i| 170.0 + 0.1 * i as f64).collect();
        let dts = vec![5.0; n];
        let a = ou_cadence_series(&targets, &dts, 42, 0.25, 0.5, 110.0, 220.0);
        assert_eq!(a.len(), n);
        for c in &a {
            assert!((110.0..=220.0).contains(c), "cadence={c}");
        }
        let b = ou_cadence_series(&targets, &dts, 42, 0.25, 0.5, 110.0, 220.0);
        assert_eq!(a, b, "同种子必须同结果");
    }

    /// OU 序列必须有自相关：相邻点差值的方差应远小于白噪声。
    #[test]
    fn ou_is_not_white_noise() {
        let n = 300;
        let targets = vec![160.0; n];
        let dts = vec![10.0; n];
        let s = ou_cadence_series(&targets, &dts, 7, 0.12, 0.8, 100.0, 220.0);
        let diffs: Vec<f64> = s.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
        let mean_diff = diffs.iter().sum::<f64>() / diffs.len() as f64;
        let spread =
            s.iter().cloned().fold(f64::MIN, f64::max) - s.iter().cloned().fold(f64::MAX, f64::min);
        assert!(
            mean_diff < spread * 0.5,
            "相邻差值 {mean_diff:.3} 相对整体波动 {spread:.3} 过大，不像均值回归"
        );
    }

    #[test]
    fn fatigue_is_monotonic_and_capped() {
        assert_eq!(fatigue_from_km(0.4), 0.0);
        assert!(fatigue_from_km(1.0) > 0.0);
        assert_eq!(fatigue_from_km(5.0), 0.6);
        // 上限 0.6 在 0.9km 处就到（(0.9-0.5)*1.5 = 0.6），
        // 所以要在到达上限之前比单调性
        assert!(fatigue_from_km(0.8) > fatigue_from_km(0.6));
        assert_eq!(fatigue_from_km(0.9), 0.6);
    }
}
