//! 提交报文的**类型化线格式**（#38）。
//!
//! 这里放两样东西：
//!
//! 1. 速度单位 newtype（[`MetersPerSec`] / [`PaceMinPerKm`]）：`FIX-A2` 记录的
//!    三次口径事故（`speed` 发成 `v×3.6`、`avgSpeed` 发成累计均值、
//!    `bdS == speed/3.6` 把错口径写成定理）病根是 m/s 与 min/km 在类型上分不开。
//!    现在换算只有一个入口（[`MetersPerSec::pace`]），字段名即口径。
//! 2. 报文线格式结构与序列化精度（[`PointWire`] / [`SubmitBodyWire`]）：
//!    以前 45+ 字段全靠 `serde_json::json!` 手拼，字段名、顺序、精度散在
//!    `submit.rs` 里；现在结构体定义就是报文契约，字段顺序 = 序列化顺序，
//!    改字段只改这里。
//!
//! 精度也收进类型：`R4` / `R2` 一个是四位小数、一个是两位小数，
//! 由单位 newtype 转换而来，不再让每个组装点各写一次 `.round() / 1e4`。

use serde::Serialize;

/// 米/秒（`avgSpeed`、`bdS` 的口径）。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct MetersPerSec(pub f64);

/// 分/公里（`speed` 的口径，**不是** km/h）。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct PaceMinPerKm(pub f64);

impl MetersPerSec {
    /// 配速 min/km = 1000 / (60·v)。v=0 时真机写 0.0（不是 ∞）。
    #[must_use]
    pub fn pace(self) -> PaceMinPerKm {
        if self.0 > 0.0 {
            PaceMinPerKm(1_000.0 / (60.0 * self.0))
        } else {
            PaceMinPerKm(0.0)
        }
    }
}

impl PaceMinPerKm {
    /// 反算 m/s；pace=0 返回 0。
    #[must_use]
    pub fn to_mps(self) -> MetersPerSec {
        if self.0 > 0.0 {
            MetersPerSec(1_000.0 / (60.0 * self.0))
        } else {
            MetersPerSec(0.0)
        }
    }
}

/// 四位小数的序列化视图。真机 `speed` / `avgSpeed` 是这个精度。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct R4(pub f64);

/// 两位小数的序列化视图。真机 `bdS` 是这个精度。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct R2(pub f64);

impl From<PaceMinPerKm> for R4 {
    fn from(v: PaceMinPerKm) -> Self {
        Self((v.0 * 10_000.0).round() / 10_000.0)
    }
}

impl From<MetersPerSec> for R4 {
    fn from(v: MetersPerSec) -> Self {
        Self((v.0 * 10_000.0).round() / 10_000.0)
    }
}

impl From<MetersPerSec> for R2 {
    fn from(v: MetersPerSec) -> Self {
        Self((v.0 * 100.0).round() / 100.0)
    }
}

/// 一个采样点的三个速度字段，由 [`SpeedFields::from_mps`] 统一派生。
///
/// 两处发射点（点位数组 / 桶序列的平滑速度）共用它，杜绝一处改了另一处漏。
#[derive(Debug, Clone, Copy)]
pub struct SpeedFields {
    /// 配速 min/km，真机口径 1000/(60·v)。
    pub speed: PaceMinPerKm,
    /// 点间速度 m/s（本点到上一点）。
    pub avg_speed: MetersPerSec,
    /// 低通后的点间速度 m/s（两拍均值，比 `avgSpeed` 慢一拍）。
    pub bd_s: MetersPerSec,
}

impl SpeedFields {
    /// 由本拍与上一拍的 m/s 派生三个字段。
    ///
    /// 三档口径与 `docs/fix/FIX-A2-SPEED-UNITS.md` 的残差表一致：本拍为 0
    /// （起步窗口 / 静止）时 `bdS` 也是 0，不是「上一拍的一半」；首拍没有
    /// 「上一拍」，低通退化成当拍本身。
    #[must_use]
    pub fn from_mps(v: MetersPerSec, prev_v: MetersPerSec) -> Self {
        let bd_s = if v.0 <= 0.0 {
            0.0
        } else if prev_v.0 <= 0.0 {
            v.0
        } else {
            f64::midpoint(v.0, prev_v.0)
        };
        Self {
            speed: v.pace(),
            avg_speed: v,
            bd_s: MetersPerSec(bd_s),
        }
    }
}

impl SpeedFields {
    /// 报文口径的 `speed`（4 位小数），分/公里。
    #[must_use]
    pub fn speed_json(&self) -> f64 {
        R4::from(self.speed).0
    }

    /// 报文口径的 `avgSpeed`（4 位小数），m/s。
    #[must_use]
    pub fn avg_speed_json(&self) -> f64 {
        R4::from(self.avg_speed).0
    }

    /// 报文口径的 `bdS`（2 位小数），m/s。
    #[must_use]
    pub fn bd_s_json(&self) -> f64 {
        R2::from(self.bd_s).0
    }
}

/// 报文里的一条采样点（`allLocJson` 之前那段点位数组的元素）。
///
/// 字段顺序**就是**序列化顺序，改成别的顺序会让服务端看到的字节变化，
/// `tests/golden/submit_payload.txt` 会立刻红。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PointWire {
    /// 点间速度（m/s），本点到上一点的位移 / 采样间隔。
    pub avg_speed: R4,
    /// 海拔（米，一位小数）。服务端按它算累计爬升，不能全 0。
    pub bd_a: f64,
    /// 航向（度，一位小数）。
    pub bd_d: f64,
    /// 定位质量位，真机恒 1。
    pub bd_g: i32,
    /// 低通后的点间速度（m/s，两位小数），**恒不等于** `speed/3.6`。
    pub bd_s: R2,
    /// 坐标系，真机恒 `gcj02`。
    pub coor_type: &'static str,
    /// 定位卫星数（40~52），按点派生。
    pub count: i64,
    /// 真机恒 0.0。
    pub dtr: f64,
    /// 整场跑步的起始毫秒戳，**不是**逐点定位时刻。
    pub flag: i64,
    /// GCJ-02 纬度（7 位小数）。
    pub g_lat: f64,
    /// GCJ-02 经度（7 位小数）。
    pub g_lng: f64,
    /// 定位时刻 `YYYY-MM-DD HH:MM:SS`。
    pub gain_time: String,
    /// 服务端自增量级的点 id。
    pub id: i64,
    /// 占位 -1.0：真实坐标只走 `gLat`/`gLng`。
    pub lat: f64,
    /// 占位 -1.0。
    pub lng: f64,
    /// 定位方式，真机恒 1。
    pub loc_type: i32,
    /// 真机恒空串。
    pub location_id: &'static str,
    /// 排队序号：起步段全 0，之后每 4 个点 +1 的等宽台阶。
    pub queue_num: i32,
    /// 定位精度半径（米，两位小数）。
    pub radius: f64,
    /// **配速 min/km**，不是 km/h。
    pub speed: R4,
    /// 三态：1 运动中、2 自动暂停、3 收尾。
    pub state: i32,
    /// 局部步幅 = 本段位移 / 本段步数。
    pub step_distance: f64,
    /// 累计里程（米，4 位小数）。
    pub total_dis: f64,
    /// 累计时长（秒）。
    pub total_time: i64,
    /// 点位类型（0 普通 / 1..6 特殊 / 7 起点 / -1 起步灰点）。
    #[serde(rename = "type")]
    pub point_type: i32,
    /// 有效里程（米），与 `totalDis` 同值。
    pub valid_dis: f64,
    /// 有效时长（秒），与 `totalTime` 同值。
    pub valid_time: i64,
}

impl PointWire {
    /// 转成报文里的 JSON 值。
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

/// `save/record` 的报文主体（真机 52 个字段）。
///
/// 签名串（`SignFields`，31 项）与这里的字段有重叠但**不是**同一份集合：
/// 签名侧固定字符串 `"null"`，报文侧才是 JSON `null`；两边都由这里派生，
/// 避免「签名和 body 各写一遍然后对不上」。
// 报文里就是这么多布尔字段（`complete`/`getPrize`/`isUpload`/`more`…），
// 这不是我们挑的开关组合，而是厂商的线格式；拆成多个结构只会让字段顺序
// 和序列化产物失控。
#[expect(
    clippy::struct_excessive_bools,
    reason = "厂商报文的字段集合，不是可组合的开关"
)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitBodyWire {
    /// 地址，真机空串。
    pub address: String,
    /// 轨迹不进 body（只走 OBS 明细），真机空串。
    pub all_loc_json: String,
    /// 平均功率（瓦）。
    pub avg_power: i64,
    /// 平均步频（步/分）。
    pub avg_step_freq: i64,
    /// 卡路里（千卡）。
    pub calorie: i64,
    /// 是否完成目标。
    pub complete: bool,
    /// 服务端错误码，提交时为 0。
    pub error_code: i32,
    /// 人脸核验状态，0 = 未触发。
    pub face_check: i32,
    /// 必到点 envelope（序列化后的字符串，服务端按字符串解析）。
    pub five_point_json: String,
    /// 极验 token（签名侧与 body 侧必须是同一个 String）。
    pub gee_token: String,
    /// 是否领奖，真机 false。
    pub get_prize: bool,
    /// 真机 serializeNulls：无值也出现，故用 `None` 序列化成 `null`。
    pub goal_id: Option<String>,
    /// 同上。
    pub prize_name: Option<String>,
    /// 是否补传，正常运行 false。
    pub is_upload: bool,
    /// 起点纬度（BD-09）。
    pub latitude: f64,
    /// 起点经度（BD-09）。
    pub longitude: f64,
    /// 服务端从策略里取，客户端传 0。
    pub max_run_time: i32,
    /// 服务端从策略取，客户端传 0。
    pub min_steps: i32,
    /// 策略编号（服务端下发）。
    ///
    /// 真机 `UploadFormatEntity.policy` 是 `int`，报文里必须是数字。
    pub policy: i64,
    /// 记录地址，真机空串。
    pub record_url: String,
    /// 场地 id，真机 0。
    pub room_id: i32,
    /// 反作弊算完后真机清成空串，不是空数组。
    pub segment_json: String,
    /// 目标里程（米）。
    pub sel_distance: i64,
    /// 目标时长（秒）。
    pub sel_run_time: i64,
    /// 选中学校的 unid（真机 `int`，未选学校时发 0）。
    pub selected_unid: i64,
    /// 正常运行路径的发文值：实体里 `more` 的字段初始化就是 `true`（7.4.30）。
    pub more: bool,
    /// 签名原文（31 字段按固定顺序拼）。
    pub original_sign: String,
    /// 上面原文的 MD5。
    pub signature: String,
    /// 全程配速字段（分/公里 × 1000）。
    pub speed: i64,
    /// 10 秒速度桶（数组，不是字符串化 JSON）。
    pub speed_per_ten_sec: serde_json::Value,
    /// 1 计分跑 / 4 自由跑（见 #35 的实测映射）。
    pub sport_type: i32,
    /// 起跑毫秒戳。
    pub start_time: i64,
    /// 记录状态，提交时为 0。
    pub status: i32,
    /// 10 秒步频桶。
    pub steps_per_ten_sec: serde_json::Value,
    /// 结束毫秒戳。
    pub stop_time: i64,
    /// 主题 id，真机 0。
    pub theme_id: i32,
    /// 累计爬升（米），从点位海拔反算，不能恒 0。
    pub total_ascent: i32,
    /// 总里程（米）。
    pub total_dis: i64,
    /// 总步数。
    pub total_steps: i32,
    /// 总时长（秒）。
    pub total_time: i64,
    /// 账号 uid（真机 `int`，报文里是数字）。
    pub uid: i64,
    /// 未完成原因码，0 = 完成。
    pub un_complete_reason: i32,
    /// 未授权标记，真机 0。
    pub unauthorized: i32,
    /// 作弊工具标记，真机 0。
    pub use_mobility_tools: i32,
    /// 本次跑的 uuid。
    pub uuid: String,
    /// 有效里程（米），与 `totalDis` 同值。
    pub valid_dis: i64,
    /// 有效时长（秒），与 `totalTime` 同值。
    pub valid_time: i64,
}

impl SubmitBodyWire {
    /// 转成报文里的 JSON 值。
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 报文里的键顺序就是结构体字段顺序：服务端看到的字节不能因为重构而变。
    ///
    /// 这条钉的是「结构定义 = 报文契约」。`serde_json` 开着 `preserve_order`，
    /// 字段顺序由 emit 顺序决定；谁把字段挪个位置，这里立刻红。
    #[test]
    fn point_wire_serializes_in_declared_order() {
        let p = PointWire {
            avg_speed: R4(3.28),
            bd_a: 147.3,
            bd_d: 0.0,
            bd_g: 1,
            bd_s: R2(3.25),
            coor_type: "gcj02",
            count: 45,
            dtr: 0.0,
            flag: 1_730_000_000_000,
            g_lat: 30.496_203,
            g_lng: 103.993_416,
            gain_time: "2024-10-27 11:45:09".into(),
            id: 4375,
            lat: -1.0,
            lng: -1.0,
            loc_type: 1,
            location_id: "",
            queue_num: 24,
            radius: 1.7,
            speed: R4(5.08),
            state: 3,
            step_distance: 3.7406,
            total_dis: 218.1872,
            total_time: 709,
            point_type: 0,
            valid_dis: 218.1872,
            valid_time: 709,
        };
        let v = p.to_value();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            vec![
                "avgSpeed",
                "bdA",
                "bdD",
                "bdG",
                "bdS",
                "coorType",
                "count",
                "dtr",
                "flag",
                "gLat",
                "gLng",
                "gainTime",
                "id",
                "lat",
                "lng",
                "locType",
                "locationId",
                "queueNum",
                "radius",
                "speed",
                "state",
                "stepDistance",
                "totalDis",
                "totalTime",
                "type",
                "validDis",
                "validTime"
            ]
        );
        // 精度也是契约的一部分
        assert_eq!(v["speed"], serde_json::json!(5.08));
        assert_eq!(v["avgSpeed"], serde_json::json!(3.28));
        assert_eq!(v["bdS"], serde_json::json!(3.25));
        assert_eq!(v["type"], serde_json::json!(0));
    }

    /// `null` 字段必须仍在报文里（真机 serializeNulls），不能因为 `Option`
    /// 就整段消失。
    #[test]
    fn body_wire_keeps_null_fields() {
        let body = SubmitBodyWire {
            address: String::new(),
            all_loc_json: String::new(),
            avg_power: 208,
            avg_step_freq: 192,
            calorie: 131,
            complete: true,
            error_code: 0,
            face_check: 0,
            five_point_json: "{}".into(),
            gee_token: "t".into(),
            get_prize: false,
            goal_id: None,
            prize_name: None,
            is_upload: false,
            latitude: 30.5,
            longitude: 104.0,
            max_run_time: 0,
            min_steps: 0,
            policy: 1,
            record_url: String::new(),
            room_id: 0,
            segment_json: String::new(),
            sel_distance: 1800,
            sel_run_time: 600,
            selected_unid: 88,
            more: true,
            original_sign: String::new(),
            signature: String::new(),
            speed: 6000,
            speed_per_ten_sec: serde_json::json!([]),
            sport_type: 1,
            start_time: 1_730_000_000_000,
            status: 0,
            steps_per_ten_sec: serde_json::json!([]),
            stop_time: 1_730_000_720_000,
            theme_id: 0,
            total_ascent: 0,
            total_dis: 2000,
            total_steps: 2300,
            total_time: 720,
            uid: 123_456,
            un_complete_reason: 0,
            unauthorized: 0,
            use_mobility_tools: 0,
            uuid: "u".into(),
            valid_dis: 2000,
            valid_time: 720,
        };
        let v = body.to_value();
        assert!(v.get("goalId").is_some_and(serde_json::Value::is_null));
        assert!(v.get("prizeName").is_some_and(serde_json::Value::is_null));
        assert_eq!(v.as_object().unwrap().len(), 47);
        // 整数就得是整数，不能因为结构体写错类型发成 2000.0
        assert_eq!(v["totalDis"], serde_json::json!(2000));
        assert_eq!(v["totalAscent"], serde_json::json!(0));
        // 真机实体里 uid / selectedUnid / policy 是 int，报文里不能出现字符串
        for k in ["uid", "selectedUnid", "policy"] {
            assert!(v[k].is_i64(), "{k} 必须是数字，实际 {}", v[k]);
        }
    }

    /// 单位 newtype 的口径与三档边界（`FIX-A2` 残差表）。
    #[test]
    fn speed_fields_follow_device_semantics() {
        let v = MetersPerSec(3.28);
        assert!((v.pace().0 - 5.0813).abs() < 1e-3, "配速应约为 5.08 min/km");
        assert!((PaceMinPerKm(5.0813).to_mps().0 - 3.28).abs() < 1e-2);
        // v=0 时真机写 0.0，不是 ∞
        assert_eq!(MetersPerSec(0.0).pace().0, 0.0);
        assert_eq!(PaceMinPerKm(0.0).to_mps().0, 0.0);
        // bdS：本拍为 0 ⇒ 0；首拍 ⇒ 当拍本身；其余 ⇒ 两拍中点
        assert_eq!(
            SpeedFields::from_mps(MetersPerSec(0.0), MetersPerSec(2.0))
                .bd_s
                .0,
            0.0
        );
        assert_eq!(
            SpeedFields::from_mps(MetersPerSec(2.0), MetersPerSec(0.0))
                .bd_s
                .0,
            2.0
        );
        assert_eq!(
            SpeedFields::from_mps(MetersPerSec(4.0), MetersPerSec(2.0))
                .bd_s
                .0,
            3.0
        );
    }
}
