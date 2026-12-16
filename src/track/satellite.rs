//! 卫星影像跑道识别。
//!
//! 高德卫星瓦片（`style=6`）里，田径跑道是一圈颜色鲜明、形状固定的
//! 椭圆环：红色橡胶跑道最典型，部分学校用蓝色。几何反推（打卡点外框 ×
//! 系数）只能猜尺寸——点位可能落在内场、外沿或跑道正中，同一块场子
//! 能推出差一倍的半径。卫星图直接量外沿，尺寸和朝向都更准。
//!
//! 流程：瓦片 → 颜色掩膜 → 闭运算 → 最大连通域 → PCA 主轴 →
//! 环带校验（角度覆盖、径向位置、内场不是同色）→ 外框尺寸 → 跑道参数。
//!
//! 只做**识别**：拉瓦片、解析像素、拟合几何。放不放得下打卡点、顺序
//! 是否成立，仍由 `api::flow::stadium` 判断。
//!
//! 坐标：高德瓦片是 GCJ-02 网格，入参和出参都用 GCJ-02；调用方负责和
//! 打卡点的 BD-09 互转。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use image::{Rgb, RgbImage};

use crate::error::{Error, ErrorKind};

/// 缩放级别。z18 在纬度 34° 约 0.49 m/px，8 条道宽约 20px，跑道的
/// 边线、内场和朝向都能分开；z17 只剩 ~10px，椭圆拟合误差明显变大。
const ZOOM: u8 = 18;

/// 卫星瓦片域名。与路网瓦片（`webrd0*`）分开，`style=6` 是影像底图。
const TILE_HOSTS: [&str; 4] = [
    "https://webst01.is.autonavi.com/appmaptile?style=6",
    "https://webst02.is.autonavi.com/appmaptile?style=6",
    "https://webst03.is.autonavi.com/appmaptile?style=6",
    "https://webst04.is.autonavi.com/appmaptile?style=6",
];

/// 单张瓦片的超时。和路网瓦片同一量级：正常几十毫秒，6 秒足够。
const TILE_TIMEOUT: Duration = Duration::from_secs(6);

/// 四个域名全失败后的冷却，避免同一轮生成里逐张等超时。
const DOWN_COOLDOWN_MS: u64 = 600_000;

/// 一次识别最多拉多少张瓦片。搜索半径 260m 最多 4×4 张，留足余量。
const MAX_TILES: usize = 36;

static DOWN_AT_MS: AtomicU64 = AtomicU64::new(0);

/// 瓦片搜索半径：默认覆盖一个 400m 跑道外框（177×92.5m）再留一圈余量。
const DEFAULT_SEARCH_RADIUS_M: f64 = 160.0;

/// 识别出的跑道几何（GCJ-02）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OvalFit {
    /// 跑道中心纬度（GCJ-02）。
    pub center_lat: f64,
    /// 跑道中心经度（GCJ-02）。
    pub center_lng: f64,
    /// 长轴朝向，弧度；0 表示正东，逆时针为正。
    pub heading: f64,
    /// 外沿长轴长度，米。
    pub outer_major_m: f64,
    /// 外沿短轴长度，米。
    pub outer_minor_m: f64,
    /// 直道长度，米（第 1 道运行口径）。
    pub straight_m: f64,
    /// 第 1 道弯道半径，米（内突沿外 0.30m）。
    pub radius_m: f64,
    /// 跑道铺装宽度（内沿到外沿），米。
    pub width_m: f64,
}

/// 在给定 GCJ-02 点周围识别椭圆跑道。
///
/// `half_extent_m` 是搜索窗口的半边长，默认 [`DEFAULT_SEARCH_RADIUS_M`]。
/// 返回 `Ok(None)` 表示瓦片正常但画面里没有像跑道的椭圆环；瓦片拉取失败
/// 返回 `Err`，由调用方决定是否回退到几何反推。
///
/// # Errors
///
/// 失败时返回 [`Error`]，`ErrorKind` 区分网络与协议错误。
pub fn detect_around(
    center_lat: f64,
    center_lng: f64,
    half_extent_m: f64,
) -> Result<Option<OvalFit>, Error> {
    let half = if half_extent_m > 0.0 {
        half_extent_m.clamp(120.0, 320.0)
    } else {
        DEFAULT_SEARCH_RADIUS_M
    };
    let mpp = meters_per_pixel(center_lat);
    let dlat = half / crate::track::geo::m_per_deg_lat(center_lat);
    let dlng = half / crate::track::geo::m_per_deg_lng(center_lat);

    let (fx0, fy0) = lnglat_to_tile(center_lat + dlat, center_lng - dlng);
    let (fx1, fy1) = lnglat_to_tile(center_lat - dlat, center_lng + dlng);
    let x0 = fx0.floor() as i32;
    let x1 = fx1.floor() as i32;
    let y0 = fy0.floor() as i32;
    let y1 = fy1.floor() as i32;
    let cols = (x1 - x0 + 1).max(1) as usize;
    let rows = (y1 - y0 + 1).max(1) as usize;
    if cols * rows > MAX_TILES {
        return Err(ErrorKind::protocol(format!(
            "卫星识别窗口 {cols}×{rows} 张瓦片，超过上限 {MAX_TILES}"
        )));
    }

    let mut mosaic = RgbImage::new((cols * 256) as u32, (rows * 256) as u32);
    for (row, ty) in (y0..=y1).enumerate() {
        for (col, tx) in (x0..=x1).enumerate() {
            let tile = fetch_tile(tx, ty)?;
            image::imageops::replace(&mut mosaic, &tile, (col * 256) as i64, (row * 256) as i64);
        }
    }

    let Some(fit) = fit_oval(&mosaic, mpp) else {
        return Ok(None);
    };

    // 拼接图左上角的世界像素 → 经纬度。z18 的 Web Mercator 网格是
    // 世界像素线性于经度、对纬度取对数，反算用标准公式。
    let n = f64::from(1u32 << ZOOM);
    let world_px = n * 256.0;
    let wx = f64::from(x0 * 256) + fit.center_x;
    let wy = f64::from(y0 * 256) + fit.center_y;
    let lng = wx / world_px * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * wy / world_px))
        .sinh()
        .atan()
        .to_degrees();

    Ok(Some(OvalFit {
        center_lat: lat,
        center_lng: lng,
        heading: fit.heading,
        outer_major_m: fit.major_m,
        outer_minor_m: fit.minor_m,
        straight_m: fit.straight_m,
        radius_m: fit.radius_m,
        width_m: fit.width_m,
    }))
}

/// 像素空间的拟合结果，中心点还是拼接图坐标。
struct FitPx {
    center_x: f64,
    center_y: f64,
    heading: f64,
    major_m: f64,
    minor_m: f64,
    width_m: f64,
    straight_m: f64,
    radius_m: f64,
}

/// 一张卫星拼接图里找最像跑道的椭圆环。
///
/// `mpp` 是米/像素。返回的是像素坐标 + 米制几何，地理换算留给调用方。
fn fit_oval(img: &RgbImage, mpp: f64) -> Option<FitPx> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 64 || h < 64 || mpp <= 0.0 {
        return None;
    }
    let mask: Vec<bool> = img
        .pixels()
        .map(|Rgb([r, g, b])| is_track_color(*r, *g, *b))
        .collect();
    let mask = close_gaps(&mask, w, h, 2);

    // 环带最小面积：400 m²。小场（约 200m 一圈、4 条道）铺装也有
    // 1200 m² 以上，这个门槛只用来排掉零星红点。
    let min_px = (400.0 / (mpp * mpp)).ceil() as usize;
    let components = components(&mask, w, h, min_px);

    let (cx0, cy0) = (w as f64 / 2.0, h as f64 / 2.0);
    let mut best: Option<(f64, FitPx)> = None;
    for pts in &components {
        let Some(fit) = fit_candidate(pts, &mask, w, h, mpp) else {
            continue;
        };
        let d = (fit.center_x - cx0).hypot(fit.center_y - cy0);
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, fit));
        }
    }
    if let Some((_, fit)) = best {
        return Some(fit);
    }

    // 铺装色环拼不出整圈时，退一步从内场反推：跑道里圈就是内场的外沿。
    // 暗红/褐色铺装被树荫、看台阴影挡掉一半时，整圈拟合必然失败，而内场
    // 是一大块均匀低饱和区域，量它的椭圆再外扩铺装宽度更稳。
    fit_infield(img, mpp)
}

/// 内场草地/球场色：灰度绿，低饱和，亮度居中。
///
/// 需要和鲜绿的树冠区分开：树冠 `G-R` 常大于 25、饱和度高；内场是灰绿，
/// `|G-R|` 很小、饱和度低。跑道铺装是暖色（R 明显高于 G/B），也不会被判成内场。
fn is_infield_color(r: u8, g: u8, b: u8) -> bool {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let sat = max - min;
    let value = max;
    g >= r - 4 && g >= b - 6 && g - r <= 18 && (80..=170).contains(&value) && sat <= 34
}

/// 从内场草地反推跑道椭圆。
///
/// 内场区域量出来的是跑道**内沿**；外沿 = 内沿 + 2×铺装宽度。绝大多数校园
/// 田径场是标准 400m，内沿短轴约 73m；命中就按标准尺寸画，避免树荫削掉
/// 长轴两端导致整圈偏短。
fn fit_infield(img: &RgbImage, mpp: f64) -> Option<FitPx> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let raw: Vec<bool> = img
        .pixels()
        .map(|Rgb([r, g, b])| is_infield_color(*r, *g, *b))
        .collect();
    let field = close_gaps(&raw, w, h, 2);
    // 开运算削掉伸进来的树冠/看台支角，否则外框被撑大。
    let field = open_mask(&field, w, h, 4);

    let min_px = (1500.0 / (mpp * mpp)).ceil() as usize;
    let components = components(&field, w, h, min_px);
    let (cx0, cy0) = (w as f64 / 2.0, h as f64 / 2.0);
    let mut best: Option<(f64, Vec<(usize, usize)>)> = None;
    for pts in components {
        let n = pts.len() as f64;
        let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0usize, usize::MAX, 0usize);
        for &(y, x) in &pts {
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        let (bw, bh) = ((x1 - x0 + 1) as f64, (y1 - y0 + 1) as f64);
        if n / (bw * bh) < 0.55 {
            continue; // 太稀疏，不像一整块内场
        }
        let ccx = pts.iter().map(|p| p.1 as f64).sum::<f64>() / n;
        let ccy = pts.iter().map(|p| p.0 as f64).sum::<f64>() / n;
        let d = (ccx - cx0).hypot(ccy - cy0);
        if d > 120.0 / mpp {
            continue; // 离中心太远
        }
        if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, pts));
        }
    }
    let (_, pts) = best?;

    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p.1 as f64).sum::<f64>() / n;
    let cy = pts.iter().map(|p| p.0 as f64).sum::<f64>() / n;
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for &(y, x) in &pts {
        let dx = x as f64 - cx;
        let dy = cy - y as f64;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let mut heading = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let ux0 = (heading.cos(), heading.sin());
    let vx0 = (-heading.sin(), heading.cos());
    let (mut l1, mut l2) = project_extents(&pts, cx, cy, ux0, vx0);
    if l2 > l1 {
        std::mem::swap(&mut l1, &mut l2);
        heading += std::f64::consts::FRAC_PI_2;
    }
    if heading > std::f64::consts::FRAC_PI_2 {
        heading -= std::f64::consts::PI;
    } else if heading <= -std::f64::consts::FRAC_PI_2 {
        heading += std::f64::consts::PI;
    }
    let ux = (heading.cos(), heading.sin());
    let vx = (-heading.sin(), heading.cos());

    let inner_major = l1 * mpp;
    let inner_minor = l2 * mpp;
    if !(110.0..=180.0).contains(&inner_major) || !(50.0..=95.0).contains(&inner_minor) {
        return None;
    }
    let ratio = inner_major / inner_minor.max(1e-6);
    if !(1.5..=2.7).contains(&ratio) {
        return None;
    }
    // 内场外面必须真的有一圈跑道铺装：中线圆环上暖色（R-B 偏大）像素占比够高，
    // 才认作「被跑道围住的内场」，否则只是一块普通草地。
    let width = 9.76; // 8 道 × 1.22m
    let a_in = l1 / 2.0;
    let b_in = l2 / 2.0;
    let a_mid = a_in + width / 2.0 / mpp;
    let b_mid = b_in + width / 2.0 / mpp;
    let warm = track_ring_warm_fraction(img, cx, cy, a_mid, b_mid, ux, vx);
    if warm < 0.35 {
        return None;
    }

    // 标准 400m 内沿约 157×73m。树荫常削掉长轴端头，所以用短轴（73m）判定，
    // 命中就按标准尺寸给，长轴按标准补全。
    if (66.0..=80.0).contains(&inner_minor) && (135.0..=172.0).contains(&inner_major) {
        return Some(FitPx {
            center_x: cx,
            center_y: cy,
            heading,
            major_m: 177.0,
            minor_m: 92.5,
            width_m: 9.76,
            straight_m: 84.39,
            radius_m: 36.8,
        });
    }

    let outer_major = inner_major + 2.0 * width;
    let outer_minor = inner_minor + 2.0 * width;
    let (straight, radius) = oval_params(outer_major, outer_minor, width);
    Some(FitPx {
        center_x: cx,
        center_y: cy,
        heading,
        major_m: outer_major,
        minor_m: outer_minor,
        width_m: width,
        straight_m: straight,
        radius_m: radius,
    })
}

/// 沿给定椭圆（内场中线）采样 72 点，统计落点附近暖色（跑道铺装）像素的比例。
fn track_ring_warm_fraction(
    img: &RgbImage,
    cx: f64,
    cy: f64,
    a: f64,
    b: f64,
    ux: (f64, f64),
    vx: (f64, f64),
) -> f64 {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut hit = 0usize;
    let mut tot = 0usize;
    for k in 0..72 {
        let t = std::f64::consts::TAU * f64::from(k) / 72.0;
        let (dx, dy) = (a * t.cos(), b * t.sin());
        let x = cx + dx * ux.0 + dy * vx.0;
        let y = cy + dx * ux.1 + dy * vx.1;
        let (xi, yi) = (x.round() as isize, y.round() as isize);
        if xi < 0 || yi < 0 || xi >= w as isize || yi >= h as isize {
            continue;
        }
        tot += 1;
        let mut ok = false;
        'scan: for oy in -4i32..=4 {
            for ox in -4i32..=4 {
                let (yy, xx) = (yi + oy as isize, xi + ox as isize);
                if yy < 0 || xx < 0 || yy >= h as isize || xx >= w as isize {
                    continue;
                }
                let Rgb([r, g, b]) = *img.get_pixel(xx as u32, yy as u32);
                let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
                if r - b >= 10 && r >= 80 && g <= 190 {
                    ok = true;
                    break 'scan;
                }
            }
        }
        if ok {
            hit += 1;
        }
    }
    if tot == 0 {
        return 0.0;
    }
    hit as f64 / tot as f64
}

/// 环形跑道的颜色掩膜：红色或蓝色铺装，要求饱和度足够。
///
/// 红色跑道实测 RGB 约 (112, 75, 65)、蓝色跑道约 (70, 110, 170)，
/// 而内场草地/裸土是绿-黄方向（R≈G），不会同时满足“单通道明显占优
/// 且饱和度 ≥30”。白色边线、灰色建筑也不会进来。
fn is_track_color(r: u8, g: u8, b: u8) -> bool {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max - min < 30 {
        return false;
    }
    let red = (85..=245).contains(&r) && r - g >= 18 && r - b >= 18 && g <= 175;
    let blue = b >= 75 && b - r >= 18 && b - g >= 8 && r <= 190;
    red || blue
}

/// 3×3 方形结构元的闭运算，半径可调。
///
/// 跑道上的白色分道线、排水沟和零星阴影会把环带切出缺口；闭运算先膨胀
/// 再腐蚀，只补窄缝、不改变外沿尺寸。
fn close_gaps(src: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let mut cur = src.to_vec();
    for _ in 0..radius {
        cur = morph(&cur, w, h, true);
    }
    for _ in 0..radius {
        cur = morph(&cur, w, h, false);
    }
    cur
}

/// 开运算（先腐蚀后膨胀），半径可调。用来削掉连在内场上的树冠、看台角，
/// 避免把外框撑大。
fn open_mask(src: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let mut cur = src.to_vec();
    for _ in 0..radius {
        cur = morph(&cur, w, h, false);
    }
    for _ in 0..radius {
        cur = morph(&cur, w, h, true);
    }
    cur
}

/// 一次方形结构元的膨胀（`grow=true`）或腐蚀。
fn morph(src: &[bool], w: usize, h: usize, grow: bool) -> Vec<bool> {
    let mut out = src.to_vec();
    for y in 0..h {
        for x in 0..w {
            let mut hit = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let v = src[ny as usize * w + nx as usize];
                    if grow && v {
                        hit = true;
                    }
                    if !grow && !v {
                        hit = true;
                    }
                }
            }
            if grow {
                out[y * w + x] = hit;
            } else {
                out[y * w + x] = !hit;
            }
        }
    }
    out
}

/// 四邻域连通域，只留下面积够大的块。
fn components(mask: &[bool], w: usize, h: usize, min_px: usize) -> Vec<Vec<(usize, usize)>> {
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    for sy in 0..h {
        for sx in 0..w {
            let start = sy * w + sx;
            if seen[start] || !mask[start] {
                continue;
            }
            seen[start] = true;
            let mut stack = vec![(sy, sx)];
            let mut pts = Vec::new();
            while let Some((y, x)) = stack.pop() {
                pts.push((y, x));
                if y > 0 {
                    push_if(&mut stack, &mut seen, mask, w, x, y - 1);
                }
                if y + 1 < h {
                    push_if(&mut stack, &mut seen, mask, w, x, y + 1);
                }
                if x > 0 {
                    push_if(&mut stack, &mut seen, mask, w, x - 1, y);
                }
                if x + 1 < w {
                    push_if(&mut stack, &mut seen, mask, w, x + 1, y);
                }
            }
            if pts.len() >= min_px {
                out.push(pts);
            }
        }
    }
    out
}

fn push_if(
    stack: &mut Vec<(usize, usize)>,
    seen: &mut [bool],
    mask: &[bool],
    w: usize,
    x: usize,
    y: usize,
) {
    let idx = y * w + x;
    if mask[idx] && !seen[idx] {
        seen[idx] = true;
        stack.push((y, x));
    }
}

/// 单个连通域 → 椭圆环几何。不是环形跑道就返回 `None`。
fn fit_candidate(
    pts: &[(usize, usize)],
    mask: &[bool],
    w: usize,
    h: usize,
    mpp: f64,
) -> Option<FitPx> {
    if pts.len() < 100 {
        return None;
    }
    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p.1 as f64).sum::<f64>() / n;
    let cy = pts.iter().map(|p| p.0 as f64).sum::<f64>() / n;

    // 像素 y 向下，换成“上为北”的坐标系再算主轴。
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for &(y, x) in pts {
        let dx = x as f64 - cx;
        let dy = cy - y as f64;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let mut heading = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let ux0 = (heading.cos(), heading.sin());
    let vx0 = (-heading.sin(), heading.cos());

    let (mut l1, mut l2) = project_extents(pts, cx, cy, ux0, vx0);
    if l2 > l1 {
        std::mem::swap(&mut l1, &mut l2);
        heading += std::f64::consts::FRAC_PI_2;
    }
    // 把 heading 归一化到 (-π/2, π/2]，长轴方向不分正反。
    if heading > std::f64::consts::FRAC_PI_2 {
        heading -= std::f64::consts::PI;
    } else if heading <= -std::f64::consts::FRAC_PI_2 {
        heading += std::f64::consts::PI;
    }
    let ux = (heading.cos(), heading.sin());
    let vx = (-heading.sin(), heading.cos());

    let major = l1 * mpp;
    let minor = l2 * mpp;
    let aspect = major / minor.max(1e-6);
    if !(110.0..=260.0).contains(&major)
        || !(50.0..=145.0).contains(&minor)
        || !(1.4..=2.6).contains(&aspect)
    {
        return None;
    }

    let a = l1 / 2.0;
    let b = l2 / 2.0;

    // 角度覆盖 + 径向位置：真跑道是一整圈，且像素都贴在外沿附近；
    // 红色屋顶、矩形花坛、实心地块在这两条上过不去。
    let mut bin_q_max = [f64::MIN; 72];
    let mut bin_q_min = [f64::MAX; 72];
    let mut bin_hit = [false; 72];
    let mut q_vals: Vec<f64> = Vec::with_capacity(pts.len());
    for &(y, x) in pts {
        let dx = x as f64 - cx;
        let dy = cy - y as f64;
        let u = dx * ux.0 + dy * ux.1;
        let v = dx * vx.0 + dy * vx.1;
        let qu = u / a;
        let qv = v / b;
        let q = qu.hypot(qv);
        q_vals.push(q);
        let th = qv.atan2(qu);
        let bin = (((th + std::f64::consts::PI) / std::f64::consts::TAU) * 72.0)
            .floor()
            .clamp(0.0, 71.0) as usize;
        bin_hit[bin] = true;
        bin_q_max[bin] = bin_q_max[bin].max(q);
        bin_q_min[bin] = bin_q_min[bin].min(q);
    }
    let covered = bin_hit.iter().filter(|b| **b).count();
    if covered < 54 {
        return None;
    }
    // 椭圆残差：环上像素必须贴在外沿附近。粘连的红色铺装（跑道外侧的
    // 红砖地、看台前的红色地坪）只占几个百分点，矩形/多边形则差得远。
    let outside = q_vals.iter().filter(|q| **q > 1.12).count();
    if outside * 100 > q_vals.len() * 12 {
        return None;
    }
    q_vals.sort_by(f64::total_cmp);
    let median_q = q_vals[q_vals.len() / 2];
    if median_q < 0.68 {
        return None;
    }

    // 内场必须不是同一种铺装色：实心红色地块、红色屋顶会在这里被拒。
    let (ix0, ix1) = (cx - a, cx + a);
    let (iy0, iy1) = (cy - b, cy + b);
    let (mut inner, mut inner_track) = (0usize, 0usize);
    for y in (iy0.max(0.0) as usize)..=(iy1.min(h as f64 - 1.0) as usize) {
        for x in (ix0.max(0.0) as usize)..=(ix1.min(w as f64 - 1.0) as usize) {
            let dx = x as f64 - cx;
            let dy = cy - y as f64;
            let u = dx * ux.0 + dy * ux.1;
            let v = dx * vx.0 + dy * vx.1;
            if (u / a).hypot(v / b) < 0.55 {
                inner += 1;
                if mask[y * w + x] {
                    inner_track += 1;
                }
            }
        }
    }
    if inner < 100 || inner_track * 100 > inner * 30 {
        return None;
    }

    // 铺装宽度：在直道所在的角扇区（θ≈±90°）里，归一化半径的跨度
    // 就是铺装宽度 / 短半轴。取各箱中位数，避免个别粘连色块拉大值。
    let mut spans = Vec::new();
    for bin in 0..72 {
        if !bin_hit[bin] || bin_q_min[bin] > bin_q_max[bin] {
            continue;
        }
        let th = -std::f64::consts::PI + (bin as f64 + 0.5) / 72.0 * std::f64::consts::TAU;
        if th.cos().abs() >= 0.3 {
            continue;
        }
        spans.push((bin_q_max[bin] - bin_q_min[bin]) * b * mpp);
    }
    spans.sort_by(f64::total_cmp);
    let width = if spans.is_empty() {
        // 没有可用直道像素时用面积/周长估，误差比放弃识别小。
        let area = n * mpp * mpp;
        area / (2.0 * (major - minor) + std::f64::consts::PI * minor).max(1.0)
    } else {
        spans[spans.len() / 2]
    };
    let width = width.clamp(4.0, 14.0);

    let (straight, radius) = oval_params(major, minor, width);
    Some(FitPx {
        center_x: cx,
        center_y: cy,
        heading,
        major_m: major,
        minor_m: minor,
        width_m: width,
        straight_m: straight,
        radius_m: radius,
    })
}

/// 在两组正交方向上的投影极值，返回 `(长轴跨度, 短轴跨度)`。
fn project_extents(
    pts: &[(usize, usize)],
    cx: f64,
    cy: f64,
    ux: (f64, f64),
    vx: (f64, f64),
) -> (f64, f64) {
    let (mut u_min, mut u_max) = (f64::MAX, f64::MIN);
    let (mut v_min, mut v_max) = (f64::MAX, f64::MIN);
    for &(y, x) in pts {
        let dx = x as f64 - cx;
        let dy = cy - y as f64;
        let u = dx * ux.0 + dy * ux.1;
        let v = dx * vx.0 + dy * vx.1;
        u_min = u_min.min(u);
        u_max = u_max.max(u);
        v_min = v_min.min(v);
        v_max = v_max.max(v);
    }
    (u_max - u_min, v_max - v_min)
}

/// 外框尺寸 → （直道，第 1 道半径）。
///
/// 标准 400m / 280m 小场的容差收得比几何反推更紧：卫星直接量到外沿，
/// 差 10m 以上就该按实测尺寸画，硬套标准会把整圈放大一圈。
fn oval_params(major: f64, minor: f64, width: f64) -> (f64, f64) {
    let standard_400 = (major - 177.0).abs() <= 12.0 && (minor - 92.5).abs() <= 10.0;
    let small_oval =
        (major - 160.0).abs() <= 12.0 && (minor - 75.0).abs() <= 10.0 && minor <= major * 0.55;
    if standard_400 {
        (84.39, 36.8)
    } else if small_oval {
        (55.0, 26.0)
    } else {
        let radius = (minor / 2.0 - width + 0.30).clamp(20.0, 45.0);
        let straight = (major - minor).clamp(35.0, 140.0);
        (straight, radius)
    }
}

/// 米/像素。Web Mercator 在 z18 的赤道分辨率是 156543.03/2^18。
fn meters_per_pixel(lat: f64) -> f64 {
    156_543.033_92 * lat.to_radians().cos() / f64::from(1u32 << ZOOM)
}

/// 经纬度 → 浮点瓦片坐标（Web Mercator）。
fn lnglat_to_tile(lat: f64, lng: f64) -> (f64, f64) {
    let n = f64::from(1u32 << ZOOM);
    let x = (lng + 180.0) / 360.0 * n;
    let r = lat.to_radians();
    let y = (1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn cooling(now_ms: u64, down_at_ms: u64) -> bool {
    down_at_ms != 0 && now_ms.saturating_sub(down_at_ms) < DOWN_COOLDOWN_MS
}

fn cache_dir() -> std::path::PathBuf {
    crate::api::session::data_dir_in(&crate::api::session::home_dir()).join("tiles/sat")
}

fn tile_path(x: i32, y: i32) -> std::path::PathBuf {
    cache_dir().join(format!("{ZOOM}_{x}_{y}.png"))
}

/// 拉一张卫星瓦片，带磁盘缓存与四个子域重试。
///
/// 高德在瓦片未覆盖区域会回纯色 PNG（可解码但没内容），所以判据是
/// “能解码成图”，与路网瓦片一致。
fn fetch_tile(x: i32, y: i32) -> Result<RgbImage, Error> {
    let path = tile_path(x, y);
    let bytes = match std::fs::read(&path) {
        Ok(b) if b.len() > 64 => b,
        Ok(_) => {
            std::fs::remove_file(&path).ok();
            Vec::new()
        }
        Err(_) => Vec::new(),
    };

    let bytes = if bytes.is_empty() {
        if cooling(now_ms(), DOWN_AT_MS.load(Ordering::Relaxed)) {
            return Err(ErrorKind::network("卫星瓦片刚全失败过，冷却中".into()));
        }
        let mut last = String::new();
        let mut got: Option<Vec<u8>> = None;
        for host in TILE_HOSTS {
            let url = format!("{host}&x={x}&y={y}&z={ZOOM}");
            let resp = crate::api::egress::agent(TILE_TIMEOUT)
                .get(&url)
                .set("User-Agent", "Mozilla/5.0 (compatible; pace-forge/0.1)")
                .set("Referer", "https://www.amap.com/")
                .call();
            match resp {
                Ok(r) => {
                    let mut buf = Vec::new();
                    if let Err(e) = std::io::Read::read_to_end(&mut r.into_reader(), &mut buf) {
                        last = format!("{url} 读取失败: {e}");
                        continue;
                    }
                    if !buf.is_empty() && image::load_from_memory(&buf).is_ok() {
                        got = Some(buf);
                        break;
                    }
                    last = format!("{url} 返回的不是可解码图片");
                }
                Err(e) => last = format!("{url} 请求失败: {e}"),
            }
        }
        let b = got.ok_or_else(|| {
            DOWN_AT_MS.store(now_ms(), Ordering::Relaxed);
            ErrorKind::network(format!("卫星瓦片 {x}/{y} 拉取失败（{last}）"))
        })?;
        let _ = crate::api::session::write_file_private(&path, &b);
        b
    } else {
        bytes
    };

    match image::load_from_memory(&bytes) {
        Ok(img) => Ok(img.to_rgb8()),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(ErrorKind::network(format!("卫星瓦片解码失败: {e}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 在 RGB 图上画一个椭圆环跑道；`heading` 弧度，`mpp` 米/像素。
    fn draw_track(
        major_m: f64,
        minor_m: f64,
        width_m: f64,
        heading: f64,
        mpp: f64,
    ) -> (RgbImage, f64, f64) {
        let (w, h) = (640u32, 640u32);
        let mut img = RgbImage::new(w, h);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let a_out = major_m / 2.0 / mpp;
        let b_out = minor_m / 2.0 / mpp;
        let t = width_m / mpp;
        let a_in = a_out - t;
        let b_in = b_out - t;
        for y in 0..h {
            for x in 0..w {
                let dx = f64::from(x) - cx;
                let dy = cy - f64::from(y);
                let u = dx * heading.cos() + dy * heading.sin();
                let v = -dx * heading.sin() + dy * heading.cos();
                let q_out = (u / a_out).hypot(v / b_out);
                let q_in = (u / a_in).hypot(v / b_in);
                let px = if q_out <= 1.0 && q_in >= 1.0 {
                    Rgb([112, 75, 65])
                } else if q_out < 1.0 {
                    // 内场草地/裸土
                    Rgb([80, 105, 55])
                } else {
                    Rgb([70, 70, 70])
                };
                img.put_pixel(x, y, px);
            }
        }
        (img, cx, cy)
    }

    #[test]
    fn fits_standard_oval() {
        let (img, cx, cy) = draw_track(177.0, 92.5, 9.76, 0.35, 0.5);
        let fit = fit_oval(&img, 0.5).expect("应识别出椭圆跑道");
        assert!(
            (fit.center_x - cx).abs() < 4.0,
            "中心 x 偏差 {}",
            fit.center_x - cx
        );
        assert!(
            (fit.center_y - cy).abs() < 4.0,
            "中心 y 偏差 {}",
            fit.center_y - cy
        );
        assert!(
            (fit.heading - 0.35).abs() < 0.06,
            "朝向 {} 与 0.35 相差过大",
            fit.heading
        );
        assert!((fit.major_m - 177.0).abs() < 6.0, "长轴 {}", fit.major_m);
        assert!((fit.minor_m - 92.5).abs() < 6.0, "短轴 {}", fit.minor_m);
        assert!((fit.radius_m - 36.8).abs() < 2.0, "半径 {}", fit.radius_m);
        assert!(
            (fit.straight_m - 84.39).abs() < 5.0,
            "直道 {}",
            fit.straight_m
        );
    }

    #[test]
    fn fits_small_oval_without_snapping() {
        // 130×70 的小场不在标准容差内，应按实测尺寸给参数。
        let (img, _, _) = draw_track(130.0, 70.0, 6.0, 0.0, 0.5);
        let fit = fit_oval(&img, 0.5).expect("非标准小场也应识别");
        assert!(fit.radius_m < 32.0, "半径 {}", fit.radius_m);
        assert!(fit.straight_m > 50.0, "直道 {}", fit.straight_m);
    }

    #[test]
    fn rejects_solid_red_block() {
        let mut img = RgbImage::new(400, 300);
        for p in img.pixels_mut() {
            *p = Rgb([112, 75, 65]);
        }
        assert!(fit_oval(&img, 0.5).is_none());
    }

    #[test]
    fn rejects_rectangle_ring() {
        // 空心红色矩形：角度覆盖够，但四个角远超椭圆，内场判据也会拒绝。
        let mut img = RgbImage::new(500, 360);
        for y in 0..360u32 {
            for x in 0..500u32 {
                let edge = !(40..=460).contains(&x) || !(40..=320).contains(&y);
                let px = if edge {
                    Rgb([112, 75, 65])
                } else {
                    Rgb([80, 105, 55])
                };
                img.put_pixel(x, y, px);
            }
        }
        assert!(fit_oval(&img, 0.5).is_none());
    }

    #[test]
    fn recognizes_blue_track() {
        let (mut img, _, _) = draw_track(177.0, 92.5, 9.76, 0.0, 0.5);
        for p in img.pixels_mut() {
            if p[0] > 100 && p[1] < 90 && p[2] < 90 {
                *p = Rgb([65, 105, 165]);
            }
        }
        assert!(fit_oval(&img, 0.5).is_some());
    }

    #[test]
    fn params_follow_measured_size_when_off_standard() {
        let (s, r) = oval_params(161.0, 98.0, 10.0);
        assert!((s - 63.0).abs() < 1.0, "直道 {s}");
        assert!((r - 39.3).abs() < 1.0, "半径 {r}");
    }

    /// 暗红铺装（饱和度不够、过不了 `is_track_color`）时，靠内场草地反推：
    /// 内场短轴 ≈ 73m、长轴够长 → 按标准 400m 给参数。
    #[test]
    fn infield_fallback_recognizes_standard_track() {
        let (w, h) = (640u32, 640u32);
        let mpp = 0.5;
        let mut img = RgbImage::new(w, h);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        // 内场：标准 400m 内沿约 157×73m，这里取 143×71m（树荫会削短长轴）。
        let a_in = 143.0 / 2.0 / mpp;
        let b_in = 71.0 / 2.0 / mpp;
        let t = 9.76 / mpp; // 8 道铺装宽度
        for y in 0..h {
            for x in 0..w {
                let dx = f64::from(x) - cx;
                let dy = cy - f64::from(y);
                let q_in = (dx / a_in).hypot(dy / b_in);
                let q_out = (dx / (a_in + t)).hypot(dy / (b_in + t));
                // 跑道铺装用低饱和暗红（过不了 is_track_color 的饱和门槛）。
                let px = if q_in < 1.0 {
                    Rgb([102, 116, 110])
                } else if q_out <= 1.0 {
                    Rgb([132, 110, 104])
                } else {
                    Rgb([70, 70, 70])
                };
                img.put_pixel(x, y, px);
            }
        }
        let fit = fit_oval(&img, mpp).expect("内场反推应识别出跑道");
        assert!((fit.major_m - 177.0).abs() < 1.0, "长轴 {}", fit.major_m);
        assert!((fit.minor_m - 92.5).abs() < 1.0, "短轴 {}", fit.minor_m);
        assert!(
            (fit.straight_m - 84.39).abs() < 1.0,
            "直道 {}",
            fit.straight_m
        );
        assert!((fit.radius_m - 36.8).abs() < 1.0, "半径 {}", fit.radius_m);
    }

    /// 只有一块草地、外面没有跑道铺装时，内场反推不能误判成跑道。
    #[test]
    fn infield_fallback_rejects_plain_field() {
        let (w, h) = (640u32, 640u32);
        let mut img = RgbImage::new(w, h);
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let (a, b) = (143.0, 71.0);
        for y in 0..h {
            for x in 0..w {
                let dx = f64::from(x) - cx;
                let dy = cy - f64::from(y);
                let px = if (dx / a).hypot(dy / b) < 1.0 {
                    Rgb([102, 116, 110])
                } else {
                    Rgb([70, 70, 70])
                };
                img.put_pixel(x, y, px);
            }
        }
        assert!(fit_oval(&img, 0.5).is_none());
    }
}
