#![allow(
    clippy::cast_precision_loss,
    reason = "公里/分钟是界面口径，值域远小于 2^53"
)]

//! 常用路线预设：把「同一所学校、同一条路线」的参数存下来复用。
//!
//! 需求来自两条：
//!
//! 1. 每晚跑的路线其实就那几条，每次重填距离/配速/道次/手绘轨迹是纯机械劳动；
//! 2. 连续多天跑同一条线，**同向**重合度会上去（`crosscheck` 的审计口径），而
//!    真人会来回换方向跑。所以预设自带「反向」：把手绘轨迹首尾倒过来，几何
//!    不变、方向相反。
//!
//! 结构与存盘口径取自 [@Lvaxy-dup](https://github.com/Lvaxy-dup) 的 fork：
//! 一条预设带跑法（记分/户外）、路线模式、配速区间、起终点与手绘轨迹，
//! 网页与命令行共用 `<数据目录>/presets.json`，最多 [`MAX_PRESETS`] 条。
//!
//! 坐标一律 **GCJ-02**（与 `/api/plan`、地图选点同口径）；命令行喂给
//! [`RunParams`] 前自行转 BD-09，避免「存的时候一种坐标、用的时候另一种」。
//!
//! [`RunParams`]: crate::api::flow::RunParams

use crate::api::client::uuid_v4;
use crate::api::session::{data_dir, write_file_private};
use crate::error::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 最多存多少条预设。再多就不是「常用路线」而是路网备份了。
pub const MAX_PRESETS: usize = 50;

/// 单条预设的手绘控制点上限。真机一次规划也就几百个点，5000 足够兜住。
pub const MAX_CUSTOM_POINTS: usize = 5_000;

/// 一条可复用的刷跑路线预设。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePreset {
    /// 预设唯一 ID（留空时由校验补一个 uuid）。
    #[serde(default)]
    pub id: String,
    /// 展示名称，如「东区操场 2km」。
    pub name: String,
    /// 跑法：`1` 记分跑 / `4` 户外跑。
    #[serde(default = "default_sport_type")]
    pub sport_type: u8,
    /// 路线模式：`free` / `stadium` / `stadium_spatial` / `draw`。
    #[serde(default = "default_mode")]
    pub mode: String,
    /// 操场道次（1–8）。
    #[serde(default = "default_lane")]
    pub lane: u8,
    /// 目标里程（公里）。
    pub distance: f64,
    /// 配速下限（分/公里）。
    pub pace_min: f64,
    /// 配速上限（分/公里）。
    pub pace_max: f64,
    /// 可选最低海拔（米）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_min: Option<f64>,
    /// 可选最高海拔（米）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_max: Option<f64>,
    /// 可选起点纬度（GCJ-02）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center_lat: Option<f64>,
    /// 可选起点经度（GCJ-02）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center_lng: Option<f64>,
    /// 可选终点纬度（GCJ-02）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_lat: Option<f64>,
    /// 可选终点经度（GCJ-02）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_lng: Option<f64>,
    /// 是否跳过路网走纯几何。
    #[serde(default)]
    pub no_roads: bool,
    /// 手绘轨迹点 `[[lat, lng], ...]`（GCJ-02）。
    #[serde(default)]
    pub custom_path: Vec<[f64; 2]>,
    /// 最后更新时间（毫秒）。
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_sport_type() -> u8 {
    1
}

fn default_mode() -> String {
    "free".to_string()
}

fn default_lane() -> u8 {
    1
}

/// 当前墙钟（毫秒）。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// 预设文件路径。
#[must_use]
pub fn presets_path_in(dir: &Path) -> PathBuf {
    dir.join("presets.json")
}

/// 从指定数据目录读预设。文件不存在 = 空列表；内容坏了也按空列表处理，
/// 让控制台还能打开（下一次保存会覆盖掉坏文件）。
#[must_use]
pub fn load_in(dir: &Path) -> Vec<RoutePreset> {
    let Ok(raw) = std::fs::read_to_string(presets_path_in(dir)) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<RoutePreset>>(&raw).unwrap_or_default()
}

/// 读全部预设（生产路径）。
#[must_use]
pub fn load() -> Vec<RoutePreset> {
    load_in(&data_dir())
}

/// 把预设列表落盘（0600，先写临时文件再改名）。
///
/// # Errors
///
/// 序列化或写盘失败时返回 [`Error`]。
pub fn save_in(dir: &Path, list: &[RoutePreset]) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(list)
        .map_err(|e| ErrorKind::client(format!("序列化路线预设失败: {e}")))?;
    write_file_private(&presets_path_in(dir), text.as_bytes())
}

/// 读—改—写一次做完：保存、删除与迁移包导入共用同一条路径。
///
/// # Errors
///
/// `update` 自己报错、或落盘失败时返回 [`Error`]；报错时不写盘。
pub fn update_in<T>(
    dir: &Path,
    update: impl FnOnce(&mut Vec<RoutePreset>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut list = load_in(dir);
    let out = update(&mut list)?;
    save_in(dir, &list)?;
    Ok(out)
}

/// 校验并补齐一条预设：名字、里程、配速、跑法、模式、手绘点与 ID。
///
/// # Errors
///
/// 任一字段越界时返回 [`Error`]，调用方原样透给界面或命令行。
pub fn validate(p: &mut RoutePreset) -> Result<(), Error> {
    p.name = p.name.trim().to_string();
    if p.name.is_empty() || p.name.chars().count() > 60 {
        return Err(ErrorKind::client("预设名称需在 1~60 字之间".into()));
    }
    if !p.distance.is_finite() || !(0.5..=42.0).contains(&p.distance) {
        return Err(ErrorKind::client("里程需在 0.5~42 km 之间".into()));
    }
    if !(2.0..=15.0).contains(&p.pace_min)
        || !(2.0..=15.0).contains(&p.pace_max)
        || p.pace_max < p.pace_min
    {
        return Err(ErrorKind::client("配速区间不合法".into()));
    }
    if !matches!(p.sport_type, 1 | 4) {
        return Err(ErrorKind::client(
            "跑法只支持 1（记分跑）或 4（户外跑）".into(),
        ));
    }
    if !matches!(
        p.mode.as_str(),
        "free" | "stadium" | "stadium_spatial" | "draw"
    ) {
        return Err(ErrorKind::client(
            "路线模式只支持 free / stadium / stadium_spatial / draw".into(),
        ));
    }
    if p.custom_path.len() > MAX_CUSTOM_POINTS {
        return Err(ErrorKind::client(format!(
            "手绘轨迹点数不能超过 {MAX_CUSTOM_POINTS}"
        )));
    }
    for pt in &p.custom_path {
        if !(-90.0..=90.0).contains(&pt[0]) || !(-180.0..=180.0).contains(&pt[1]) {
            return Err(ErrorKind::client("手绘轨迹包含非法经纬度".into()));
        }
    }
    p.lane = p.lane.clamp(1, 8);
    if p.id.trim().is_empty() {
        p.id = uuid_v4();
    } else {
        p.id = p.id.trim().to_string();
    }
    p.updated_at_ms = now_ms();
    Ok(())
}

/// 把手绘轨迹首尾倒过来（反向跑），起终点一并互换。没有手绘点时返回 `false`。
pub fn reverse(p: &mut RoutePreset) -> bool {
    if p.custom_path.len() < 2 {
        return false;
    }
    p.custom_path.reverse();
    std::mem::swap(&mut p.center_lat, &mut p.end_lat);
    std::mem::swap(&mut p.center_lng, &mut p.end_lng);
    true
}

/// 按名字找一条预设（命令行用名字，网页用 ID）。
#[must_use]
pub fn find_by_name<'a>(list: &'a [RoutePreset], name: &str) -> Option<&'a RoutePreset> {
    list.iter().find(|p| p.name == name)
}

#[cfg(test)]
mod tests {
    use super::{MAX_PRESETS, RoutePreset, load_in, reverse, save_in, update_in, validate};
    use crate::error::{Error, ErrorKind};
    use crate::test_support::TestDir;
    use serde_json::json;

    fn sample() -> RoutePreset {
        serde_json::from_value(json!({
            "id": "", "name": "东区操场 2km", "sportType": 1, "mode": "stadium", "lane": 2,
            "distance": 2.0, "paceMin": 5.8, "paceMax": 6.5,
            "altMin": 45.0, "altMax": 55.0, "centerLat": 30.67, "centerLng": 104.06,
        }))
        .expect("样例预设应能反序列化")
    }

    #[test]
    fn roundtrip_fills_id_and_timestamp() {
        let dir = TestDir::new("presets-roundtrip");
        let mut p = sample();
        validate(&mut p).expect("合法预设应通过校验");
        assert_ne!(p.id, String::new());
        assert!(p.updated_at_ms > 0);
        save_in(&dir.data(), &[p.clone()]).expect("落盘");
        assert_eq!(load_in(&dir.data()), vec![p]);
    }

    #[test]
    fn missing_or_broken_file_reads_as_empty() {
        let dir = TestDir::new("presets-missing");
        assert_eq!(load_in(&dir.data()), Vec::new());
        std::fs::create_dir_all(dir.data()).expect("建数据目录");
        std::fs::write(dir.data().join("presets.json"), "{ broken").expect("写坏文件");
        assert_eq!(load_in(&dir.data()), Vec::new());
    }

    #[test]
    fn validation_rejects_bad_ranges() {
        for body in [
            json!({"name": "", "distance": 2.0, "paceMin": 5.0, "paceMax": 6.0}),
            json!({"name": "x", "distance": 100.0, "paceMin": 5.0, "paceMax": 6.0}),
            json!({"name": "x", "distance": 2.0, "paceMin": 7.0, "paceMax": 6.0}),
            json!({"name": "x", "distance": 2.0, "paceMin": 5.0, "paceMax": 6.0, "sportType": 2}),
            json!({"name": "x", "distance": 2.0, "paceMin": 5.0, "paceMax": 6.0, "mode": "fly"}),
            json!({"name": "x", "distance": 2.0, "paceMin": 5.0, "paceMax": 6.0,
                   "customPath": [[91.0, 100.0]]}),
        ] {
            let mut p: RoutePreset = serde_json::from_value(body).expect("反序列化");
            assert!(validate(&mut p).is_err());
        }
    }

    #[test]
    fn reverse_flips_path_and_endpoints() {
        let mut p = sample();
        p.custom_path = vec![[30.0, 104.0], [30.1, 104.1], [30.2, 104.2]];
        p.end_lat = Some(30.2);
        p.end_lng = Some(104.2);
        assert!(reverse(&mut p));
        assert_eq!(
            p.custom_path,
            vec![[30.2, 104.2], [30.1, 104.1], [30.0, 104.0]]
        );
        assert_eq!(p.center_lat, Some(30.2));
        assert_eq!(p.end_lat, Some(30.67));
        p.custom_path.clear();
        assert!(!reverse(&mut p));
    }

    #[test]
    fn update_keeps_old_content_when_closure_fails() {
        let dir = TestDir::new("presets-update");
        let mut p = sample();
        validate(&mut p).expect("校验");
        save_in(&dir.data(), &[p]).expect("落盘");
        let failed: Result<(), Error> = update_in(&dir.data(), |list| {
            list.clear();
            Err(ErrorKind::client("模拟校验失败".into()))
        });
        assert!(failed.is_err());
        assert_eq!(load_in(&dir.data()).len(), 1);
    }

    #[test]
    fn cap_stops_the_next_save() {
        let dir = TestDir::new("presets-cap");
        let filled: Result<usize, Error> = update_in(&dir.data(), |list| {
            for i in 0..MAX_PRESETS {
                let mut p = sample();
                p.name = format!("路线 {i}");
                validate(&mut p)?;
                list.push(p);
            }
            Ok(list.len())
        });
        assert_eq!(filled.expect("首次应写满"), MAX_PRESETS);
        let again: Result<usize, Error> = update_in(&dir.data(), |list| {
            if list.len() >= MAX_PRESETS {
                return Err(ErrorKind::client("满了".into()));
            }
            Ok(list.len())
        });
        assert!(again.is_err());
    }
}
