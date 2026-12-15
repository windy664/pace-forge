//! 固定点（必到点）处理。
//!
//! 服务端要求先打卡若干固定点，这里负责命中判定、ID 分配与降级模式。

use serde::Serialize;
use serde_json::Value;

use crate::track::TrackPoint;

/// 打卡点（必到点）。
///
/// 坐标与名字对齐服务端 `points` 接口返回的原始结构：点位响应是
/// `{lon, lat, isFixed, pointName, glon, glat}`，服务端要靠这套字段把轨迹
/// 和它自己发的打卡点对上号；只回传 lat/lon 时它认不出是同一个点，
/// `按顺序通过所有点位` 就会判 False（实测 6 条全中）。
///
/// **这里只放「是哪个点」，不放任何序号类字段。** `position` / `id` /
/// `isFixed` / `flag` 全部由 [`fixed_point_items`] 统一发号，原因见那个函数
/// 的注释和 docs/fix/FIXED-POINT-PARITY.md：早先 `position` 由调用方填成「该点在轨迹
/// 数组里的首次经过下标」（实测 0/71/88/170/51），而真机是 0..N-1 的连续
/// 序号，App 详情页拿它排序/当索引，非连续值就只显示得出其中一部分点位。
#[derive(Debug, Clone)]
pub struct FixedPoint {
    /// BD-09 纬度。
    pub lat: f64,
    /// BD-09 经度。
    pub lon: f64,
    /// 点名。
    pub point_name: String,
    /// GCJ-02 纬度。
    pub glat: f64,
    /// GCJ-02 经度。
    pub glon: f64,
    /// 服务端下发的 `isFixed`：1 = 固定打卡点（校门闸机这类），0 = 普通途经点。
    ///
    /// 早先这里没这个字段，`fixed_point_items` 用 `position == 0` 猜——「按经过
    /// 顺序排第一的那个就是固定点」。能对上真机纯属巧合：真机 rrid 1328288734
    /// 的固定点（id 81「北门」）恰好就是第一个经过的。
    ///
    /// 一旦服务端把固定点排在别的位置，我们就标错点，App 详情页会用另一种
    /// 样式（橙色圆点）渲染那个 `isFixed=1` 的点——用户看到的是「五个点位里
    /// 有一个颜色不对，而且位置也不对」。
    ///
    /// 证据等级：FridaDump 包内**没找到任何 `setIsFixed` 写入点**，取值确实来自
    /// 服务端下发；但该类包有 native 抽取盲区，这条不能反过来当成「服务端一定
    /// 会下发、我们必发 0」的证明——原样透传才是安全的做法。
    pub is_fixed: i64,
}

/// 必到点 `id` 的起始值。
///
/// **从 1 起**（即 `id` = 1..N），不是 81 起。
///
/// 改成 81 的依据是真机样本 rrid 1328288734（`obs_real_20261002.json`）的
/// 五个必到点是 81/82/83/84/85。但那份样本**从来没配过 App 截图**；而实测
/// 把项目退回到 11-11 那个 commit（`13f7fdf`，`id` 从 1 起）跑出来的记录
/// `rrid=1367193178`，App 里**五个点位全都画出来了**，改成 81 起之后只剩 4 个。
///
/// 同为真机数据，一份是 81 起、一份是 1 起（辛厚泽 11-11 的 400..404 又是另一
/// 个量级），说明这个字段的值本身不承载语义，但**大数会让 App 少画点**——
/// 具体原因在 App 侧没查到（壳保护，反编译不出渲染逻辑），以实测为准。
pub const FIXED_POINT_ID_BASE: i64 = 1;

/// 「轨迹经过这个必到点」的判定半径（米）。
///
/// **客户端自己的判定是 50m**（`FivePointPlugin.OooOOOO` 里
/// `if (v2 <= 50.0)`，double 位模式 0x4049000000000000；另有一档 60m 用于
/// 「正在接近」提示）。这里故意取得比它严：
///
/// 我们发出去的 `position` 是「首次经过的轨迹点下标」，planner 只会在
/// 15m 内把采样点吸附到点位坐标。如果按 50m 判命中，position 就会指向一个
/// 离点位几十米的点，App/服务端拿到这个下标去核对反而更容易判「没经过」。
///
/// 所以：10m 是**报文层**的保守值，不是对客户端阈值的误读。
pub const FIXED_POINT_HIT_M: f64 = 10.0;

// ── 速度单位 newtype（issue #38）─────────────────────────────────────────
//
/// 严格半径开关：配置 `run.fixed_strict`（`PACE_FIXED_STRICT=1`）时只认
/// 10 米内、不放开半径。
pub(super) fn fixed_strict() -> bool {
    crate::config::global().run.fixed_strict
}

/// 必到点 → `fivePointJson` 的内层点位数组（真机形状）。
///
/// 逐字段对齐真机 rrid 1328288734（`evidence/obs_real_20261002.json`）：
///
/// ```text
/// position 0 北门   id=81 isFixed=1 isPass=true state=0 flag=1790913882164
/// position 1 2 号楼西   id=82 isFixed=0 isPass=true state=0 flag=1790913882164
/// ...        position 4 2 号楼西南 id=85 isFixed=0 isPass=true state=0 flag=...
/// ```
///
/// 三条硬规则，都是「填错了 App 详情页就只显示一部分点位」：
///
/// 1. `position` = **0..N-1 的连续序号**，按轨迹实际途经顺序编号；数组也按
///    同一个顺序排，使「数组下标 == position」。早先这里填的是该点的首次
///    经过轨迹下标（0/71/88/170/51），非连续也不递增，App 排序/取下标直接
///    错位。
/// 2. `isFixed` **原样下发服务端标记**（`f.is_fixed`），不按「排序第一个」
///    猜。真机样本里五个点只有首点为 1，但那是服务端的决定，不是我们的规则；
///    早先按 position==0 硬写 1 会把服务端标记压平（见 `FixedPoint::is_fixed`）。
/// 3. `id` 从 [`FIXED_POINT_ID_BASE`]（81）起连续递增；`flag` 全场同值，
///    等于本场起始毫秒戳（上一轮已对齐，别改回逐点时间）。
///
/// `isPass` 用「轨迹是否真的经过它」判断：真机五个点全经过，所以全 true；
/// 我们按真实匹配结果填，没经过的点标 false（同时 `flow` 的点位顺序自检
/// 会把这种情况打出来），不再无条件发 true。
/// `fivePointJson` 里的单个点位（#38 serde 试点）。
///
/// 字段**声明顺序就是报文键序**（`serde_json` 开了 `preserve_order`）：照 11-11
/// 那版 `lon` 开头的排法，App 若按位置解析，顺序错一个字段就少画点。原来
/// 靠手拼 `json!` 时把键序写在注释里让人记，现在由 struct 声明钉死。
#[derive(Debug, Clone, Serialize)]
pub struct FixedPointItem<'a> {
    /// BD-09 经度。
    pub lon: f64,
    /// BD-09 纬度。
    pub lat: f64,
    /// 0 普通 / 1 必经。策略见 [`fixed_marks`]（#37 三档开关 + auto 规则）。
    #[serde(rename = "isFixed")]
    pub is_fixed: i64,
    #[serde(rename = "pointName")]
    /// 点名。
    pub point_name: &'a str,
    /// GCJ-02 经度。
    pub glon: f64,
    /// GCJ-02 纬度。
    pub glat: f64,
    /// 该点在轨迹里的**首次经过下标**；没经过时用 rank 占位，不发 null。
    pub position: i64,
    /// 起跑时间戳（毫秒），真机报文如此。
    pub flag: i64,
    /// 点位 id：固定基数加上名次。
    pub id: i64,
    /// 给 App 详情页画绿点用，**恒 true**（服务端不认这个字段，它自己从轨迹判）。
    #[serde(rename = "isPass")]
    pub is_pass: bool,
    /// 恒为 0。
    pub state: i64,
}

/// 把必到点转成 `fivePointJson` 的内层点位数组（JSON 值形式）。
///
/// # Panics
///
/// 只在内部不变量被破坏时 panic（下标依赖调用方已校验的长度）；
/// 通过公开入口的正常输入不会走到。
#[must_use]
pub fn fixed_point_items(fixed: &[FixedPoint], track: &[TrackPoint], flag_ms: i64) -> Vec<Value> {
    // 每个点的首次经过下标；None = 轨迹没经过它
    let hits: Vec<Option<usize>> = fixed
        .iter()
        .map(|f| {
            track.iter().position(|t| {
                crate::track::geo::distance((t.lat, t.lon), (f.lat, f.lon)) < FIXED_POINT_HIT_M
            })
        })
        .collect();

    // 途经顺序 = 首次经过下标升序；没经过的点按调用方给的顺序排到最后。
    // 排序必须稳定（`sort_by` 是稳定排序），这样同下标/同未经过的点之间
    // 保持原序，报文可复现。
    let mut order: Vec<usize> = (0..fixed.len()).collect();
    order.sort_by(|&a, &b| match (hits[a], hits[b]) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(&b),
    });

    // isFixed 下发列表（issue #37 三档开关 + auto 规则），与 fixed 同序。
    let marks = fixed_marks(&fixed.iter().map(|f| f.is_fixed).collect::<Vec<i64>>());

    order
        .iter()
        .enumerate()
        .map(|(rank, &i)| {
            let f = &fixed[i];
            // `position` 填**该点在轨迹里的首次经过下标**，不是 0..N-1 连续序号。
            //
            // 11-13 那次（d17f844）把它改成连续序号，理由是「非连续不递增，
            // App 排序/取下标会错位」——那是推论，没验证过。实际数据正好相反：
            //
            //   伊木郎 11-11 那条（App 显示 5 个点）：position = 0 / 30 / 46 / 106 / 189
            //   改成连续序号之后（11-16 起，App 只显示 4 个）：position = 0 1 2 3 4
            //
            // 也就是说 App 要的就是轨迹下标。没经过的点（hits 为 None）退回用
            // rank 占位，避免 null。
            // glat/glon 缺失（0）时由 BD-09 反算：真机两套坐标都是真值，
            // 发 0 等于告诉服务端「这个点没有 GCJ 坐标」，点位可能被丢掉。
            let (glat, glon) = if f.glat != 0.0 && f.glon != 0.0 {
                (f.glat, f.glon)
            } else {
                crate::api::coord::bd09_to_gcj02(f.lat, f.lon)
            };
            // 键序按真机那样字母序排（serde_json 开了 preserve_order，顺序
            // 由宏里的书写次序决定），与真机样本逐字节一致。
            // 键序照 11-11 那版（`lon` 开头），不是字母序。
            //
            // 字母序是照真机样本 1328288734 排的；但实测能画全 5 个点的是
            // 11-11 那版，它发的是 lon/lat/isFixed/pointName/glon/glat/
            // position/flag/id/isPass/state。`preserve_order` 开着，键序直接
            // 决定序列化字节，App 若按位置解析就会差一个字段。
            // 键序、字段集由 `FixedPointItem` 的声明钉死（#38 serde 试点）。
            // `isPass` 恒 true：给 App 详情页画绿点用，服务端不认它（自己从
            // 轨迹判）。早先按严格 10m 命中发，起点/灰点占掉采样点那个必然
            // false → App 画橙；同类实现 Inverx 也是恒 true。
            let item = FixedPointItem {
                lon: f.lon,
                lat: f.lat,
                is_fixed: marks[i],
                point_name: &f.point_name,
                glon,
                glat,
                position: hits[i].map_or(rank as i64, |h| h as i64),
                flag: flag_ms,
                id: FIXED_POINT_ID_BASE + rank as i64,
                is_pass: true,
                state: 0,
            };
            // The struct holds only numbers, bools and strings, so serialization cannot fail.
            #[expect(clippy::expect_used, reason = "struct of plain scalar fields")]
            let v = serde_json::to_value(&item).expect("FixedPointItem serializes infallibly");
            v
        })
        .collect()
}

/// 是否把全部点位伪装成「普通点」（对照实验用）。
/// `isFixed` 下发策略（issue #37）。
///
/// - `Auto`（默认）：服务端标了必经点就保留 ≥1 个 `isFixed=1`、同时保证 ≥2 个
///   普通点，让「经过必经点位」和「按顺序」两条规则同时满足、有效次数才计；
///   服务端没标必经点则全 0。
/// - `AllNormal`：全 0（复现「详情页 5 绿但次数 0」的对照实验）。
/// - `FollowServer`：原样跟随服务端标记。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FixedPointMode {
    /// 服务端标了必经点就至少保留一个 `isFixed=1`，否则全按普通点。
    Auto,
    /// 全部发普通点（`isFixed=0`）。
    AllNormal,
    /// 完全按服务端下发的 `isFixed`。
    FollowServer,
}

/// 固定点口径：配置 `run.fixed_point`（env `PACE_FIXED_POINT=auto|all0|server`；
/// 旧变量 `PACE_FORCE_NORMAL_POINT` 0→server / 1→all0 的兼容在配置层完成）。
#[must_use]
pub fn fixed_point_mode() -> FixedPointMode {
    match crate::config::global().run.fixed_point {
        crate::config::FixedPoint::AllNormal => FixedPointMode::AllNormal,
        crate::config::FixedPoint::FollowServer => FixedPointMode::FollowServer,
        crate::config::FixedPoint::Auto => FixedPointMode::Auto,
    }
}

/// 兼容旧调用：仅 `AllNormal` 时为 true（flow 的点位顺序日志用它判断服务端是否判顺序）。
#[must_use]
pub fn force_normal_point() -> bool {
    fixed_point_mode() == FixedPointMode::AllNormal
}

/// 按模式把服务端 `is_fixed` 映射成下发的 `isFixed` 列表（与输入同序）。
#[must_use]
pub fn fixed_marks(server: &[i64]) -> Vec<i64> {
    match fixed_point_mode() {
        FixedPointMode::AllNormal => vec![0; server.len()],
        FixedPointMode::FollowServer => server.to_vec(),
        FixedPointMode::Auto => auto_fixed_marks(server),
    }
}

/// Auto 规则：有必经点就保留 ≥1 个、并保证 ≥2 个普通点；点数不足 3 无法同时
/// 满足两条约束时原样跟随。服务端没标必经点则全 0。
pub fn auto_fixed_marks(server: &[i64]) -> Vec<i64> {
    let is_fixed = |v: i64| v == 1 || v == 2;
    if server.len() < 3 || !server.iter().any(|&v| is_fixed(v)) {
        return vec![0; server.len()];
    }
    let mut out = server.to_vec();
    // 普通点不足 2 个：从后往前把必经点降级成 0，但始终保留 ≥1 个必经点。
    let mut normals = out.iter().filter(|&&v| !is_fixed(v)).count();
    let mut fixed_left = out.iter().filter(|&&v| is_fixed(v)).count();
    for v in out.iter_mut().rev() {
        if normals >= 2 {
            break;
        }
        if is_fixed(*v) && fixed_left > 1 {
            *v = 0;
            normals += 1;
            fixed_left -= 1;
        }
    }
    out
}

/// `fixed_point_json` envelope 里的 `runAreaId` 该发什么。
///
/// 真机 rrid 1328288734 这份对象（`evidence/obs_real_20261002.json` 的
/// `fixed_point_json`）里是 `-1`，真实围栏 id（1668）**只**出现在
/// `geoFencesJson[0].id` 里。我们原来发真实 id（1668），与真机不一致。
///
/// 影响面：这个字段只决定报文长相——
///
/// - 围栏**匹配**不靠它：选中哪个围栏由 `fence::select_by_anchor` 按锚点
///   落在哪个环内决定，`SelectedFence::run_area_id` 只是往下游当报文值；
/// - 提交报文顶层那个 `runAreaId`（`save_record`）**不动**，仍发真实 id：
///   那是另一个接口的字段，手里没有真机样本证明它也发 -1，改它等于拿一次
///   真实提交去赌。要改得等抓到真机 `save/record` 的 body。
///
/// 要退回旧行为（发 -1）做对照实验时设 `PACE_RUN_AREA_ID=-1`。
#[must_use]
pub fn payload_run_area_id(real: i64) -> i64 {
    // 默认发**真实围栏 id**（1668），不是 -1。
    //
    // 改成 -1 的依据是 10-02 那份真机样本（rrid 1328288734），可那份样本
    // 从来没配过 App 截图。有截图的那条（伊木郎 11-11，App 显示 5 个点）发的是
    // 1668。两处一起退回那个形态：`runAreaId` 发真实 id，`geoFencesJson`
    // 只发 `points`（见 `fence::geo_fence_json`）。
    //
    // `PACE_RUN_AREA_ID=-1`（配置 run.run_area_id）能切回旧行为，方便对比。
    match crate::config::global().run.run_area_id {
        Some(-1) => -1,
        _ => real,
    }
}
