//! 操场反推与绕圈规划。
//!
//! 从打卡点几何反推跑道形状、按服务端下发顺序或空间顺序串点，
//! 以及判定这组点位是否真的像操场（不像就交回路线规划）。

use super::Log;
use crate::track::Checkpoint;

/// 记分跑 = 操场绕圈。
///
/// 依据：issue #3 里 silver-kin 提供的真机截图（卫星图 + rrid 1363125372）
/// 显示真机记分跑就是绕标准椭圆跑道跑多圈，每圈 GPS 抖动叠成一条「带」，
/// 打卡点分布在跑道四周。不是满场自由折线——之前一直在满场找路，方向
/// 从一开始就偏了。
///
/// 几何：圆心取打卡点质心（打卡点就在跑道上），朝向按四角 PCA 主轴
/// （矩形的主轴是长边，不是对角线，比「最大跨度扫描」准），尺寸按四角
/// 外框 ×1.35 放大到真实跑道（实测跑道比打卡点外框大 ~35%）。
///
/// **尺寸保护**：返回 `None` 表示这组打卡点不像操场，调用方回退到原来的
/// 路线规划。fork 那边无条件绕圈是因为他的账号打卡点全在操场周围（外框
/// 几十米）；校园各处的打卡点（跨度几百米）硬套会让轨迹飞到不知道哪里，
/// 必须能识别出来。
/// 是否尝试按打卡点反推操场。
///
/// 两个条件缺一不可：记分跑（`run_mode == 1`）且用户选的是「操场绕圈」。
/// 只判前者会把「自动规划」也翻成操场——打卡点凑成矩形就会被几何判据当成
/// 跑道，在不是操场的地方画椭圆（用户看到的「我选了自由路线，怎么绕操场」）。
pub(super) fn should_try_stadium(run_mode: i64, prefer_stadium: bool) -> bool {
    run_mode == 1 && prefer_stadium
}

pub(super) fn try_stadium_track(
    cps: &[Checkpoint],
    fence: &[(f64, f64)],
    distance_m: f64,
    sample_step_m: f64,
    seed: u64,
    log: &mut Log,
) -> Option<Vec<(f64, f64)>> {
    if cps.len() < 4 {
        return None;
    }
    let klat = crate::track::geo::m_per_deg_lat(cps[0].lat);
    let klng = crate::track::geo::m_per_deg_lng(cps[0].lat);

    // 质心：先用来找出「场心」那个点（它在场地内部，不是跑道外框的角，
    // 拿它算朝向/尺寸会把椭圆带偏、变圆）。
    let gx = cps.iter().map(|c| c.lat).sum::<f64>() / cps.len() as f64;
    let gy = cps.iter().map(|c| c.lng).sum::<f64>() / cps.len() as f64;
    // 只有**明显在内场**的点才剔除：离质心的距离不足第二近点的一半。
    // 四角对称、没有内场点时谁都不剔——少剔一个角，质心会整体偏出几十米，
    // 椭圆画偏一圈还漏掉那个角上的打卡点（4 个角点、没有「田径场中」的
    // 学校就是这种分布，实测偏 33m）。
    let mut dists: Vec<(usize, f64)> = cps
        .iter()
        .enumerate()
        .map(|(i, c)| (i, ((c.lat - gx) * klat).hypot((c.lng - gy) * klng)))
        .collect();
    dists.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let center_idx: Option<usize> = match dists.first() {
        Some(&(i, d1)) if dists.len() >= 2 && d1 < 0.5 * dists[1].1 => Some(i),
        _ => None,
    };
    let corners: Vec<&Checkpoint> = cps
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != center_idx)
        .map(|(_, c)| c)
        .collect();
    if corners.len() < 3 {
        return None;
    }

    let cx = corners.iter().map(|c| c.lat).sum::<f64>() / corners.len() as f64;
    let cy = corners.iter().map(|c| c.lng).sum::<f64>() / corners.len() as f64;

    // 四角二阶矩 PCA 取主轴
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for c in &corners {
        let dx = (c.lng - cy) * klng;
        let dy = (c.lat - cx) * klat;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let heading = 0.5 * (2.0 * sxy).atan2(sxx - syy);

    let span = |h: f64| {
        let (st, ct) = h.sin_cos();
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for c in &corners {
            let u = (c.lng - cy) * klng * ct + (c.lat - cx) * klat * st;
            lo = lo.min(u);
            hi = hi.max(u);
        }
        hi - lo
    };
    let major = span(heading);
    let minor = span(heading + std::f64::consts::FRAC_PI_2);

    // 尺寸保护。真实跑道（含打卡点外框）长轴 60~220m、短轴 30~140m；
    // 超出这个范围说明打卡点散在校园各处，不是操场，回退。
    if major < 55.0 || major > 240.0 || minor < 25.0 || minor > 160.0 {
        log(&format!(
            "[track] 打卡点外框 {major:.0}×{minor:.0}m，不像操场，改用路线规划"
        ));
        return None;
    }

    // 长宽比保护：环形跑道的长宽比有上限——标准 400m 外框 177×92.5（1.91），
    // 校内小场 160×75（2.13），再瘦就不是环了。
    //
    // 实测一例 220×38（5.79）：点位沿一条主路排开，尺寸闸放行后落到
    // 「按比例拟合」分支，算出半径 25.7m、直道 140m（被 clamp 顶到上限）的
    // 细长椭圆，单圈 441m，绕 5.5 圈。每圈都要把 5 个点位重复经过一遍，
    // 点位次序必然乱，服务端按「按顺序通过所有点位」判定直接失败。
    //
    // 阈值取 2.5：比任何真实跑道都宽（标准 1.91 / 小场 2.13），又拦得住这种
    // 细长条。只影响「本来就会拟错」的输入——标准 400m 与 280m 小场两条分支
    // 在它之前就已经 return，判定一个字都没变。
    let aspect = major / minor.max(1.0);
    if aspect > 2.5 {
        log(&format!(
            "[track] 打卡点外框 {major:.0}×{minor:.0}m（长宽比 {aspect:.1}）不像环形跑道，改用路线规划"
        ));
        return None;
    }
    // 长宽比**下限**（issue #37）：环形跑道是「直道 + 两端半圆」，
    // 长轴必然明显长于短轴 —— 标准 400m 外框 177×92.5（1.91），
    // 校内小场 160×75（2.13），100×60 的小场地也是 1.67。
    // 长宽比**下限**（issue #37）：环形跑道是「直道 + 两端半圆」，长轴必然
    // 明显长于短轴 —— 标准 400m 外框 177×92.5（1.91）、280m 小场 160×75
    // （2.13）、100×60 的小场地（1.67）都远在 1.5 之上。
    //
    // 之前只有上限没有下限，于是「太圆」的形状漏了过去：某校实测外框
    // 130.8×93.5（1.40），短轴几乎等于标准跑道的 92.5、长轴却短 26%
    // —— 两头没有直道，根本不是跑道。它掉进下面的「小场拟合」分支
    // （|130.8-160|=29.8<30、|93.5-75|=18.5<20，两个容差各自擦边），
    // 按半径 26m 生成（真跑道 36.8）⇒ 3 个打卡点落到圈外 16~20m，
    // 只能硬吸附 ⇒ 轨迹凹向点位 ⇒ 里程缩水 11.6%（2000m 只跑出 1768m），
    // 地图上是一堆尖刺。
    //
    // ⚠️ 下限 1.5 与「标准 400m」那档的容差有个**交叠角落**：容差放到最宽
    // 是 149×114.5（长宽比 1.30），会被这个下限挡掉。**这是有意的**：
    // 149×114.5 那个形状本来就不像 400m 跑道（短轴 114.5m 比标准跑道的
    // 92.5m 还宽），不是漏判。
    //
    // ⚠️ **但「太圆」不等于「退回路线规划」**：路线规划那条是「折线 + 每段一条
    // 鼓出弧」，在图上是一团交叠的乱线（实测上报尺度上 >25° 的急转 41 处、
    // >60° 24 处、最大 152°）。改走「按点位数组序穿过全部打卡点的闭合样条环」
    // —— 同样是绕圈，但**穿过点位、且全程光滑**，里程与点位首次经过次序都成立。
    //
    // 服务端实测（2026-11-30，rrid 1380439984）：本形状走样条环提交后
    // status=0 / isCheat=0 / reasonList 五项全 PASS，**无 type=0「运动数据有问题」**。
    if aspect < 1.5 {
        log(&format!(
            "[track] 打卡点外框 {major:.0}×{minor:.0}m（长宽比 {aspect:.1}）太圆，改走穿过点位的闭合样条环"
        ));
        return stadium_loop_track(cps, fence, distance_m, sample_step_m, seed, log);
    }

    // 先认标准跑道。
    //
    // 校园里的田径场绝大多数就是标准的，而「打卡点外框 × 系数」这条路
    // 没法反推准确半径：打卡点可能落在跑道外沿、内场边线、或者场地正中，
    // 三种分布算出来的半径差一倍。原来那个 `clamp(20, 30)` 更糟——标准
    // 400m 第 1 道运行半径 36.8，被压到 30 就是整圈往里缩 6.8 米，直段
    // 正好落进中央足球场（issue #6 的截图就是这个）。
    //
    // 标准 400m 跑道外框：长 84.39 + 2×46.26 ≈ 177m，宽 2×46.26 ≈ 92.5m。
    // 外准差给足（长 ±28、宽 ±22），覆盖实测里打卡点略微内缩的情况。
    let looks_standard_400 = (major - 177.0).abs() < 28.0 && (minor - 92.5).abs() < 22.0;
    // 280m 左右的校内小场也常见（直道 ~55、半径 ~26），外框约 160×75。
    //
    // 形状一致性：短轴必须明显短于长轴（真实小场 160×75 ⇒ 0.47）。
    // 只看两个独立容差会「各自擦边」地误命中 —— 130.8×93.5 就是
    // 29.2<30 与 18.5<20 两边都差一点 ⇒ 被当成小场。
    let looks_small_oval =
        (major - 160.0).abs() < 30.0 && (minor - 75.0).abs() < 20.0 && minor <= major * 0.55;

    let (radius, straight) = if looks_standard_400 {
        // 第 1 道：36.5 内突沿 + 0.30 内突沿到分道线
        log(&format!(
            "[track] 打卡点外框 {major:.1}×{minor:.1}m 像标准 400m 跑道，按第 1 道尺寸生成（半径 36.8m）"
        ));
        (36.8, 84.39)
    } else if looks_small_oval {
        log(&format!(
            "[track] 打卡点外框 {major:.1}×{minor:.1}m 像 280m 校内小场，按半径 26m 生成"
        ));
        (26.0, 55.0)
    } else {
        const FIELD_TO_TRACK: f64 = 1.35;
        let r = (minor * FIELD_TO_TRACK / 2.0).clamp(20.0, 45.0);
        let st = (major * FIELD_TO_TRACK - 2.0 * r).clamp(35.0, 140.0);
        log(&format!(
            "[track] 外框 {major:.0}×{minor:.0}m 不像标准跑道，按比例拟合：半径 {r:.1}m 直道 {st:.1}m"
        ));
        (r, st)
    };
    let lap = 2.0 * straight + 2.0 * std::f64::consts::PI * radius;
    let spec = crate::track::OvalSpec {
        straight,
        radius,
        heading,
        laps: (distance_m / lap).max(1.0),
    };
    log(&format!(
        "[track] 操场绕圈：直道{:.0}m 半径{:.0}m 朝向{:.0}° {:.1}圈（单圈{:.0}m），{} 个打卡点",
        spec.straight,
        spec.radius,
        spec.heading.to_degrees(),
        spec.laps,
        lap,
        cps.len()
    ));

    let mut pts = crate::track::campus_oval_track((cx, cy), &spec, sample_step_m, seed);
    snap_oval_to_checkpoints(&mut pts, cps, sample_step_m, log);

    if !stadium_cp_fits(&pts, cps, log) {
        return stadium_loop_track(cps, fence, distance_m, sample_step_m, seed, log);
    }
    // 椭圆绕圈的首次经过序 = 点位在环上的**环序**。服务端判「按顺序通过
    // 所有点位」用的是**它自己下发的点位数组序**，两套顺序不一致的场子，
    // 椭圆绕圈不管往哪转都是乱序（实测某校数组序 1→4→5→2→3，环序
    // 1→2→3→4→5）。这种场子椭圆根本满足不了「按顺序通过所有点位」，
    // 改走样条环（按数组序穿过全部点位）。
    if !stadium_point_order_ok(&pts, cps, STADIUM_ORDER_RADIUS_OVAL_M, log) {
        return stadium_loop_track(cps, fence, distance_m, sample_step_m, seed, log);
    }
    Some(pts)
}

/// 打卡点吸附：四角点真实椭圆天然就在 20m 内；「田径场中」这种在椭圆
/// 内部的点可能差得远，用余弦渐变把一小段整体拉过去，形成柔和外凸，
/// 不戳尖刺（硬吸附会在轨迹上留下一个尖角）。
///
/// 注意：被吸附的点位离跑道有多远，轨迹就凹进去多深——点位在场地正中
/// 的话轨迹必然穿进内场一段，这是「必须经过打卡点」的代价，不是跑偏。
/// 吸附了几个、最远多远，都打进日志，用户反馈贴日志就能定位。
fn snap_oval_to_checkpoints(
    pts: &mut [(f64, f64)],
    cps: &[Checkpoint],
    sample_step_m: f64,
    log: &mut Log,
) {
    let mut snap_n = 0usize;
    let mut snap_max = 0.0f64;
    for c in cps {
        let target = (c.lat, c.lng);
        let (mut bi, mut bd) = (usize::MAX, f64::MAX);
        for (i, q) in pts.iter().enumerate() {
            let d = crate::track::geo::distance(*q, target);
            if d < bd {
                bd = d;
                bi = i;
            }
        }
        if bi == usize::MAX || bd <= 16.0 || bd > 45.0 {
            continue;
        }
        snap_n += 1;
        snap_max = snap_max.max(bd);
        let base = pts[bi];
        let (dlat, dlng) = (target.0 - base.0, target.1 - base.1);
        let w = ((bd / sample_step_m).ceil() as usize).clamp(4, 14);
        for k in 0..=(2 * w) {
            let idx = bi as isize - w as isize + k as isize;
            if idx < 0 || idx as usize >= pts.len() {
                continue;
            }
            let idx = idx as usize;
            // 余弦权：中心权重 1、两端 0，坡度平缓
            let t = (k as f64 / (2 * w) as f64 - 0.5) * std::f64::consts::PI;
            let wgt = 0.5 + 0.5 * t.cos();
            pts[idx].0 += dlat * wgt;
            pts[idx].1 += dlng * wgt;
        }
    }
    if snap_n > 0 {
        log(&format!(
            "[track] {snap_n} 个打卡点距跑道 >16m，已吸附（最远 {snap_max:.0}m，轨迹在该处凹向点位）"
        ));
    }
}

/// 从高德卫星影像识别跑道外沿，再按识别出的中心/朝向/尺寸铺圈。
///
/// 只在用户明确选了操场时调用。识别失败（瓦片不可用、画面里没有椭圆环、
/// 识别出的形状放不下打卡点）返回 `None`，调用方回退到打卡点几何反推。
///
/// `spatial` 为真表示空间环序模式：椭圆按打卡点的物理角序经过各点，不再
/// 要求「首次经过顺序 == 服务端数组序」；按点位序模式仍走那道顺序闸。
pub(super) fn satellite_stadium_track(
    cps: &[Checkpoint],
    distance_m: f64,
    sample_step_m: f64,
    seed: u64,
    spatial: bool,
    log: &mut Log,
) -> Option<Vec<(f64, f64)>> {
    if cps.len() < 3 {
        return None;
    }
    let center_lat = cps.iter().map(|c| c.lat).sum::<f64>() / cps.len() as f64;
    let center_lng = cps.iter().map(|c| c.lng).sum::<f64>() / cps.len() as f64;
    let (glat, glng) = crate::api::coord::bd09_to_gcj02(center_lat, center_lng);

    log("[track] 卫星识别跑道：拉取高德卫星瓦片…");
    let fit = match crate::track::satellite::detect_around(glat, glng, 160.0) {
        Ok(Some(fit)) => fit,
        Ok(None) => {
            log("[track] 卫星画面里没有识别到椭圆跑道，按打卡点几何反推");
            return None;
        }
        Err(e) => {
            log(&format!("[track] 卫星瓦片不可用（{e}），按打卡点几何反推"));
            return None;
        }
    };
    // 打卡点必须真的围绕这块跑道。「选了操场但点位散在校园各处」的场子，
    // 卫星图里可能恰好有一块别处的操场；直接沿用会把自由路线改成绕那块
    // 跑道，必须在这里拦掉，交回几何反推去判「不像操场」。
    let (mut near, mut total) = (0usize, 0usize);
    let (klat, klng) = (
        crate::track::geo::m_per_deg_lat(fit.center_lat),
        crate::track::geo::m_per_deg_lng(fit.center_lat),
    );
    for c in cps {
        let (clat, clng) = crate::api::coord::bd09_to_gcj02(c.lat, c.lng);
        let dx = (clng - fit.center_lng) * klng;
        let dy = (clat - fit.center_lat) * klat;
        let u = dx * fit.heading.cos() + dy * fit.heading.sin();
        let v = -dx * fit.heading.sin() + dy * fit.heading.cos();
        let q = (u / (fit.outer_major_m / 2.0)).hypot(v / (fit.outer_minor_m / 2.0));
        total += 1;
        // q<1 是场内的打卡点（「田径场中」就在内场），q 略大于 1 是
        // 落在跑道外沿点位；只有明显跑出这块场子才算不相关。
        if q <= 1.35 {
            near += 1;
        }
    }
    if near * 5 < total * 4 {
        log(&format!(
            "[track] 卫星识别到跑道，但只有 {near}/{total} 个打卡点落在跑道附近，按打卡点几何反推"
        ));
        return None;
    }

    let (blat, blng) = crate::api::coord::gcj02_to_bd09(fit.center_lat, fit.center_lng);
    let lap = 2.0 * fit.straight_m + 2.0 * std::f64::consts::PI * fit.radius_m;
    log(&format!(
        "[track] 卫星识别跑道：外框 {:.0}×{:.0}m、铺装 {:.1}m、朝向 {:.0}° → 直道 {:.0}m 半径 {:.1}m（单圈 {:.0}m）",
        fit.outer_major_m,
        fit.outer_minor_m,
        fit.width_m,
        fit.heading.to_degrees(),
        fit.straight_m,
        fit.radius_m,
        lap
    ));
    let spec = crate::track::OvalSpec {
        straight: fit.straight_m,
        radius: fit.radius_m,
        heading: fit.heading,
        laps: (distance_m / lap).max(1.0),
    };
    let mut pts = crate::track::campus_oval_track((blat, blng), &spec, sample_step_m, seed);
    snap_oval_to_checkpoints(&mut pts, cps, sample_step_m, log);

    if !stadium_cp_fits(&pts, cps, log) {
        return None;
    }
    // 按点位序模式还要求沿椭圆顺时针/逆时针首次经过的顺序与服务端数组序一致；
    // 空间环序模式按打卡点的物理角序走，椭圆天然就是这个顺序，不必再比对数组序。
    if !spatial && !stadium_point_order_ok(&pts, cps, STADIUM_ORDER_RADIUS_OVAL_M, log) {
        return None;
    }
    Some(pts)
}

/// 显式模式：按点位在操场周围的空间环序绕行，而不是按下发数组序连线。
/// 保留原始点位和编号；只改变轨迹经过这些坐标的先后。
pub(super) fn stadium_spatial_track(
    cps: &[Checkpoint],
    fence: &[(f64, f64)],
    distance_m: f64,
    sample_step_m: f64,
    seed: u64,
    log: &mut Log,
) -> Option<Vec<(f64, f64)>> {
    if cps.len() < 3 {
        log("[track] 空间顺序模式需要至少 3 个在线打卡点");
        return None;
    }
    let center_lat = cps.iter().map(|c| c.lat).sum::<f64>() / cps.len() as f64;
    let center_lng = cps.iter().map(|c| c.lng).sum::<f64>() / cps.len() as f64;
    let lat_scale = crate::track::geo::m_per_deg_lat(center_lat);
    let lng_scale = crate::track::geo::m_per_deg_lng(center_lat);
    let angle = |i: usize| {
        ((cps[i].lat - center_lat) * lat_scale).atan2((cps[i].lng - center_lng) * lng_scale)
    };
    let mut order: Vec<usize> = (0..cps.len()).collect();
    order.sort_by(|&a, &b| angle(a).total_cmp(&angle(b)));
    if let Some(first) = order.iter().position(|&i| i == 0) {
        order.rotate_left(first);
    }
    for direction in 0..2 {
        // 每轮各自一份，避免「靠只跑最后一轮」的隐式约定：将来加方向或提前
        // continue 时，第二轮的 mirror 不会把第一轮的顺序带着翻回去。
        let order = {
            let mut o = order.clone();
            if direction == 1 {
                o[1..].reverse();
            }
            o
        };
        let points: Vec<_> = order.iter().map(|&i| (cps[i].lat, cps[i].lng)).collect();
        let track =
            crate::track::spline::lap_track_through(&points, distance_m, sample_step_m, seed);
        if track.len() < 3 {
            continue;
        }
        if !fence.is_empty()
            && track
                .iter()
                .any(|p| !crate::track::fence_route::contains(fence, p.0, p.1))
        {
            continue;
        }
        if points.iter().any(|&checkpoint| {
            track
                .iter()
                .map(|&p| crate::track::geo::distance(p, checkpoint))
                .fold(f64::INFINITY, f64::min)
                > 8.0
        }) {
            continue;
        }
        let sequence = order
            .iter()
            .map(|&i| format!("#{}", i + 1))
            .collect::<Vec<_>>()
            .join("→");
        log(&format!(
            "[track] 操场空间环序：{sequence}；原始编号顺序保持不变"
        ));
        log(&format!(
            "[track] 按空间环序绕圈：{} 点，{:.0}m",
            track.len(),
            crate::track::geo::path_length(&track)
        ));
        return Some(track);
    }
    log("[track] 空间环序无法同时贴合打卡点并留在围栏内");
    None
}
/// 操场模式（续）：**按服务端点位数组序**穿过全部打卡点的闭合样条环。
///
/// 椭圆绕圈只能按「点位在环上的环序」经过打卡点，而服务端判「按顺序通过
/// 所有点位」用的是**它自己下发的数组序**。两套顺序不一致的场子（实测某校
/// 数组序 1→4→5→2→3、环序 1→2→3→4→5），椭圆绕圈必然被判乱序，操场模式
/// 只能退回路线规划——而路线规划是「折线 + 每段一条鼓出弧」，在图上是一团
/// 交叠的乱线。
///
/// 这里换一条曲线：**闭合 Hermite 环**穿过全部点位，点位按数组序排列。于是
///
/// - 首次经过序**天然**等于数组序（顺序闸自动通过）；
/// - 点位**精确**命中（插值节点，不用事后吸附，轨迹不会「凹向点位」）；
/// - 全程光滑（Hermite 在节点处切向连续，没有折角，也没有被重复插点
///   造出来的 180° 尖刺）。
pub(super) fn stadium_loop_track(
    cps: &[Checkpoint],
    fence: &[(f64, f64)],
    distance_m: f64,
    sample_step_m: f64,
    seed: u64,
    log: &mut Log,
) -> Option<Vec<(f64, f64)>> {
    if cps.len() < 3 {
        return None;
    }
    let pts: Vec<(f64, f64)> = cps.iter().map(|c| (c.lat, c.lng)).collect();
    let tr = crate::track::spline::lap_track_through(&pts, distance_m, sample_step_m, seed);
    if tr.len() < 3 {
        return None;
    }
    // 围栏内：环会摆动，摆出围栏的那条轨迹会被服务端判越界（整条作废）。
    if !fence.is_empty() {
        let out: Vec<usize> = tr
            .iter()
            .enumerate()
            .filter(|(_, p)| !crate::track::fence_route::contains(fence, p.0, p.1))
            .map(|(i, _)| i)
            .collect();
        if !out.is_empty() {
            log(&format!(
                "[track] 样条环有 {} 个点落在围栏外（首个在第 {} 个），改用路线规划",
                out.len(),
                out[0]
            ));
            return None;
        }
    }
    if !stadium_point_order_ok(&tr, cps, STADIUM_ORDER_RADIUS_LOOP_M, log) {
        return None;
    }
    log(&format!(
        "[track] 操场绕圈（按点位数组序的样条环）：{} 点，{:.0}m",
        tr.len(),
        crate::track::geo::path_length(&tr)
    ));
    Some(tr)
}

/// 椭圆分支的「首次经过」半径（米）：角点天然贴在跑道外 ≤16m。
pub(super) const STADIUM_ORDER_RADIUS_OVAL_M: f64 = 20.0;

/// 样条环分支的「首次经过」半径（米）：环精确穿过点位，只有 GPS 噪声的
/// ±2m 偏差；与报文层的命中口径 `FIXED_POINT_HIT_M` 一致。
pub(super) const STADIUM_ORDER_RADIUS_LOOP_M: f64 = 10.0;

/// 操场轨迹的「点位首次经过顺序」闸（issue #37，与长宽比闸并列，在 plan 层调用）。
///
/// 服务端「按顺序通过所有点位」是从轨迹里找每个点首次被经过的位置，再检查该
/// 序列与点位数组同序。绕圈轨迹每圈重复经过全部点，若数组序与绕圈方向不一致
/// （如 123×86 外框 5 点），首次经过序必然乱 → 回退按序串点。
///
/// `radius_m` = 「多近算经过」。
///
/// - **椭圆**：20m。操场四角点天然贴在跑道外 ≤16m，10m 会误杀真操场。
/// - **样条环**：10m。环是**精确穿过**点位的（插值节点），只有 GPS 噪声
///   （±2m）带来的偏差；而环的起点那一段会从还没轮到的点位旁边 16m 处擦过
///   ——按 20m 算就成「提前经过」，顺序闸必拒（实测首次经过序变成
///   #3→#0→#1→#2→#4）。10m 与报文层的命中口径 `FIXED_POINT_HIT_M` 一致。
pub(super) fn stadium_point_order_ok(
    pts: &[(f64, f64)],
    cps: &[Checkpoint],
    radius_m: f64,
    log: &mut Log,
) -> bool {
    let mut seen: Vec<(usize, usize)> = Vec::new();
    for (i, c) in cps.iter().enumerate() {
        if let Some(idx) = pts
            .iter()
            .position(|q| crate::track::geo::distance(*q, (c.lat, c.lng)) < radius_m)
        {
            seen.push((i, idx));
        } else {
            log(&format!(
                "[track] 操场轨迹没有 {radius_m:.0}m 内经过打卡点 #{i}，改用路线规划"
            ));
            return false;
        }
    }
    seen.sort_by_key(|x| x.1);
    // **同一下标**：两个点位被**同一个采样点**命中（相距 < radius_m）⇒
    // 两个点位的「首次经过位置」相同 ⇒ 命中归属不清（上报的 isPass/position
    // 与「经过必经点位 / 至少通过2个普通点位」这类判定都受影响）。
    // 而下面的顺序检查按数组序排完看不见这个问题（相同下标按数组序稳定
    // 排列 ⇒ 不算逆序）⇒ 必须单报。
    //
    // 只报不改：轨迹形状归几何层管（起步里程预算把挨得太近的两个点位
    // 拉开），这里硬拒只会把形状问题换成路线规划那条乱线。
    let mut dup: Vec<String> = Vec::new();
    for w in seen.windows(2) {
        if w[0].1 == w[1].1 {
            dup.push(format!("#{} 与 #{}", w[0].0, w[1].0));
        }
    }
    if !dup.is_empty() {
        log(&format!(
            "[point-order] 操场轨迹有 {} 组点位落在同一个采样点上（{}）⇒ 命中归属不清（上报的 isPass/position 会跟着乱）",
            dup.len(),
            dup.join("；")
        ));
    }
    if seen.windows(2).all(|w| w[1].0 > w[0].0) {
        return true;
    }
    let seq: Vec<String> = seen.iter().map(|x| format!("#{}", x.0)).collect();
    log(&format!(
        "[track] 操场绕圈首次经过顺序（{}）与点位数组不同序",
        seq.join("→")
    ));
    false
}

/// 吸附之后复核每个打卡点到轨迹的最终距离：
/// - 16m 内的天然贴上，16~45m 的被上面那段余弦吸附拉过来；
/// - **超过 45m 的没被吸附**——操场轨迹绕的是标准跑道，可这个点根本不在
///   跑道附近（落在场地中间、或者教学楼下）。计分跑要求经过全部打卡点，
///   这条轨迹交上去就是一次「漏打卡」，白烧提交额度还留档。
///   这种情况放弃操场形状，回退到路线规划（那条链会逐一经过 must 点），
///   并把原因打进日志，让用户知道为什么没绕圈。
pub(super) fn stadium_cp_fits(pts: &[(f64, f64)], cps: &[Checkpoint], log: &mut Log) -> bool {
    let mut max_d = 0.0f64;
    let mut bad: Option<(&str, f64)> = None;
    for c in cps {
        let mut d = f64::MAX;
        for q in pts {
            d = d.min(crate::track::geo::distance(*q, (c.lat, c.lng)));
        }
        max_d = max_d.max(d);
        if d > 45.0 && bad.is_none_or(|(_, b)| d > b) {
            bad = Some((c.name.as_str(), d));
        }
    }
    if let Some((name, d)) = bad {
        log(&format!(
            "[track] ⚠ 打卡点「{name}」距操场轨迹 {d:.0}m，超过吸附上限 45m，绕圈不会经过它；",
        ));
        log("[track] ⚠ 计分跑会被判漏打卡，操场形状放弃，改走按序样条环（会逐一经过打卡点）");
        return false;
    }
    log(&format!("[track] 打卡点贴合：距轨迹最远 {max_d:.1}m"));
    true
}
