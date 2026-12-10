//! 学期完成度（记分跑的成绩单）。
//!
//! 记分跑的"成绩"不在单次记录里，而是学期累计：
//!
//! - `semesterDis` / `semesterValidDis`：累计里程 / 有效里程
//! - `semesterCount` / `semesterValidCount`：累计次数 / 有效次数
//!
//! 刷记分跑之前先查这个，才知道还差多少、够不够。
//!
//! 两个接口：
//! - `POST /api/v55/runnings/recordssummary/semester`  学期汇总
//! - `POST /api/v41/running/getPersonalSemesterInfo`   个人目标（含起止日期）

use serde_json::{Value, json};

use super::client::{Client, expect_ok};
use crate::crypto::consts::hosts;
use crate::error::Error;

/// 学期汇总路径。
pub const SUMMARY_PATH: &str = "/api/v55/runnings/recordssummary/semester";
/// 个人完成度路径。
pub const PERSONAL_PATH: &str = "/api/v41/running/getPersonalSemesterInfo";

/// 学期汇总。
#[derive(Debug, Clone, Default)]
pub struct SemesterSummary {
    /// 学期名，如「2024-2025学年第一学期」。
    pub sname: String,
    /// 累计里程（米）。
    pub semester_dis: f64,
    /// 有效里程（米）。
    pub semester_valid_dis: f64,
    /// 累计次数。
    pub semester_count: i64,
    /// 有效次数。
    pub semester_valid_count: i64,
}

impl SemesterSummary {
    /// 有效里程占累计的比例。低于 1 说明有记录被判无效。
    #[must_use]
    pub fn valid_ratio(&self) -> f64 {
        if self.semester_dis <= 0.0 {
            return 0.0;
        }
        self.semester_valid_dis / self.semester_dis
    }

    /// 一句话摘要。
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{}：{:.2}km 有效（共 {:.2}km）· {} 次有效（共 {} 次）",
            if self.sname.is_empty() {
                "本学期"
            } else {
                &self.sname
            },
            self.semester_valid_dis / 1000.0,
            self.semester_dis / 1000.0,
            self.semester_valid_count,
            self.semester_count,
        )
    }
}

/// 个人学期目标。
#[derive(Debug, Clone, Default)]
pub struct SemesterGoal {
    /// 学期名，如「2026-2027-1 2阶段」。
    pub sname: String,
    /// 已完成里程（米），对应 `semesterValid`。
    pub valid_dis: f64,
    /// 目标方式（`goalMethod`），2 表示按里程。
    pub goal_method: i64,
    /// 学期 id。
    pub sid: i64,
    /// 目标里程（米）。
    pub target_dis: f64,
    /// 目标次数。
    pub target_count: i64,
    /// 学期开始（毫秒）。
    pub begin_ms: i64,
    /// 学期结束（毫秒）。
    pub end_ms: i64,
    /// 原始响应，字段名不稳定时供排查。
    pub raw: Value,
}

impl SemesterGoal {
    /// 还差多少里程（米），用服务端返回的已完成量算。
    #[must_use]
    pub fn remaining_dis(&self, done: f64) -> f64 {
        (self.target_dis - done).max(0.0)
    }

    /// 用内置的已完成量算还差多少。
    #[must_use]
    pub fn remaining(&self) -> f64 {
        self.remaining_dis(self.valid_dis)
    }

    /// 完成百分比（0~100）。
    #[must_use]
    pub fn percent(&self) -> f64 {
        if self.target_dis <= 0.0 {
            return 0.0;
        }
        (self.valid_dis / self.target_dis * 100.0).clamp(0.0, 100.0)
    }

    /// 还差几次。
    #[must_use]
    pub fn remaining_count(&self, done: i64) -> i64 {
        (self.target_count - done).max(0)
    }

    /// 距离学期结束还有多少天。
    #[must_use]
    pub fn days_left(&self, now_ms: i64) -> i64 {
        if self.end_ms <= 0 {
            return -1;
        }
        ((self.end_ms - now_ms) / 86_400_000).max(-1)
    }

    /// 是否还在学期内。
    #[must_use]
    pub fn in_term(&self, now_ms: i64) -> bool {
        if self.begin_ms <= 0 || self.end_ms <= 0 {
            return true; // 无法判断时按在学期内处理
        }
        (self.begin_ms..=self.end_ms).contains(&now_ms)
    }
}

/// 查学期汇总。
///
/// 空 body 拿回来的是空学期（`sname: ""`、`semesterValidDis: 0`），
/// 而 `goal` 接口同时返回 sid=9679 和有效的学期名。服务端显然要按
/// sid 查，所以这里先取 goal 拿 sid 再请求汇总。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn fetch_summary(client: &Client) -> Result<SemesterSummary, Error> {
    fetch_summary_for(client, None)
}

/// 按指定学期查汇总。`sid` 为 None 时先问 goal 接口。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn fetch_summary_for(client: &Client, sid: Option<i64>) -> Result<SemesterSummary, Error> {
    let sid = match sid {
        Some(s) => Some(s),
        None => fetch_goal(client, 1).ok().map(|g| g.sid).filter(|s| *s > 0),
    };
    let body = match sid {
        Some(s) => json!({ "sid": s }),
        None => json!({}),
    };
    let raw = client.request(
        "POST",
        &format!("{}{}", hosts::RUN, SUMMARY_PATH),
        Some(&body),
    )?;
    let v = expect_ok(&raw)?;
    Ok(parse_summary(&v))
}

/// 解析学期汇总。
#[must_use]
pub fn parse_summary(v: &Value) -> SemesterSummary {
    let d = v.get("data").unwrap_or(v);
    SemesterSummary {
        sname: d
            .get("sname")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        semester_dis: d
            .get("semesterDis")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0),
        semester_valid_dis: d
            .get("semesterValidDis")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0),
        semester_count: d
            .get("semesterCount")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
        semester_valid_count: d
            .get("semesterValidCount")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    }
}

/// 查个人学期目标（runMode=1 校园跑 / 记分跑）。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn fetch_goal(client: &Client, run_mode: i64) -> Result<SemesterGoal, Error> {
    let raw = client.request(
        "POST",
        &format!("{}{}", hosts::RUN, PERSONAL_PATH),
        Some(&json!({ "runMode": run_mode })),
    )?;
    let v = expect_ok(&raw)?;
    Ok(parse_goal(&v))
}

/// 解析个人目标。字段名不稳定，逐个试探。
#[must_use]
pub fn parse_goal(v: &Value) -> SemesterGoal {
    let d = v.get("data").unwrap_or(v);
    let num = |keys: &[&str]| -> f64 {
        for k in keys {
            if let Some(x) = d.get(*k) {
                if let Some(n) = x.as_f64() {
                    return n;
                }
                if let Some(s) = x.as_str().and_then(|s| s.parse::<f64>().ok()) {
                    return s;
                }
            }
        }
        0.0
    };
    SemesterGoal {
        // 真实字段名（7.4.01 实测）：semesterGoal / semesterValid / startDate / endDate
        target_dis: num(&[
            "semesterGoal",
            "targetDis",
            "semesterTargetDis",
            "selDistance",
        ]),
        target_count: crate::number::f64_to_i64(num(&[
            "targetCount",
            "semesterTargetCount",
            "selCount",
        ]))
        .unwrap_or(0),
        begin_ms: crate::number::f64_to_i64(num(&["startDate", "beginTime", "startTime"]))
            .unwrap_or(0),
        end_ms: crate::number::f64_to_i64(num(&["endDate", "endTime", "stopTime"])).unwrap_or(0),
        sname: d
            .get("sname")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        valid_dis: num(&["semesterValid"]),
        goal_method: crate::number::f64_to_i64(num(&["goalMethod"])).unwrap_or(0),
        sid: crate::number::f64_to_i64(num(&["sid"])).unwrap_or(0),
        raw: d.clone(),
    }
}

/// 本地反算「有效次数」。服务端在 `goalMethod=2` 的学校把次数两项恒置 0，
/// 但记录列表里每条都带 `validDis` / `sportType`，按学期起止筛一遍就能算出来。
///
/// 返回 (有效计分跑次数, 这些跑分布在多少个自然日)。次数按「服务端自己给的
/// validDis > 0」计，不做任何日上限假设——日上限那套只影响里程，不影响次数。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn derived_count(client: &Client, begin_ms: i64, end_ms: i64) -> Result<(usize, usize), Error> {
    use std::collections::BTreeSet;
    let mut days: BTreeSet<String> = BTreeSet::new();
    let mut runs = 0usize;
    // 一学期最多翻三页（150 条），够到学期起点就停
    for page in 1..=3u32 {
        let v = super::records::list_records(client, page, 50, 1)?;
        // `list_records` 回 `{"records": [...]}`，也兼容直接给数组。
        let arr = super::records::records_of(&v);
        if arr.is_empty() {
            break;
        }
        for r in &arr {
            let st = r
                .get("startTime")
                .and_then(serde_json::Value::as_i64)
                .or_else(|| {
                    r.get("startTime")
                        .and_then(|x| x.as_str())
                        .and_then(|s| s.parse::<i64>().ok())
                })
                .unwrap_or(0);
            let ms = if st > 0 && st < 100_000_000_000 {
                st * 1000
            } else {
                st
            };
            if ms < begin_ms || ms > end_ms {
                continue;
            }
            // 列表接口的字段名经过 `records::normalize_list`：有效里程叫
            // `validDistance`（原始字段 `validDis`），`sportType` 可能没下发——
            // 请求本身就是 type=1（计分跑），缺字段按计分跑算。
            if r.get("sportType")
                .and_then(serde_json::Value::as_i64)
                .is_some_and(|s| s != 1)
            {
                continue;
            }
            let valid = r
                .get("validDistance")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| r.get("validDis").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0);
            if valid <= 0.0 {
                continue;
            }
            runs += 1;
            days.insert(super::flow::day_key_of(ms));
        }
    }
    Ok((runs, days.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_summary() {
        let v = json!({
            "data": {
                "sname": "2024-2025学年第二学期",
                "semesterDis": 12500.5,
                "semesterValidDis": 9800.0,
                "semesterCount": 12,
                "semesterValidCount": 9
            }
        });
        let s = parse_summary(&v);
        assert_eq!(s.sname, "2024-2025学年第二学期");
        assert!((s.semester_valid_dis - 9800.0).abs() < 1e-9);
        assert_eq!(s.semester_valid_count, 9);
        assert!((s.valid_ratio() - 0.784).abs() < 0.001);
    }

    #[test]
    fn empty_summary_is_zero() {
        let s = parse_summary(&json!({}));
        assert_eq!(s.semester_dis, 0.0);
        assert_eq!(s.valid_ratio(), 0.0);
    }

    #[test]
    fn parses_goal_variants() {
        // 7.4.01 实测字段名
        let g = parse_goal(&json!({"data": {
            "sid": 9679,
            "sname": "2026-2027-1 2阶段",
            "startDate": 1_793_548_800_000i64,
            "endDate": 1_796_227_199_000i64,
            "semesterGoal": 60000,
            "semesterValid": 15000,
            "goalMethod": 2
        }}));
        assert_eq!(g.sname, "2026-2027-1 2阶段");
        assert!((g.target_dis - 60000.0).abs() < 1e-9);
        assert!((g.valid_dis - 15000.0).abs() < 1e-9);
        assert_eq!(g.sid, 9679);
        assert_eq!(g.goal_method, 2);
        assert_eq!(g.begin_ms, 1_793_548_800_000);
        assert!((g.percent() - 25.0).abs() < 1e-9);
        assert!((g.remaining() - 45000.0).abs() < 1e-9);

        // 旧字段名仍可用
        let g2 = parse_goal(&json!({"data": {"selDistance": "45000", "selCount": "20"}}));
        assert!((g2.target_dis - 45000.0).abs() < 1e-9);
        assert_eq!(g2.target_count, 20);
    }

    #[test]
    fn remaining_is_clamped() {
        let g = SemesterGoal {
            target_dis: 60000.0,
            target_count: 30,
            ..Default::default()
        };
        assert!((g.remaining_dis(20000.0) - 40000.0).abs() < 1e-9);
        assert_eq!(g.remaining_dis(80000.0), 0.0, "超额时不能为负");
        assert_eq!(g.remaining_count(10), 20);
        assert_eq!(g.remaining_count(50), 0);
    }

    #[test]
    fn term_window() {
        let g = SemesterGoal {
            begin_ms: 1_700_000_000_000,
            end_ms: 1_700_000_000_000 + 100 * 86_400_000,
            ..Default::default()
        };
        assert!(g.in_term(1_700_000_000_000 + 50 * 86_400_000));
        assert!(!g.in_term(1_700_000_000_000 - 86_400_000));
        assert_eq!(g.days_left(1_700_000_000_000 + 90 * 86_400_000), 10);
    }

    // ---- merged from former `mod real_payload_tests` ----

    /// 7.4.01 响应结构（字段名经实测确认，账号信息已脱敏）
    #[test]
    fn parses_real_7401_payload() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"error":10000,"message":"成功","data":{"sid":9679,"sname":"2026-2027-1 2阶段","startDate":1793548800000,"endDate":1796227199000,"semesterGoal":0,"semesterValid":0,"goalMethod":2}}"#,
        ).unwrap();

        let g = parse_goal(&v);
        assert_eq!(g.sname, "2026-2027-1 2阶段", "学期名要能解出来");
        assert_eq!(g.sid, 9679);
        assert_eq!(g.goal_method, 2);
        assert_eq!(g.begin_ms, 1_793_548_800_000, "startDate 毫秒");
        assert_eq!(g.end_ms, 1_796_227_199_000, "endDate 毫秒");
        assert!(g.end_ms > 0, "结束时间必须解析成功，否则天数算不出来");

        // 2026-11-15 在学期内
        let now = 1_794_700_000_000i64;
        assert!(g.in_term(now));
        let d = g.days_left(now);
        assert!(d > 0 && d < 60, "剩余天数应合理，实际 {d}");
    }
}
