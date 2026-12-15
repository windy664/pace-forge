#![allow(
    clippy::cast_possible_truncation,
    reason = "浮点取整与窄化发生在坐标、像素和桶下标上，输入已由 1e4 级尺寸与 ±180° 坐标界定"
)]
#![allow(
    clippy::cast_precision_loss,
    reason = "整数转浮点是距离、像素与计数口径，值域远小于 2^53"
)]
#![allow(
    clippy::cast_sign_loss,
    reason = "先转无符号的都是长度、计数与时间差，负数在此前已过滤"
)]
#![allow(
    clippy::cloned_instead_of_copied,
    reason = "元素类型不是 Copy（含 String / Map），copied 编译不过"
)]
#![allow(
    clippy::many_single_char_names,
    reason = "这里就是数学公式，单字母是行内记号"
)]

//! 运动学速度剖面：OU 配速 + 弯道预判刹车。
//!
//! 与「逐点硬限速」的区别：真人不会在入弯瞬间才减速，而是在**进入弯道前**
//! 就以有限制动减速度（约 1.5 m/s²）开始收速。这里对每个弧长点向后看
//! `lookahead_m` 范围内的曲率限速，施加 `v_now² ≤ v_corner² + 2·b·d`
//! 的可刹停约束，得到平滑且带预判的速度剖面。
//!
//! 为什么这比「随机抖动」强：服务端拿得到 `speedPerTenSec` 的全部数据，
//! 只要统计一下每桶速度的分布就能区分两类轨迹——
//!
//! - 均匀随机数：相邻桶互相独立，自相关接近 0，像白噪声
//! - OU 过程：带惯性地向目标回归，自相关显著（真人特征）
//!
//! 再加上弯道减速，直道快、弯道慢的节奏也会自然出现在数据里。
//!
//! 曲率由三点法现场计算，速度剖面基于 OU 过程。

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

use super::geo::{M_PER_DEG_LAT, distance, m_per_deg_lng};

/// 标准正态抽样（Box-Muller）。
///
/// 不引 `rand_distr`：它要额外拉依赖，而这里只需要一个标准正态。
fn normal_sample(rng: &mut impl rand::RngExt) -> f64 {
    let u1 = rng.random::<f64>().max(1e-12);
    let u2 = rng.random::<f64>();
    (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

/// 运动学参数。
#[derive(Clone, Copy, Debug)]
pub struct KinParams {
    /// 弯道向心加速度上限（m/s²），压住入弯速度。
    pub a_c_max: f64,
    /// 收速时的最大制动减速度（m/s²），取人体舒适斜率。
    pub brake_max: f64,
    /// 入弯前向远处探多少米来预判限速。
    pub lookahead_m: f64,
    /// 起步热身秒数：速度从 0.85× 匀加速爬到巡航。
    pub warmup_s: f64,
    /// OU 回归速率 θ，数值越小惯性越长。
    pub theta: f64,
    /// OU 噪声强度 σ（m/s/√s）。
    pub sigma: f64,
    /// 终点冲刺：最后这一段距离（米）开始提速，0 表示不冲刺。
    ///
    /// 真实跑者最后 100~200m 会提起速来，全程配速完全均匀反而不自然。
    pub kick_m: f64,
    /// 冲刺时相对巡航速度的提升幅度（0.12 = 快 12%）。
    pub kick_gain: f64,
    /// 步行深谷开关（0 = 关，默认；>0 时作为增益系数）。
    ///
    /// >0 时在途中塞 1~2 段**连续步行采样**（8~16 个点、谷底 0.45~0.72 m/s，
    /// > 带进出坡道）。App 配速图上这是一段 23~37 分/公里的**宽谷**，与真机
    /// > 「走跑交替」的深谷同形——图一（真机户外跑）的 27'~36' 深谷就是这个
    /// > 形态，而原先只有孤立的 0.06 m/s 单点，图上是一根细刺。
    ///
    /// 必须由调用方按跑法 gating：计分跑（服务端规则给配速区间）必须关——
    /// 谷底配速远低于规则下限，那段里程不计入有效里程；户外跑没有配速
    /// 规则，开着才像真人（真机户外跑从不缺这种谷）。
    ///
    /// 深谷还有第二个作用：把配速图纵轴撑到 30+ 分/公里。真机靠的是
    /// 「走一段」的桶级深谷；原先的 0.06 m/s 单点靠 retime 拉成 80+ 秒
    /// 才等效，但那会让步数凭空多出几百步（见 `simulate` 的近静止缩放）。
    pub walk_gain: f64,
}

impl Default for KinParams {
    fn default() -> Self {
        Self {
            a_c_max: 4.0,
            brake_max: 1.5,
            lookahead_m: 40.0,
            warmup_s: 20.0,
            // θ / σ 这一对要**同时**满足两个真机统计量，只对上一个就会出洋相：
            //
            // 注意要拟合的是**主体**（跑起来的那 85 个点），不是含起步窗口
            // 的全量：真机全量 sd 1.94 是被前 18 个 v=0 的点撑大的，主体
            // （v≥1）只有 均值 3.88、sd 1.20、相邻差 0.79。
            //
            //   ① 主体离散度    σ²/(2θ) = 1.20²
            //   ② 相邻跳变      σ·√5   = 0.79   →  σ = 0.353
            //   → θ = σ²/(2·1.2²) = 0.0432，相关时间 1/θ ≈ 23 秒。
            //
            // 拿全量 sd 去拟合会得到一个宽一倍的 σ，主体被撑成「每 5 秒
            // 大跳一次」，在配速图上就是密不透风的锯齿（真机是平缓漂移）。
            //
            // 早先是 θ=0.05 / σ=1.10：ΔtotalDis 的标准差确实对上了（9.41 vs
            // 真机 9.44），但那是拿「每 5 秒大跳一次」换来的——相邻差 2.46 m/s，
            // 是正常人的 3.2 倍，于是在 App 的配速图上表现为全程锯齿（5' 和
            // 48' 之间来回跳），而真机是平缓漂移 + 偶发几个极慢点。
            // 只对分布、不对时序，就是「数字对了但图不像人跑」。
            theta: 0.043,
            sigma: 0.353,
            kick_m: 150.0,
            kick_gain: 0.12,
            // 默认关：保持历史行为逐字节不变（计分跑本来也不该开）。
            // 户外跑/自由跑由调用方按「无规则配速区间」置 1.0。
            walk_gain: 0.0,
        }
    }
}

/// 弯道限速：由向心加速度上限反解 `v = sqrt(a_c / κ)`。
#[must_use]
pub fn turn_speed_limit(a_c_max: f64, curvature: f64) -> f64 {
    if curvature <= 1e-9 {
        f64::INFINITY
    } else {
        (a_c_max / curvature).sqrt()
    }
}

/// 三点法的曲率（1/米）。
///
/// 平面近似：把经纬度按等距圆柱投影换算成米，再算转角除以平均边长。
fn curvature_at(a: (f64, f64), b: (f64, f64), c: (f64, f64), mid_lat: f64) -> f64 {
    // 必须取「沿运动方向」的两条边：a→b 和 b→c。
    // 早先取的是 b→a 和 b→c（都从 b 出发），直线上两者方向相反，
    // atan2 会给出 π 而不是 0，于是直线被算成超急弯。
    let (x1, y1) = (
        (b.1 - a.1) * m_per_deg_lng(mid_lat),
        (b.0 - a.0) * M_PER_DEG_LAT,
    );
    let (x2, y2) = (
        (c.1 - b.1) * m_per_deg_lng(mid_lat),
        (c.0 - b.0) * M_PER_DEG_LAT,
    );
    // 两条边的夹角
    let len1 = (x1 * x1 + y1 * y1).sqrt();
    let len2 = (x2 * x2 + y2 * y2).sqrt();
    if len1 < 1e-9 || len2 < 1e-9 {
        return 0.0;
    }
    let cross = (x1 * y2 - y1 * x2).abs();
    let dot = x1 * x2 + y1 * y2;
    let angle = cross.atan2(dot);
    // 曲率 ≈ 转角 / 平均边长
    angle / f64::midpoint(len1, len2)
}

/// 轨迹的逐点累计弧长与曲率。
#[must_use]
pub fn arc_and_curvature(points: &[(f64, f64)]) -> (Vec<f64>, Vec<f64>) {
    let n = points.len();
    let mut s = Vec::with_capacity(n);
    let mut k = vec![0.0; n];
    if n == 0 {
        return (s, k);
    }
    s.push(0.0);
    for i in 1..n {
        s.push(s[i - 1] + distance(points[i - 1], points[i]));
    }
    if n >= 3 {
        for i in 1..n - 1 {
            let mid_lat = points[i].0;
            k[i] = curvature_at(points[i - 1], points[i], points[i + 1], mid_lat);
        }
        // 端点沿用相邻值
        k[0] = k[1];
        k[n - 1] = k[n - 2];
    }
    (s, k)
}

/// 从弧长 `s0` 出发，在 lookahead 内取最小的「可刹停速度」。
///
/// 对每个前方曲率限速 `v_c`（距离 d），当前速度最多允许
/// `sqrt(v_c² + 2·b·d)`，取所有候选最小值。
#[must_use]
pub fn speed_limit_ahead(s_list: &[f64], k_list: &[f64], s0: f64, p: &KinParams) -> f64 {
    let mut v_max = f64::INFINITY;
    for (i, &si) in s_list.iter().enumerate() {
        let d = si - s0;
        if d <= 0.0 || d > p.lookahead_m {
            continue;
        }
        let vc = turn_speed_limit(p.a_c_max, k_list[i].abs());
        if vc.is_finite() {
            let ok = (vc * vc + 2.0 * p.brake_max * d).sqrt();
            if ok < v_max {
                v_max = ok;
            }
        }
    }
    v_max
}

/// 生成速度序列：OU 均值回归 + 热身 ramp + 弯道预判限速 + 精确命中总里程。
///
/// 返回逐点速度（m/s），总里程精确等于 `dist_goal`。
#[expect(
    clippy::too_many_arguments,
    reason = "the pace profile is a function of several independent physical
    parameters; grouping them would hide which ones a caller sets"
)]
#[must_use]
pub fn pace_profile(
    points: &[(f64, f64)],
    v0: f64,
    dts: &[f64],
    dist_goal: f64,
    seed: u64,
    p: &KinParams,
    floor: f64,
    ceil: f64,
    stall_gain: f64,
) -> Vec<f64> {
    let n = dts.len();
    if n == 0 {
        return Vec::new();
    }
    let mut rng = StdRng::seed_from_u64(seed);

    // 生理上限：巡航速度的 2.2 倍。真机标定记录（3.03 m/s 均速）最快的点
    // 6.21 m/s，2.2 倍对这个量级是无操作；但慢跑（12:00/km ≈ 1.39 m/s）
    // 若还沿用规则上限 6.0，OU 噪声会把瞬时速度顶到 3~4 m/s——配速图上
    // 一条 13 分/公里的线夹着几个 4 分多的尖刺，真机慢跑没有这种尖刺
    // （issue #7 实测配速平稳，最快也就 10 分出头）。
    let ceil = ceil.min(v0 * 2.2).max(floor + 0.1);

    // σ 按目标区间自适应。
    //
    // `p.sigma` 是对着真机那条记录标出来的（主体 sd 1.20，换算成逐点 σ 0.353）。
    // 但那条记录来自配速限制宽松的学校；碰上「5'00"~10'00"」这种窄规则，区间
    // 跨度只有 1.66 m/s，σ 0.353 会让约一半的点顶到上限，App 配速图整片飘红。
    //
    // 取 `span/6`：±3σ 正好铺满区间。宽区间时 6.94/6 = 1.16 > 0.353，仍然用
    // 真机标定值（不放大）；窄区间才收紧。这样「波动幅度像真人」和「别撞规则
    // 边界」两个目标能同时照顾到。
    let mut sigma = p.sigma.min((ceil - floor) / 6.0).max(0.0);

    // 慢速段 σ 按巡航速度的三次方缩。σ 0.353 的两个真机统计量（主体 sd
    // 1.20 / 相邻跳 0.79）都对着 3.88 m/s 的巡航测的，相对离散度约 31%；
    // 直接拿绝对量去算慢跑（1.39 m/s）等于给 86% 的相对抖动——配速图整条
    // 锯齿，最快被顶出 4 分以内的尖刺（issue #7）。按 (v0/2)³ 缩，2.0 m/s
    // 以上是无操作（标定区间逐字节不变），慢速段的相对离散度回到标定水平。
    if v0 < 2.0 {
        sigma *= (v0 / 2.0).powi(3).max(0.0);
    }

    // ① OU 均值回归 + 热身 ramp + 长波漂移 + 疲劳衰减
    //
    // 真人跑步的配速不是围绕一个恒定均值白抖：状态好坏、路段、跟不跟人，
    // 会让配速整段几分钟地起伏（长波漂移，两个随机相位/周期的正弦叠加）；
    // 后半程还会比前半程慢一点（线性疲劳）。OU 逐点噪声叠在**漂移的均值**
    // 上，曲线才有「大波套小波」的层次。
    let t_total: f64 = dts.iter().sum::<f64>().max(1e-6);
    // 真实感渐入：20 分钟以下完全关闭（速度统计与真机标定样本同口径——
    // `evidence/` 的标定记录全是 5~18 分钟短跑，补桥步长、起步预算、首过序
    // 都对速度分布敏感），20→30 分钟线性爬满。用户实际刷的长跑全程享有
    // 完整的状态起伏。
    let realism = ((t_total - 1200.0) / 600.0).clamp(0.0, 1.0);
    // 长跑的逐点抖动收紧到相对 sd ~17%（σ = 0.055×v0 → 稳态 sd = 0.19×v0）：
    // 2026-12 真机对照（9'50" 全程）的主体是一条 1.4~1.9 m/s 的密集带，
    // 大起大落来自**步行刺/漂移/冲刺爆发**这些结构性事件，不是对称白噪声。
    // 对称 σ 开太大（旧 43%）会把配速图抖成上下对称的锯齿，真机不是这个形。
    if realism > 0.0 {
        sigma = sigma.min(0.055 * v0);
    }
    // ⚠️ 参数抽取也必须门控：固定种子的标定测试对随机数流的顺序敏感，
    // 即使幅度为 0，多抽 7 个随机数也会让后续所有采样点挪位，擦线过的
    // 断言（补桥步长/起步窗口/首过序）当场翻车。realism = 0 时一个都不抽。
    let (ph1, ph2, a1, a2, w1, w2, fat_dec) = if realism > 0.0 {
        let p1 = rng.random::<f64>() * std::f64::consts::TAU;
        let p2 = rng.random::<f64>() * std::f64::consts::TAU;
        // 长波振幅 8~16%：真机每公里分段配速 13'20"/9'33"/5'28"——
        // 公里级的均值起伏是 ±20% 量级，旧 2~4% 完全不够看。
        let aa1 = (0.08 + rng.random::<f64>() * 0.08) * realism;
        let aa2 = (0.02 + rng.random::<f64>() * 0.015) * realism;
        // 长波周期 0.4~0.8 个全程，中波周期 0.15~0.35 个全程
        let ww1 = std::f64::consts::TAU / (t_total * (0.4 + rng.random::<f64>() * 0.4)).max(60.0);
        let ww2 = std::f64::consts::TAU / (t_total * (0.15 + rng.random::<f64>() * 0.2)).max(40.0);
        let fd = (0.02 + rng.random::<f64>() * 0.02) * realism; // 全程累计衰减 2~4%
        (p1, p2, aa1, aa2, ww1, ww2, fd)
    } else {
        (0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0)
    };

    let mut w = Vec::with_capacity(n);
    let mut v = v0;
    let mut t = 0.0f64;
    for &dt in dts {
        let warm = p.warmup_s.max(1.0);
        let frac = (t / t_total).clamp(0.0, 1.0);
        let envelope =
            (1.0 + a1 * (t * w1 + ph1).sin() + a2 * (t * w2 + ph2).sin()) * (1.0 - fat_dec * frac);
        let mu = if t < p.warmup_s {
            v0 * (0.85 + 0.15 * (t / warm)) * envelope
        } else {
            v0 * envelope
        };
        v += p.theta * (mu - v) * dt + sigma * dt.sqrt() * normal_sample(&mut rng);
        v = v.clamp(floor, ceil);
        w.push(v);
        t += dt;
    }

    // ①.5 终点冲刺
    //
    // 最后 kick_m 米线性提速到 (1 + kick_gain)×。真实跑者的收尾会明显快于
    // 巡航，全程一个速度跑完是最容易识别出来的特征之一。冲刺的人会把掉掉
    // 的状态一并找回来：除以当时的「长波×疲劳」包络，让冲刺区回到无漂移
    // 基准 × (1+gain)——不然尾段优势会被长波低谷和疲劳吃掉（实测只剩 2.7%，
    // 断言要求 >3%）。
    if p.kick_m > 0.0 && p.kick_gain > 0.0 {
        let total: f64 = w.iter().zip(dts).map(|(x, dt)| x * dt).sum();
        if total > p.kick_m * 2.0 {
            let kick_start = total - p.kick_m;
            let mut acc = 0.0f64;
            let mut t = 0.0f64;
            for i in 0..w.len() {
                let frac = (t / t_total).clamp(0.0, 1.0);
                let env = (1.0 + a1 * (t * w1 + ph1).sin() + a2 * (t * w2 + ph2).sin())
                    * (1.0 - fat_dec * frac);
                acc += w[i] * dts[i];
                if acc > kick_start {
                    let prog = ((acc - kick_start) / p.kick_m).clamp(0.0, 1.0);
                    let boost = 1.0 + p.kick_gain * prog;
                    w[i] = (w[i] * boost / env.max(0.5)).clamp(floor, ceil);
                }
                t += dts[i];
            }
        }
    }

    // ② 弯道预判限速
    let (s_list, k_list) = arc_and_curvature(points);
    let mut caps = Vec::with_capacity(n);
    for i in 0..n {
        let cap = if i < s_list.len() {
            speed_limit_ahead(&s_list, &k_list, s_list[i], p).clamp(floor, ceil)
        } else {
            ceil
        };
        w[i] = w[i].min(cap);
        caps.push(cap);
    }

    // ③ 精确命中目标里程（尊重逐点 cap）
    fit_capped(&mut w, dts, dist_goal, floor, &caps);

    // ④ 中途事件——这一条决定 App 配速图长什么样
    //
    // 真机（`evidence/obs_real_20261002.json`）中途有一个 0.06 m/s 的点：
    // 站着没动、或者 GPS 那几秒没更新。它对自己的里程毫无贡献，却把 App
    // 配速图的纵轴撑到 300+ 分/公里——主体的正常波动（6' 上下晃 ±0.5'）
    // 在这个量程里只占零点几个百分点，画出来就是一条平线，只在几处有深谷。
    //
    // 没有这个极值点，纵轴只到 20 几分，主体的波动就被放大成满屏锯齿，
    // 看起来像「人没在稳定地跑」。所以停顿不是装饰，是量程锚点。
    //
    // 事件量随总时长伸缩：跑得越久，休息、磨蹭、站停越多（真人不可能
    // 跑 40 分钟只歇一次，也不可能每 3 分钟就停一次）。三类事件：
    //
    // - **步行深谷**（`walk_gain > 0`）：真机户外跑的深谷不是孤立单点，
    //   而是「走一段」——连续几十秒 0.4~0.7 m/s 的步行，桶级配速
    //   23~37 分/公里（图一实测 27'~36'）。谷内带碎步抖动，偶尔停住。
    // - **偷懒磨蹭**：突然「不想跑了」的低速平台（0.55~0.75×巡航），
    //   既不是步行也不是站停，图上是一段明显慢于主体的拖沓段。
    // - **站停**：短跑（<4 分钟）保持单点锚点（真机标定形态）；长跑是
    //   2~6 点的连续段——看手机、系鞋带、等红灯不是 5 秒的事。
    if n >= 20 && stall_gain > 0.0 {
        let lo = (n / 20).max(20);
        // 事件不得落进终点冲刺区：冲刺是刻意保留的收尾形态，被深谷/磨蹭
        // 盖掉等于没有冲刺。冲刺起点按巡航速度估算里程位置。
        let mut kick_lo = n.saturating_sub(10);
        if p.kick_m > 0.0 && p.kick_gain > 0.0 {
            let kick_start_dist = (dist_goal - p.kick_m).max(0.0);
            let mut acc = 0.0f64;
            for (i, &dt) in dts.iter().enumerate() {
                if acc >= kick_start_dist {
                    kick_lo = i.min(n.saturating_sub(10));
                    break;
                }
                acc += v0 * dt;
            }
        }
        let hi = kick_lo.max(lo + 1);
        if hi > lo {
            let mut stalled_mark = vec![false; w.len()];

            // ④a 步行深谷：数量随总时长伸缩（约每 15 分钟 1 次，1~4 段）。
            if p.walk_gain > 0.0 && hi > lo + 24 {
                let base = (t_total / 900.0) as usize;
                let valleys = (base + usize::from(rng.random::<f64>() < 0.4)).clamp(1, 4);
                for _ in 0..valleys {
                    let len = 8 + (rng.random::<f64>() * 9.0) as usize; // 8..16
                    if hi <= lo + len {
                        break;
                    }
                    let start = lo + (rng.random::<f64>() * ((hi - len - lo) as f64)) as usize;
                    let end = start + len;
                    // 与已覆盖的点保持 8 个点的间隔：谷与谷、谷与站停不粘连，
                    // 连成一片就成「mid-run 长休」了。
                    if excluded_within(&stalled_mark, start, end, 8) {
                        continue;
                    }
                    let walk_base = (0.45 + rng.random::<f64>() * 0.27) * p.walk_gain;
                    for i in start..end.min(w.len()) {
                        let k = i - start;
                        let from_end = end - 1 - i;
                        // 进出坡道：首尾各 2 点按 0.55/0.80 抬满，别在谷口
                        // 切出直角——真人减速、再起步都有过渡。
                        let ramp = if k == 0 || from_end == 0 {
                            0.55
                        } else if k == 1 || from_end == 1 {
                            0.80
                        } else {
                            1.0
                        };
                        // 步行速度本身有碎步抖动；谷中段 15% 概率停住
                        // （等灯/系鞋带），谷底不是一条匀速直线。
                        let mid = k >= 2 && from_end >= 2;
                        let stopped = mid && rng.random::<f64>() < 0.15;
                        w[i] = if stopped {
                            (0.08 + rng.random::<f64>() * 0.12) * stall_gain
                        } else {
                            let jitter = 0.85 + rng.random::<f64>() * 0.3;
                            (walk_base * ramp * jitter).min(walk_base * 1.15)
                        };
                        stalled_mark[i] = true;
                    }
                }
            }

            // ④b 偷懒磨蹭：1~2 段 10~20 点的低速平台。磨蹭一段吃掉 1~2 分钟，
            // 只给 ≥20 分钟的跑安排——短跑一口气跑完更常见，而且短跑的
            // 速度统计要贴近真机标定样本（补桥步长/起步预算都对它敏感）。
            if t_total >= 1200.0 && hi > lo + 20 {
                let dawdles = if rng.random::<f64>() < 0.55 { 1 } else { 2 };
                for _ in 0..dawdles {
                    let len = 10 + (rng.random::<f64>() * 11.0) as usize; // 10..20
                    if hi <= lo + len {
                        break;
                    }
                    let start = lo + (rng.random::<f64>() * ((hi - len - lo) as f64)) as usize;
                    let end = start + len;
                    if excluded_within(&stalled_mark, start, end, 6) {
                        continue;
                    }
                    // 磨蹭速度不低于 floor×1.7：规则下限以内的「更慢」没有
                    // 空间（窄区间计分跑里磨蹭自然被压成无操作），且进出
                    // 坡道最低点 0.6×lazy_v 也不会跌破 floor。
                    let lazy_v = (v0 * (0.55 + rng.random::<f64>() * 0.2)).max(floor * 1.7);
                    for i in start..end.min(w.len()) {
                        let k = i - start;
                        let from_end = end - 1 - i;
                        let ramp = match k.min(from_end) {
                            0 => 0.6,
                            1 => 0.78,
                            2 => 0.92,
                            _ => 1.0,
                        };
                        // 只降不升：磨蹭是把配速拖下来，不是刷新高
                        w[i] = (lazy_v * ramp).min(w[i].max(floor));
                        stalled_mark[i] = true;
                    }
                }
            }

            // ④c 站停——20 分钟以下保持真机标定口径（单点锚点），长跑才有
            // 连续多点的站停段（看手机/系鞋带）。
            if t_total < 1200.0 {
                // 短跑：单点锚点，与真机标定记录同量级
                let stalls = if rng.random::<f64>() < 0.65 { 1 } else { 2 };
                for _ in 0..stalls {
                    let idx = lo + (rng.random::<f64>() * (hi - lo) as f64) as usize;
                    if idx < w.len() && !stalled_mark[idx] {
                        // 真机那个点 0.06 m/s；取一个同样量级但不等于它的值
                        w[idx] = (0.055 + rng.random::<f64>() * 0.05) * stall_gain;
                        stalled_mark[idx] = true;
                    }
                }
            } else {
                // 长跑：1~2 段 2~6 点的连续站停段，段内速度漂在 GPS 静止漂移量级
                let stalls = if rng.random::<f64>() < 0.65 { 1 } else { 2 };
                for _ in 0..stalls {
                    let len = 2 + (rng.random::<f64>() * 5.0) as usize; // 2..6
                    if hi <= lo + len {
                        break;
                    }
                    let start = lo + (rng.random::<f64>() * ((hi - len - lo) as f64)) as usize;
                    let end = start + len;
                    if excluded_within(&stalled_mark, start, end, 6) {
                        continue;
                    }
                    for i in start..end.min(w.len()) {
                        w[i] = (0.02 + rng.random::<f64>() * 0.12) * stall_gain;
                        stalled_mark[i] = true;
                    }
                }
            }

            // ④d 微歇刺：真机配速图（9'50" 全程）的红色下刺**非常密集**——
            // 大约每 1.5~3 分钟就有一段 2~6 点的短暂减速（喘口气、挪到路边、
            // 等个红灯），谷底 0.45~0.65×巡航（快走，仍在走距离）。这是真机
            // 与旧模拟最扎眼的形态差：旧模型只有 1~2 段宽谷 + 孤立站停，
            // 密度差一个数量级。只给 ≥20 分钟的跑安排。
            if t_total >= 1200.0 {
                let base = (t_total / 150.0) as usize; // 约每 2.5 分钟 1 次
                let dips = (base + (rng.random::<f64>() * 3.0) as usize).max(2);
                for _ in 0..dips {
                    let len = 2 + (rng.random::<f64>() * 5.0) as usize; // 2..6
                    if hi <= lo + len {
                        break;
                    }
                    let start = lo + (rng.random::<f64>() * ((hi - len - lo) as f64)) as usize;
                    let end = start + len;
                    if excluded_within(&stalled_mark, start, end, 4) {
                        continue;
                    }
                    // 谷底 0.45~0.65×巡航，带 3 点进出坡道；谷内 ±10% 碎步。
                    let dip_v = v0 * (0.45 + rng.random::<f64>() * 0.20);
                    for i in start..end.min(w.len()) {
                        let k = i - start;
                        let from_end = end - 1 - i;
                        let ramp = match k.min(from_end) {
                            0 => 0.70,
                            1 => 0.90,
                            _ => 1.0,
                        };
                        let jitter = 0.90 + rng.random::<f64>() * 0.20;
                        w[i] = (dip_v * ramp * jitter).min(w[i]);
                        stalled_mark[i] = true;
                    }
                }
            }

            // ④e 冲刺爆发：真机「最快配速 4'11"」（≈2.3×巡航）来自途中某段
            // 突然的加速爆发——2~4 个采样点顶到生理上限。长跑 60% 概率安排
            // 1 次。爆发**添加**里程，下面的摊派循环对超出目标的方向对称处理。
            let mut boosted_mark = vec![false; w.len()];
            if t_total >= 1200.0 && rng.random::<f64>() < 0.6 && hi > lo + 4 {
                let len = 2 + (rng.random::<f64>() * 3.0) as usize; // 2..4
                let start = lo + (rng.random::<f64>() * ((hi - len - lo) as f64)) as usize;
                let end = start + len;
                if !excluded_within(&stalled_mark, start, end, 4) {
                    for i in start..end.min(w.len()) {
                        let k = i - start;
                        let from_end = end - 1 - i;
                        let ramp = if k.min(from_end) == 0 { 0.85 } else { 1.0 };
                        let cap = caps.get(i).copied().unwrap_or(ceil);
                        let burst = (v0 * (2.0 + rng.random::<f64>() * 0.35) * ramp).min(cap);
                        w[i] = burst.max(w[i]);
                        boosted_mark[i] = true;
                    }
                }
            }

            // 低配速点（步行谷/磨蹭/站停/微歇）吃掉的里程、冲刺爆发多出的
            // 里程，都摊给其余「跑」的点（爆发点除外，别把尖刺摊平），保持
            // 总里程精确。**均匀摊**（每点同一 m/s 增量）：按剩余空间加权
            // 会把增量堆到本来最快的点上，补段步长超出真机观测上限；均匀摊
            // 只抬均值、不改变主体相对形状。两个方向对称：缺口往正摊、
            // 盈余往负摊（respecting floor/cap）。
            let mut deficit = dist_goal - w.iter().zip(dts).map(|(a, b)| a * b).sum::<f64>();
            for _pass in 0..24 {
                if deficit.abs() <= 0.5 {
                    break;
                }
                let free: Vec<usize> = (0..w.len())
                    .filter(|&i| {
                        if deficit > 0.0 {
                            !stalled_mark[i]
                        } else {
                            !stalled_mark[i] && !boosted_mark[i]
                        }
                    })
                    .collect();
                if free.is_empty() {
                    break;
                }
                let mut gained = 0.0f64;
                // 均匀摊：每点同一速度增量 Δ，Σ Δ·dt = ±deficit
                let dt_sum: f64 = free.iter().map(|&i| dts[i]).sum();
                if dt_sum <= 1e-9 {
                    break;
                }
                let delta = deficit / dt_sum;
                for &i in &free {
                    let dt = dts[i];
                    let (lo_b, hi_b) = if deficit > 0.0 {
                        (w[i], caps.get(i).copied().unwrap_or(ceil))
                    } else {
                        (floor, w[i])
                    };
                    let a = delta.clamp(lo_b - w[i], hi_b - w[i]);
                    w[i] += a;
                    gained += a * dt;
                }
                if gained.abs() <= 1e-9 {
                    break;
                }
                deficit -= gained;
            }
        }
    }
    w
}

/// `[start, end)` 与已覆盖的点是否贴得太近（任意方向的间隔 < `gap` 个点）。
fn excluded_within(stalled: &[bool], start: usize, end: usize, gap: usize) -> bool {
    let (start, end, gap) = (start as i64, end as i64, gap as i64);
    stalled
        .iter()
        .enumerate()
        .any(|(i, &hit)| hit && (i as i64) + gap >= start && (i as i64) <= end + gap)
}

/// 等比分摊使 `Σ v·dt` 精确等于 `target`，越界点钳在自己的 cap 上。
fn fit_capped(w: &mut [f64], dts: &[f64], target: f64, floor: f64, caps: &[f64]) {
    const TOL_M: f64 = 0.5;
    for _pass in 0..64 {
        let dist: f64 = w.iter().zip(dts).map(|(v, dt)| v * dt).sum();
        if (dist - target).abs() <= TOL_M {
            break;
        }
        let ratio = target / dist;
        for (i, wi) in w.iter_mut().enumerate() {
            let cap = caps.get(i).copied().unwrap_or(f64::INFINITY);
            *wi = (*wi * ratio).clamp(floor, cap);
        }
    }
    for (i, wi) in w.iter_mut().enumerate() {
        let cap = caps.get(i).copied().unwrap_or(f64::INFINITY);
        *wi = wi.clamp(floor, cap);
    }
}

/// lag-1 自相关系数。
///
/// `r1 = Σ(x[i]-μ)(x[i+1]-μ) / Σ(x[i]-μ)²`，取值 [-1, 1]。
/// 白噪声的期望值是 0（样本小时会在 ±2/√n 内波动）；OU 过程因为有均值回归
/// 和惯性，真实跑步数据的 lag-1 通常落在 0.3~0.8。
///
/// 之前这里只有「相邻差 < 波动幅度 × 系数」这种断言，白噪声也能过，
/// 等于没测。要看序列有没有时间相关性，必须用自相关本身。
#[must_use]
pub fn lag1_autocorr(xs: &[f64]) -> f64 {
    if xs.len() < 3 {
        return 0.0;
    }
    let n = xs.len() as f64;
    let mean = xs.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for i in 0..xs.len() {
        let d = xs[i] - mean;
        den += d * d;
        if i + 1 < xs.len() {
            num += d * (xs[i + 1] - mean);
        }
    }
    if den <= 1e-12 {
        return 0.0;
    }
    (num / den).clamp(-1.0, 1.0)
}

/// 白噪声的 lag-1 自相关置信上界（95%），约 2/√n。
#[must_use]
pub fn noise_upper_bound(n: usize) -> f64 {
    if n < 4 {
        return 1.0;
    }
    2.0 / (n as f64).sqrt()
}

#[cfg(test)]
mod tests {
    /// 慢速跑的瞬时速度不许顶到规则上限：生理上限是巡航的 2.2 倍。
    /// 12:00/km（1.39 m/s）的跑者不会有 6 m/s 的采样点——那在 App 配速图
    /// 上是 2'47" 的尖刺（issue #7 报的 4'14" 就是这个机制）。
    #[test]
    fn slow_run_speeds_capped_at_physiological_ceil() {
        let n = 120;
        let pts: Vec<(f64, f64)> = (0..n).map(|i| (i as f64 * 7.0, 0.0)).collect();
        let dts: Vec<f64> = vec![4.91; n - 1];
        let v0 = 800.0 / 589.0; // ≈1.36 m/s 巡航
        let p = KinParams::default();
        let speeds = pace_profile(&pts, v0, &dts, 800.0, 42, &p, 0.24, 6.0, 1.0);
        let max = speeds.iter().cloned().fold(-f64::INFINITY, f64::max);
        assert!(
            max <= v0 * 2.2 + 0.01,
            "慢速跑最高瞬时 {max:.2} 超过生理上限 {:.2}",
            v0 * 2.2
        );
    }

    /// 慢速跑的 OU 波动按巡航缩放：相对离散度与标定记录一致（约 31%）
    /// 而不是绝对 σ 0.353 硬套（那在 1.4 m/s 上等于 86% 的相对抖动）。
    #[test]
    fn slow_run_noise_scales_with_cruise() {
        let n = 240;
        let pts: Vec<(f64, f64)> = (0..n).map(|i| (i as f64 * 7.0, 0.0)).collect();
        let dts: Vec<f64> = vec![4.91; n - 1];
        let v0 = 800.0 / 1178.0; // ≈0.68 m/s
        let p = KinParams::default();
        let speeds = pace_profile(&pts, v0, &dts, 800.0, 42, &p, 0.2, 6.0, 1.0);
        let m = speeds.iter().sum::<f64>() / speeds.len() as f64;
        let sd =
            (speeds.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / speeds.len() as f64).sqrt();
        assert!(
            sd / m < 0.55,
            "慢速跑速度相对离散度 {}/{} = {:.0}%，比标定记录（31%）宽出一倍",
            sd,
            m,
            sd / m * 100.0
        );
    }

    use super::*;

    /// 一个带直角弯的折线，用于验证弯道降速。
    fn l_shaped(n: usize) -> Vec<(f64, f64)> {
        let mut pts = Vec::with_capacity(n);
        let half = n / 2;
        for i in 0..n {
            let d = i as f64 * 5.0; // 每点 5 米
            if i < half {
                pts.push((30.5, 104.0 + d / m_per_deg_lng(30.5)));
            } else {
                let turn = (half as f64) * 5.0;
                pts.push((
                    30.5 + (d - turn) / M_PER_DEG_LAT,
                    104.0 + turn / m_per_deg_lng(30.5),
                ));
            }
        }
        pts
    }

    #[test]
    fn curvature_zero_on_straight() {
        let pts: Vec<(f64, f64)> = (0..20)
            .map(|i| (30.5, 104.0 + f64::from(i) * 1e-5))
            .collect();
        let (_, k) = arc_and_curvature(&pts);
        for (i, v) in k.iter().enumerate() {
            assert!(v.abs() < 1e-4, "直线第 {i} 点曲率 {v} 应接近 0");
        }
    }

    #[test]
    fn curvature_high_at_corner() {
        let pts = l_shaped(40);
        let (_, k) = arc_and_curvature(&pts);
        let max_k = k.iter().cloned().fold(0.0f64, f64::max);
        assert!(max_k > 1e-3, "直角弯应有明显曲率，实测 max={max_k}");
    }

    #[test]
    fn speed_limits_on_corner() {
        let pts = l_shaped(40);
        let (s, k) = arc_and_curvature(&pts);
        let p = KinParams::default();
        // 弯道处的限速应低于直道
        let corner_i = k
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        let v_corner = turn_speed_limit(p.a_c_max, k[corner_i].abs());
        assert!(
            v_corner.is_finite() && v_corner < 20.0,
            "弯道限速 {v_corner}"
        );
        // 弯道前 40m 的点应感受到可刹停约束
        let before = s.get(corner_i.saturating_sub(6)).copied().unwrap_or(0.0);
        let lim = speed_limit_ahead(&s, &k, before, &p);
        assert!(lim.is_finite(), "弯道前应有限速约束");
    }

    #[test]
    fn profile_hits_target_distance() {
        let pts: Vec<(f64, f64)> = (0..200)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![2.0; 199];
        let target = 1000.0;
        let w = pace_profile(
            &pts,
            2.8,
            &dts,
            target,
            42,
            &KinParams::default(),
            1.0,
            6.0,
            1.0,
        );
        let total: f64 = w.iter().zip(&dts).map(|(v, dt)| v * dt).sum();
        assert!(
            (total - target).abs() < 1.0,
            "总里程 {total} 偏离目标 {target}"
        );
    }

    #[test]
    fn profile_respects_envelope() {
        let pts: Vec<(f64, f64)> = (0..100)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![2.0; 99];
        let w = pace_profile(
            &pts,
            2.5,
            &dts,
            500.0,
            1,
            &KinParams::default(),
            1.5,
            4.0,
            1.0,
        );
        // 中途停顿点是**有意的例外**：它远远低于 floor（0.06 m/s 那种），
        // 存在的意义就是把 App 配速图的纵轴撑开，别让主体波动被放大成锯齿。
        // 真机同样有这种点，所以这里只要求「绝大多数点」落在包络内。
        let stalled = w.iter().filter(|v| **v < 1.5).count();
        assert!(stalled <= 2, "{stalled} 个点低于 floor，超出停顿点上限");
        for v in &w {
            assert!(*v <= 4.0, "速度 {v} 超出上限");
        }
        for v in w.iter().filter(|v| **v >= 1.5) {
            assert!((1.5..=4.0).contains(v), "速度 {v} 越界");
        }
    }

    /// 速度序列必须自相关（不是白噪声），否则分桶统计会露馅。
    #[test]
    fn profile_is_autocorrelated() {
        let pts: Vec<(f64, f64)> = (0..300)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![1.5; 299];
        let w = pace_profile(
            &pts,
            3.0,
            &dts,
            1200.0,
            7,
            &KinParams::default(),
            1.0,
            6.0,
            1.0,
        );

        // 真·lag-1 自相关：必须显著高于白噪声上界
        let r1 = lag1_autocorr(&w);
        let bound = noise_upper_bound(w.len());
        assert!(
            r1 > bound,
            "速度序列 lag-1 自相关 {r1:.3} 没超过白噪声上界 {bound:.3}，说明不是 OU 过程"
        );
        // 也不该接近 1（那是一条直线，没有波动）
        assert!(r1 < 0.98, "自相关 {r1:.3} 太高，序列几乎是常量");
    }

    /// 反向验证：白噪声的自相关必须被判为「无相关」。
    ///
    /// 这条测试保证 `lag1_autocorr` 本身有效——如果它把白噪声也判成有相关，
    /// 上面那条测试就没有意义了。
    #[test]
    fn white_noise_is_not_autocorrelated() {
        use rand::rngs::StdRng;
        use rand::{RngExt, SeedableRng};
        let mut rng = StdRng::seed_from_u64(42);
        let noise: Vec<f64> = (0..500).map(|_| rng.random_range(-1.0..1.0)).collect();
        let r1 = lag1_autocorr(&noise);
        let bound = noise_upper_bound(noise.len());
        assert!(
            r1.abs() < bound,
            "白噪声自相关 {r1:.3} 超出上界 {bound:.3}，说明函数把噪声当成了信号"
        );
    }

    /// 最后一段应该比中段快（终点冲刺）。
    #[test]
    fn finishes_with_a_kick() {
        let pts: Vec<(f64, f64)> = (0..400)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![1.8; 399];
        // σ=0：这条测的是冲刺项本身。σ 拉到真机量级（1.10）之后，噪声
        // 会盖住 12% 的冲刺幅度，测的就不再是冲刺了。
        let kin = KinParams {
            sigma: 0.0,
            ..Default::default()
        };
        let w = pace_profile(&pts, 2.8, &dts, 2000.0, 11, &kin, 1.0, 8.0, 1.0);
        let n = w.len();
        let mid_avg: f64 = w[n / 3..n * 2 / 3].iter().sum::<f64>() / (n / 3) as f64;
        let tail_avg: f64 = w[n - 20..].iter().sum::<f64>() / 20.0;
        assert!(
            tail_avg > mid_avg * 1.03,
            "尾段 {tail_avg:.3} 应明显快于中段 {mid_avg:.3}"
        );
    }

    /// 关掉冲刺时速度应回到平稳状态。
    #[test]
    fn kick_can_be_disabled() {
        let pts: Vec<(f64, f64)> = (0..200)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![1.8; 199];
        let p = KinParams {
            kick_m: 0.0,
            sigma: 0.0,
            ..Default::default()
        };
        let w = pace_profile(&pts, 2.8, &dts, 1000.0, 11, &p, 1.0, 8.0, 1.0);
        let n = w.len();
        let mid: f64 = w[n / 3..n * 2 / 3].iter().sum::<f64>() / (n / 3) as f64;
        let tail: f64 = w[n - 20..].iter().sum::<f64>() / 20.0;
        assert!(
            (tail - mid).abs() / mid < 0.06,
            "关闭冲刺后尾段 {tail:.3} 应接近中段 {mid:.3}"
        );
    }

    #[test]
    fn deterministic_for_same_seed() {
        let pts: Vec<(f64, f64)> = (0..80)
            .map(|i| (30.5, 104.0 + f64::from(i) * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![2.0; 79];
        let a = pace_profile(
            &pts,
            2.8,
            &dts,
            400.0,
            99,
            &KinParams::default(),
            1.0,
            6.0,
            1.0,
        );
        let b = pace_profile(
            &pts,
            2.8,
            &dts,
            400.0,
            99,
            &KinParams::default(),
            1.0,
            6.0,
            1.0,
        );
        assert_eq!(a, b);
    }

    /// 步行深谷（`walk_gain > 0`，户外跑）：必须出现一段连续低配速采样，
    /// 形态是「宽谷」而不是孤立单点；总里程仍精确命中目标。
    #[test]
    fn walk_valleys_appear_when_enabled() {
        let n = 430; // 36 分钟 / 5 秒节奏
        let pts: Vec<(f64, f64)> = (0..n)
            .map(|i| (30.5, 104.0 + i as f64 * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![5.0; n - 1];
        let kin = KinParams {
            walk_gain: 1.0,
            ..Default::default()
        };
        let w = pace_profile(&pts, 2.15, &dts, 4650.0, 7, &kin, 1.0, 6.0, 1.0);
        let below_body: Vec<usize> = w
            .iter()
            .enumerate()
            .filter(|(_, v)| **v < 0.9)
            .map(|(i, _)| i)
            .collect();
        // 2~3 段宽谷（谷内带碎步抖动/停步）+ 1~2 段连续站停 + 偷懒磨蹭段
        // （磨蹭 0.55~0.75×巡航 ≈ 1.2~1.6，不在 <0.9 统计内）
        assert!(
            (8..=80).contains(&below_body.len()),
            "低配速点 {} 个，应落在 8~80（宽谷 + 站停段）",
            below_body.len()
        );
        // 宽谷是连续的：至少存在 6 个相邻的低配速点
        let mut max_run = 0;
        let mut run = 0;
        for pair in below_body.windows(2) {
            if pair[1] == pair[0] + 1 {
                run += 1;
            } else {
                run = 0;
            }
            max_run = max_run.max(run);
        }
        assert!(
            max_run + 1 >= 6,
            "最长连续低配速段 {} 点，宽谷形态缺失",
            max_run + 1
        );
        // 总里程仍精确命中
        let total: f64 = w.iter().zip(&dts).map(|(v, dt)| v * dt).sum();
        assert!(
            (total - 4650.0).abs() < 5.0,
            "开深谷后总里程 {total} 偏离 4650"
        );
    }

    /// `默认（walk_gain` = 0）不出现宽谷，但站停仍存在——长跑下站停是
    /// 2~6 点的连续段（看手机/系鞋带），低配速点总数 2~12。
    #[test]
    fn walk_valleys_disabled_by_default() {
        let n = 430;
        let pts: Vec<(f64, f64)> = (0..n)
            .map(|i| (30.5, 104.0 + i as f64 * 5.0 / m_per_deg_lng(30.5)))
            .collect();
        let dts = vec![5.0; n - 1];
        let w = pace_profile(
            &pts,
            2.15,
            &dts,
            4650.0,
            7,
            &KinParams::default(),
            1.0,
            6.0,
            1.0,
        );
        // walk_gain=0 时没有步行深谷（<0.5 的近停点只剩站停段 2~6 点 × 1~2 段）；
        // 微歇刺（④d）的谷底 0.45~0.65×巡航在此 ≈0.97~1.40，不会掉进 <0.5。
        let slow = w.iter().filter(|v| **v < 0.5).count();
        assert!(
            (2..=12).contains(&slow),
            "默认配置近停点 {slow} 个（应只有 1~2 段站停）"
        );
    }
}
