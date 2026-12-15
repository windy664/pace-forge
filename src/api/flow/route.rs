//! 路网与瓦片路线规划。
//!
//! 优先沿 OSM 路网走，路网不可用时退回瓦片路网；两条支路失败时
//! 都返回 `None`，由调用方决定下一步。

/// 尝试沿 OSM 真实道路规划。任何一步失败都返回 None（静默降级）。
pub(super) fn try_route_on_roads(
    fence: &[(f64, f64)],
    must: &[(f64, f64)],
    want_m: f64,
    seed: u64,
    log: &mut dyn FnMut(&str),
) -> Option<crate::track::fence_route::FenceRoute> {
    use crate::track::roadnet;
    let bbox = roadnet::bbox_of(fence, 80.0);
    log("[roads] 拉 OSM 路网…（单端点 10 秒超时）");
    let t0 = std::time::Instant::now();
    let net = match roadnet::fetch(bbox) {
        Ok(n) => n,
        Err(e) => {
            log(&format!("[roads] 拉路网失败（{e}），改用几何规划"));
            return None;
        }
    };
    let clipped = net.clip_to_fence(fence);
    let total = clipped.total_length_m();
    if clipped.is_empty() || total < 300.0 {
        log(&format!(
            "[roads] OSM 在该校区只有 {total:.0}m 可用道路，改走几何规划"
        ));
        return None;
    }
    log(&format!(
        "[roads] 路网 {total:.0}m（用时 {:.1}s），按真实道路规划",
        t0.elapsed().as_secs_f64()
    ));
    let start = must.first().copied().unwrap_or(fence[0]);
    match roadnet::route_on_roads(&clipped, start, must, want_m, seed) {
        Ok(r) => {
            // 质量门槛：路网只有几百米时，凑里程会「跳」到另一段路上，
            // 造成几十上百米的瞬移（实测 125m）。这种轨迹服务端一眼判异常，
            // 宁可退回几何规划。
            let max_gap = r
                .points
                .windows(2)
                .map(|w| crate::track::geo::distance(w[0], w[1]))
                .fold(0.0f64, f64::max);
            if max_gap > 50.0 {
                log(&format!(
                    "[roads] 路网仅 {total:.0}m，拼接出 {max_gap:.0}m 的跳变，\
                     改用几何规划"
                ));
                return None;
            }
            Some(crate::track::fence_route::FenceRoute {
                points: r.points,
                length_m: r.length_m,
                lines: 1,
            })
        }
        Err(e) => {
            log(&format!("[roads] 沿路规划失败（{e}），改用几何规划"));
            None
        }
    }
}

/// 第二级路网来源：高德瓦片。
///
/// OSM 在国内校园基本是空白，`try_route_on_roads` 十有八九降级到几何规划。
/// 但这类学校在地图 App 上是有路的——服务端用的就是高德底图，同一套瓦片
/// 直接可见。这里把瓦片截图里的白色路面提成路网，再走同一个沿路规划器。
///
/// 与 OSM 那条路的区别只有数据来源；产出同样是 `FenceRoute`，下游不用
/// 区分。质量门槛也照搬：拼接跳变超过 50m 就放弃，宁可退回几何规划。
pub(super) fn try_route_on_tiles(
    fence: &[(f64, f64)],
    must: &[(f64, f64)],
    want_m: f64,
    seed: u64,
    log: &mut dyn FnMut(&str),
    // 终点是用户指定的点时禁止末尾折返（见 `route_through_ex`）
    end_is_fixed: bool,
) -> Option<crate::track::fence_route::FenceRoute> {
    use crate::track::{roadnet, tileroad};
    let bbox = roadnet::bbox_of(fence, 60.0);
    log("[tiles] 拉高德瓦片路网…");
    let mut net = match tileroad::fetch_roadnet(bbox) {
        Ok(n) => n,
        Err(e) => {
            log(&format!("[tiles] 瓦片路网没拿到（{e}），改用宽松掩膜重试"));
            match tileroad::fetch_roadnet_relaxed(bbox) {
                Ok(n) => n,
                Err(e2) => {
                    log(&format!("[tiles] 宽松掩膜也没拿到（{e2}）"));
                    return None;
                }
            }
        }
    };
    let mut clipped = net.clip_to_fence(fence);
    let mut total = clipped.total_length_m();
    // 严格掩膜只认近乎纯白，校园内部路常是浅灰，整片被漏掉。覆盖不够时
    // 用宽松掩膜重来一遍，谁提得多用谁；两套都过下游的质量门槛。
    if total < 300.0 {
        log(&format!("[tiles] 严格掩膜只有 {total:.0}m，用宽松掩膜重试"));
        if let Ok(relaxed_net) = tileroad::fetch_roadnet_relaxed(bbox) {
            let relaxed_clipped = relaxed_net.clip_to_fence(fence);
            let relaxed_total = relaxed_clipped.total_length_m();
            if relaxed_total > total {
                log(&format!(
                    "[tiles] 宽松掩膜提到 {relaxed_total:.0}m（严格 {total:.0}m），用它"
                ));
                net = relaxed_net;
                clipped = relaxed_clipped;
                total = relaxed_total;
            }
        }
    }
    if clipped.is_empty() || total < 300.0 {
        log(&format!(
            "[tiles] 瓦片上只有 {total:.0}m 可用道路，改走几何规划"
        ));
        return None;
    }
    log(&format!("[tiles] {}", net.source));
    log(&format!("[tiles] 围栏内路网 {total:.0}m，按瓦片道路规划"));

    let start = must.first().copied().unwrap_or(fence[0]);
    // 路线走 A* 最短路：不走死胡同、不绕冤枉路，只在打卡点之间连最合理的
    // 一条。之前试过贪心漫游，虽然形状自然了，但会钻进支路再折返——那是
    // 为了凑里程而绕路，不是人跑步的样子。
    //
    // 「不生硬」交给 soften：横向摆动 + 轻度平滑，让轨迹偏离道路中心线。
    let graph = tileroad::build_graph(&clipped, 25.0);
    let _ = start;
    let _ = seed;
    // 把 must 里的点投影到最近的道路节点。
    //
    // `route_through` 只沿道路节点走，25m 内没有节点时会直接忽略那个点；
    // 用户选的终点常落在草坪/楼前，于是「路网跑完停在边界、收尾拉一条
    // 632m 直线」——既不在路上又容易被判跳变。这里先吸附，直线段就只剩
    // 节点到终点的几十米。打卡点不吸（它们本来就在路上，且被 30m 校验守着）。
    let mut snapped: Vec<(f64, f64)> = must.to_vec();
    if let Some(last) = snapped.last_mut() {
        let mut best = (f64::MAX, (0.0, 0.0));
        for n in &graph.nodes {
            let d = crate::track::geo::distance(*n, *last);
            if d < best.0 {
                best = (d, *n);
            }
        }
        if best.0 <= 120.0 {
            *last = best.1;
            log(&format!(
                "[tiles] 终点投影到最近道路节点，直线段从 {:.0}m 缩到 {:.0}m",
                best.0, best.0
            ));
        }
    }
    // 指定终点时禁止末尾折返（折返会把末端带回几百米外）
    match tileroad::route_through_ex(&graph, &snapped, want_m, end_is_fixed) {
        Ok(points) => {
            let max_gap = points
                .windows(2)
                .map(|w| crate::track::geo::distance(w[0], w[1]))
                .fold(0.0f64, f64::max);
            let length_m = points
                .windows(2)
                .map(|w| crate::track::geo::distance(w[0], w[1]))
                .sum::<f64>();
            if max_gap > 50.0 {
                log(&format!("[tiles] 走出 {max_gap:.0}m 的跳变，改用几何规划"));
                return None;
            }
            // 只在「明显短于目标」时判为图不连通。
            //
            // 原来用 abs() 判双向 25%，结果闭环绕行把一圈拉到 2767m（超出
            // 38%）也被拦掉，整条瓦片路网被丢弃、退回几何规划——用户看到
            // 的「乱跑」就是几何规划那条路。长一点由内部截断处理，不该拒绝。
            if length_m < want_m * 0.6 {
                log(&format!(
                    "[tiles] 图上只走出 {length_m:.0}m（目标 {want_m:.0}m），图不连通，改用几何规划"
                ));
                return None;
            }
            log(&format!(
                "[tiles] 沿瓦片道路 {length_m:.0}m（目标 {want_m:.0}m）"
            ));
            Some(crate::track::fence_route::FenceRoute {
                points,
                length_m,
                lines: 1,
            })
        }
        Err(e) => {
            log(&format!("[tiles] 图上走不通（{e}）"));
            None
        }
    }
}
