//! 提交、详情上传与报文收尾。
//!
//! 把采样结果装配成报文发给服务端，成功后补传 OBS 明细；
//! 也包含静默窗口判断与 gzip 辅助。

use serde_json::{Value, json};

use super::{Log, RunOutcome, RunParams, dry_run};
use crate::api::client::Client;
use crate::api::obs;
use crate::error::{Error, ErrorKind};

/// 完整流程：自检通过后上传明细并提交成绩。
///
/// `confirm` 返回 false 时在提交前中止，已上传的 OBS 对象保留（不影响）。
/// 主体配速提示。返回 `None` 表示不用提示。
///
/// **为什么要单独算主体配速**：起步窗口是「占时长但不产里程」的——
/// `startup_sec` 秒里几乎不动，剩下的时间必须把全部里程跑完。所以真正
/// 发出去的逐点配速是**主体配速**，不是「距离/时长」那个平均值，两者能
/// 差半分钟以上。
///
/// 这个差别决定一条记录看起来红不红：学校区间 5'00"~10'00" 时，平均
/// 5'47" 听着合规，主体却是 4'57" —— 已经在上界外面，整条线全红。生成
/// 过程里原本没有任何地方会把这件事说出来。
///
/// 只提示，不改参数：距离和时长是用户选的，主体配速是它们的数学结果。
#[must_use]
pub fn body_pace_note(
    distance_m: f64,
    duration_sec: i64,
    pace_range: Option<(f64, f64)>,
) -> Option<String> {
    let (pa, pb) = pace_range?;
    if !distance_m.is_finite() || distance_m <= 0.0 || duration_sec <= 0 {
        return None;
    }
    let (fast, slow) = (pa.min(pb), pa.max(pb));
    if !(fast.is_finite() && slow.is_finite()) || slow <= 0.0 {
        return None;
    }
    let startup = crate::track::startup_sec(duration_sec).max(0) as f64;
    let run_sec = (duration_sec as f64 - startup).max(1.0);
    let body_pace = 1_000.0 / (60.0 * (distance_m / run_sec));
    let fmt = |m: f64| {
        let mm = m.floor() as i64;
        let ss = ((m - mm as f64) * 60.0).round() as i64;
        format!("{mm}'{ss:02}\"")
    };
    // 距边界的余量（秒/公里）；负数是已经越界。
    let margin_fast = (body_pace - fast) * 60.0;
    let margin_slow = (slow - body_pace) * 60.0;
    let worst = margin_fast.min(margin_slow);
    if worst < 0.0 {
        let side = if margin_fast < 0.0 {
            "快于下界"
        } else {
            "慢于上界"
        };
        return Some(format!(
            "! [pace] 主体配速 {} {}（区间 {}~{}，起步窗口 {}s 不产里程）——逐点几乎全部会标红，建议把时长调长或距离调短。",
            fmt(body_pace),
            side,
            fmt(fast),
            fmt(slow),
            startup as i64
        ));
    }
    if worst < 40.0 {
        return Some(format!(
            "! [pace] 主体配速 {} 距区间边界只有 {:.0} 秒（区间 {}~{}）——正常的逐点波动就会越过边界标红，建议留出 1 分钟以上余量。",
            fmt(body_pace),
            worst,
            fmt(fast),
            fmt(slow)
        ));
    }
    Some(format!(
        "[pace] 主体配速 {}（区间 {}~{}，余量 {:.0} 秒）",
        fmt(body_pace),
        fmt(fast),
        fmt(slow),
        worst
    ))
}

/// 本机今天的日期键 `YYYY-MM-DD`（东八区）。
pub(super) fn local_day_key() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    day_key_of(secs * 1000)
}

/// 毫秒戳 → 东八区日期键 `YYYY-MM-DD`。
pub(crate) fn day_key_of(ms: i64) -> String {
    let days = (ms / 1000 + 8 * 3600) / 86400;
    // 从 1970-01-01 起算的民用历
    let (mut y, mut d) = (1970i64, days);
    loop {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if d >= len {
            d -= len;
            y += 1;
        } else {
            break;
        }
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let md = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1usize;
    for (i, &len) in md.iter().enumerate() {
        if d < len {
            month = i + 1;
            break;
        }
        d -= len;
    }
    format!("{y:04}-{month:02}-{:02}", d + 1)
}

/// 本机当前时间 `HH:MM:SS`（本地时区）。
pub(super) fn local_hms() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // 本机时区偏移：东八区用固定 +8（项目其余地方同样按 +8 处理日期）
    let local = (secs + 8 * 3600) % 86400;
    format!(
        "{:02}:{:02}:{:02}",
        local / 3600,
        (local % 3600) / 60,
        local % 60
    )
}

/// 完整跑一遍：取规则、选围栏、取打卡点、规划并合成轨迹，
/// 提交前调用 `confirm`，它回 `false` 就中止（已上传的 OBS 对象保留）。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn run_full(
    client: &Client,
    p: &RunParams,
    log: &mut Log,
    confirm: &mut dyn FnMut(&RunOutcome) -> bool,
) -> Result<RunOutcome, Error> {
    // 前七步与 dry_run 完全一致
    let mut out = dry_run(client, p, log)?;

    // ❼.4 提交前两道闸门：被标记、被冻结，都不该继续。
    //
    // 这两件事一旦发生，继续提交只会往名单里再加一条：
    // - cheatlist 的 `self` 非 null = 已被标记（很多判定是事后跑批做的，
    //   「提交成功」不代表干净）
    // - `freezeRunTime` 晚于现在 = 跑步冻结期，App 里连开始按钮都是倒计时的
    //   （字段没下发只是「未知」，不构成拦截理由，见 policy::PolicyInfo）
    //
    // 都只做「明确异常才拦」：查询失败按未知放行并打日志，不能因为一个
    // 只读接口挂了就让人跑不了步。
    // 日上限现在从服务端 policy 的 `runRuleModel.dayGoal` 读（实测某校 3000m），
    // 老代码写死 5000 导致 5000 以内的超量提交照样放行——超出的那部分服务端
    // 直接不计有效里程，等于白跑。读不到才退回 DEFAULT_DAILY_CAP_M。
    // 「今天已经跑过多少」仍以服务端记录列表为准，查不到就只打日志不判断。
    match crate::api::records::list_records(client, 1, 30, 1) {
        Ok(v) => {
            let today = local_day_key();
            let mut done = 0.0f64;
            // `list_records` 回的是**对象** `{"records": [...]}`（见
            // `api::records::list_records`——它走 `normalize_list`，返回对象），
            // 原来这里只判 `v.as_array()` ⇒ 分支永远不进 ⇒ 「今日已跑」恒为 0
            // ⇒ 日上限**从来没有真正拦过任何一次提交**（实测当天已跑 2262m，
            // 日志仍报「今日已跑 0m」）。`semester::derived_count` 里已经是
            // 「数组或 `records` 字段」两解，这里统一走 `records::records_of`。
            for r in crate::api::records::records_of(&v) {
                let st = r
                    .get("startTime")
                    .and_then(serde_json::Value::as_i64)
                    .or_else(|| {
                        r.get("startTime")
                            .and_then(|x| x.as_str())
                            .and_then(|s| s.parse::<i64>().ok())
                    })
                    .unwrap_or(0);
                // startTime 可能是秒也可能是毫秒（服务端两种都见过）。
                // 按数量级判断：小于 1e11 当秒处理，乘 1000——之前直接按
                // 毫秒算，结果全落到 1970 年，日上限永远显示 0m。
                let st_ms = if st > 0 && st < 100_000_000_000 {
                    st * 1000
                } else {
                    st
                };
                if day_key_of(st_ms) == today {
                    done += r
                        .get("totalDis")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                }
            }
            let after = done + p.distance_m;
            let (cap, cap_src) = crate::api::policy::daily_cap_m(client, p.run_mode);
            log(&format!(
                "[quota] 今日已跑 {done:.0}m，本次 {:.0}m，合计 {after:.0}m（日上限 {cap}m，来自 {cap_src}）",
                p.distance_m
            ));
            if after > cap as f64 {
                // 超日上限直接拦：超出部分不计入有效里程，等于白跑，而且
                // 一条明显超量的记录更容易被风控盯上。要硬跑就显式开开关。
                if crate::config::global().run.ignore_daily_limit
                    || crate::api::gates::ignore_daily_limit()
                {
                    log(&format!(
                        "! [quota] 超日上限 {}m，但已开启「忽略每日上限」，继续提交",
                        (after - cap as f64).round()
                    ));
                } else {
                    return Err(ErrorKind::client(format!(
                        "今日已跑 {done:.0}m，再加 {:.0}m 合计 {after:.0}m，超过日上限 {cap}m。\n    \
                         超出部分不计入有效里程。把距离降到 {:.0}m 以内，\n    \
                         或者打开网页「更多设置 → 硬跑闸门 → 忽略每日上限」，\n    \
                         或设 PACE_IGNORE_DAILY_LIMIT=1 硬跑。",
                        p.distance_m,
                        (cap as f64 - done).max(0.0)
                    )));
                }
            }
        }
        Err(e) => log(&format!("[quota] 今日记录查询失败（不判断日上限）: {e}")),
    }

    // 有效时段：服务端窗口外直接回 11016，本地先看一眼能省一次白跑。
    // 时段按学校下发（randomValidTimes），拿不到就不判断。
    match crate::api::policy::valid_time_window(client) {
        Some((start, end)) => {
            let now = local_hms();
            if crate::api::policy::in_window(&now, &start, &end) {
                log(&format!(
                    "√ [window] 当前 {now} 在有效时段 {start}–{end} 内"
                ));
            } else {
                return Err(ErrorKind::client(format!(
                    "当前 {now} 不在学校有效时段 {start}–{end} 内，服务端会回 11016（不在有效时段）。\n    换个时间再跑，别在这里白烧一次提交。"
                )));
            }
        }
        None => log("[window] 拿不到学校时段（不影响提交）"),
    }

    // 月度抽检：命中就要真人做支付宝信用分核验，自动化替不了。
    // 只提醒不拦——核验在提交之后做，拦住了反而让人没法跑完再看。
    match crate::api::policy::monthly_verify_needed(client) {
        Ok(true) => log(
            "! [verify] 本月被抽中信用分核验：跑完要去 App 里做支付宝核验，\n    不做的话这条成绩可能判不达标（自动化替不了）",
        ),
        Ok(false) => log("√ [verify] 本月未被抽中核验"),
        Err(e) => log(&format!("[verify] 核验状态查询失败（不影响提交）: {e}")),
    }

    // 跑步冻结：`freezeRunTime > 现在` 就别提交，冻结期提交等于自己往名单里加条。
    {
        let now = crate::crypto::envelope::now_ms();
        match out.policy.freeze_run_time {
            Some(freeze) if freeze > now => {
                let left = (freeze - now) / 1000;
                return Err(ErrorKind::client(format!(
                    "账号处于跑步冻结期，还剩 {left} 秒（至 {}）：冻结期提交会被再记一次违规。\n    等解冻后再跑，或用 App 里的申诉通道。",
                    freeze / 1000
                )));
            }
            Some(freeze) if freeze > 0 => log(&format!(
                "√ [freeze] 无冻结（上次冻结已于 {} 结束）",
                freeze / 1000
            )),
            Some(_) => log("√ [freeze] 无冻结"),
            None => log(
                "! [freeze] 服务端未下发 freezeRunTime（未知，不等于没冻结）：\n    去 App 跑步页看开始按钮有没有倒计时；有就等解冻，别硬提",
            ),
        }
    }

    {
        use crate::api::cheat::Status;
        match crate::api::cheat::query(client, 1, &mut |l| log(l)) {
            Ok(rep) => match rep.status() {
                Status::Flagged => {
                    if crate::config::global().run.ignore_cheat_flag
                        || crate::api::gates::ignore_cheat_flag()
                    {
                        // 名单里的记录是**过去**留下的（旧轨迹的毛病）。新轨迹
                        // 修好之后本来值得再试一条 —— 但「提交成功」不等于
                        // 「没被标记」，所以这个开关必须显式开，而且留日志。
                        log(&format!(
                            "! [cheat] 账号在服务端违规名单里（{}），但已开启「忽略违规名单」，继续提交",
                            rep.summary()
                        ));
                    } else {
                        return Err(ErrorKind::client(format!(
                            "服务端已把当前账号标记为违规（{}）：先处理，别继续提交。\n    核对：App「我的 → 跑步记录」里看哪几条被标；名单和「冻结」是两回事，没冻结也会被这条拦住。\n    确认名单里是旧轨迹、且现在的轨迹形状已经改好，才打开网页「更多设置 → 硬跑闸门 → 忽略违规名单」，或设 run.ignore_cheat_flag（PACE_IGNORE_CHEAT_FLAG=1）再试一条。详见 [cheat] 那几行",
                            rep.summary()
                        )));
                    }
                }
                Status::NoRecord => log("√ [cheat] 违规名单自查：当前账号无记录"),
                s => log(&format!(
                    "[cheat] 自查结果未知（{}），按放行处理",
                    s.label()
                )),
            },
            Err(e) => log(&format!("[cheat] 自查失败（不影响提交）: {e}")),
        }
    }

    if out.report.blocked() {
        return Err(ErrorKind::client(format!(
            "自检未通过，不提交：{}",
            out.report.summary()
        )));
    }
    if !confirm(&out) {
        log("[flow] 已取消，未提交");
        return Ok(out);
    }

    // ❼.5 反检测体检：按 7.4.01 的本地规则先过一遍
    {
        // 必须是轨迹点（400 个），不是打卡点（5 个）
        let xy: Vec<(f64, f64)> = out.track.iter().map(|t| (t.lat, t.lon)).collect();
        let rep = crate::track::detect::inspect(
            &xy,
            &out.sim.speed_buckets,
            crate::track::detect::PointRule::default(),
            // 起步窗口内点几乎不动是真机行为，不按「站着」判
            out.start_ms + crate::track::startup_sec(p.duration_sec) * 1000,
        );
        log(&format!("[detect] {}", rep.summary()));
        // 服务端「经过点位」到底比哪套坐标？BD-09 与 GCJ-02 差 850m，
        // 选错一套整条记录的点位项就全 False（实测两条记录都这样）。
        for (i, raw) in out.points.points.iter().enumerate() {
            let name = raw.get("pointName").and_then(|v| v.as_str()).unwrap_or("");
            let bd = (
                raw.get("lat")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0),
                raw.get("lon")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0),
            );
            let gcj = (
                raw.get("glat")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0),
                raw.get("glon")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0),
            );
            let d_bd = xy
                .iter()
                .map(|p| crate::track::geo::distance(*p, bd))
                .fold(f64::MAX, f64::min);
            let d_gcj = xy
                .iter()
                .map(|p| {
                    let (a, o) = crate::api::coord::bd09_to_gcj02(p.0, p.1);
                    crate::track::geo::distance((a, o), gcj)
                })
                .fold(f64::MAX, f64::min);
            log(&format!(
                "[point-dist] #{i} {name}: BD-09 {d_bd:.1}m / GCJ-02 {d_gcj:.1}m"
            ));
        }
        for line in rep.lines().iter().take(5) {
            log(&format!("  · {line}"));
        }
        if rep.blocked() {
            return Err(ErrorKind::client(
                "点位体检未通过，提交会被判异常，已中止".into(),
            ));
        }
    }

    // ⑧ 组装并提交（必须先提交，OBS 的 objectKey 和桶 id 都要 rrid）
    let start_ms = out.start_ms;
    let uid = client
        .credentials()
        .and_then(|c| c.uid.as_ref())
        .cloned()
        .unwrap_or_default();
    let unid = client
        .credentials()
        .and_then(|c| c.unid.as_ref())
        .cloned()
        .unwrap_or_default();
    let uuid = crate::api::client::uuid_v4().to_uppercase();
    let stop_ms = start_ms + p.duration_sec * 1000;

    // ❼.7 提交台账：**发请求之前**先把「要提交这个时间段」落盘。
    //
    // 顺序不能反过来。先发后记的话，进程在请求发出后崩掉就没有任何痕迹，
    // 下次启动会认为这段时间没提交过，再跑一次就是同一时间段两条记录——
    // 那是服务端最容易判定异常的形态（一个人不可能同时跑两次）。
    //
    // 三道拦截见 `guard::Guard::check`：上次结果未知 → 拦；时间段重叠 →
    // 拦；不同账号 → 各记各的。
    let mut guard = crate::api::guard::Guard::open(&crate::api::session::data_dir(), &uid)?;
    // 有别的时段的未知结果时放行（它不影响这一段的判重），但要说一声：
    // 那条记录可能已经在服务端，用户该去核对。
    if let Some((ps, pe)) = guard.pending_range() {
        log(&format!(
            "! [guard] 另有 {} ~ {} 的提交结果未知（与本次不重叠，不影响提交）。\
             建议到运动记录页核对那条是否入账。",
            crate::api::guard::fmt_ms(ps),
            crate::api::guard::fmt_ms(pe)
        ));
    }
    guard.begin(&uuid, start_ms, stop_ms)?;
    log(&format!(
        "[guard] 台账已记 pending（{start_ms} ~ {stop_ms}），提交中…"
    ));

    // 必到点直接复用 `dry_run` 那一份（`out.fixed`）：它是点位里 `type=2`
    // 标记与 `fivePointJson` 的由来，自检和提交必须是同一份输入。
    // geoFencesJson：真机的围栏对象是
    // `{distance:0.0, id:1668, name:"学校", points:[{lat,lng,glat,glng}…]}`。
    // 我们早先只发 `{points:[…]}`，少了 id / name / distance 三个字段——
    // 围栏 id 在真机报文里是**只**出现在这里的（runAreaId 是 -1），
    // 缺了它服务端就没有「这次跑的是哪个围栏」的凭据。
    let geo_fences = out.fence.as_ref().map_or_else(
        || "[]".into(),
        |f| {
            crate::api::fence::geo_fence_json(
                f.selected.run_area_id,
                f.selected.fence_id,
                &f.selected.name,
                &f.selected.polygons[0],
            )
        },
    );

    let params = crate::api::submit::SubmitParams {
        uid: uid.clone(),
        unid: unid.clone(),
        uuid: uuid.clone(),
        sport_type: p.sport_type,
        total_distance_m: out.real_length_m,
        total_time_sec: p.duration_sec,
        total_steps: out.total_steps,
        start_time_ms: start_ms,
        stop_time_ms: stop_ms,
        // selDistance 用规则给的最小里程，不是用户设的目标
        sel_distance_m: out.policy.min_distance,
        sel_run_time_sec: p.duration_sec,
        policy: out.policy.policy.to_string(),
        // 这里给的是**真实**围栏 id：save_record 顶层 `runAreaId` 用它（没有
        // 真机样本证明这个接口也发 -1，不改）。`fixed_point_json` 那个
        // envelope 里的 `runAreaId` 由 submit::build 单独处理成 -1（真机值），
        // 见 submit::payload_run_area_id。
        run_area_id: out.fence.as_ref().map_or(-1, |f| f.selected.run_area_id),
        geo_fences_json: geo_fences,
        total_ascent: 0,
        alt_range: p.alt_range,
    };

    // 报文的桶必须来自 sim，不能在这里重新生成——否则自检、提交、明细
    // 三处数据不一致（见 submit::build 的注释）。
    //
    // 点位**不重建**：直接用 `dry_run` 里自检校验过的那一份
    // （`out.submission_points`）。`build_from_points` 原样收下，一个字节都
    // 不重算，这是 A4「两份实例」的结构性修法。
    let submission = crate::api::submit::build_from_points(
        &params,
        &out.track,
        &out.fixed,
        &out.sim,
        out.submission_points.clone(),
    )?;
    // 结构上不可能不等（同一个 Vec 的克隆），但真出现「谁在中途改了点位」
    // 就是 A4 回归，宁可在这里停住也别把两份数据分别发出去。
    if submission.points != out.submission_points {
        return Err(ErrorKind::client(
            "点位数组在自检与提交之间被改动过（A4 回归）".into(),
        ));
    }

    // 7.4.01 已移除 BODY_SENSORS，报文里不许出现心率字段
    let mut body = submission.save_record.clone();
    let dropped = crate::track::detect::strip_forbidden(&mut body);
    if !dropped.is_empty() {
        log(&format!(
            "[detect] 已剔除不该有的字段: {}",
            dropped.join(", ")
        ));
    }
    // 自由跑 / 户外跑：save/record 报文整个省略 fivePointJson。
    // neko 实测 sportType=4 这样发服务端收下且 App 归到自由跑；发空串
    // envelope 则归类不确定（issue #35 的本地补丁就是发空串，没敢合）。
    // fivePointJson 不进签名（31 字段里没有它），移除不影响签名。
    // OBS 明细的 fixed_point_json 仍发 envelope（内层空数组），与 neko 一致。
    if omit_five_point_for_free_run(&mut body, p.free_run) {
        log("[submit] 自由跑：报文省略 fivePointJson");
    }
    // 派生字段互校：爬升 / 卡路里 / 功率 / 配速 / 圈数据必须与点位列自洽。
    // 这些都是「填错了也能提交成功」的字段，回退成常量只会让服务端把整条
    // 记录判成来源可疑，所以宁可在这里拦下。
    let derived_problems = crate::api::submit::audit_derived(&body, &submission.points);
    if !derived_problems.is_empty() {
        return Err(ErrorKind::client(format!(
            "报文派生字段自检失败（未提交）：{}",
            derived_problems.join("；")
        )));
    }
    log("√ [selfcheck] 派生字段与点位列自洽（爬升/卡路里/功率/配速/圈）");
    // 必到点次序回显。App 详情页的「必到点位」就是按这段报文显示的：
    // position 必须是 0,1,2,… 连续递增、数组同序、isFixed 只有首点为 1。
    // 只要这一行不对，页面上就一定会少点位，先查这里再查轨迹。
    if let Ok(env) = serde_json::from_str::<serde_json::Value>(
        body.get("fivePointJson")
            .and_then(|v| v.as_str())
            .unwrap_or("{}"),
    ) && let Some(inner) = env
        .get("fivePointJson")
        .and_then(|v| v.as_str())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .and_then(|v| v.as_array().cloned())
    {
        let list: Vec<String> = inner
            .iter()
            .map(|f| {
                format!(
                    "{}:{}#{}(isFixed={})",
                    f.get("position")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(-1),
                    f.get("pointName").and_then(|v| v.as_str()).unwrap_or(""),
                    f.get("id")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(-1),
                    f.get("isFixed")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(-1),
                )
            })
            .collect();
        log(&format!(
            "[fixed-point] {} 个必到点：{}",
            list.len(),
            list.join(" → ")
        ));
    }
    log(&format!(
        "√ [submit] 报文已组装，{} 个轨迹点",
        out.track.len()
    ));

    log("[submit] 提交成绩…");
    // runes/runef 关联头：策略下发时刻+uid、运行uuid+开始时刻
    let runes = format!("{}{}", out.policy.timestamp, uid);
    let runef = format!("{uuid}{start_ms}");
    let data = match crate::api::submit::save_record_detailed(client, &body, &runes, &runef) {
        Ok(d) => d,
        Err(f) => {
            // 只有「服务端明确驳回」才释放时间段。网络错误、HTTP 异常、
            // 响应解析失败一律留着 pending —— 请求可能已经入账，只是我们
            // 没看到回执。这条区分是整套台账的立足点。
            if f.rejected {
                guard.rejected(&uuid)?;
                log("[guard] 服务端明确驳回，已释放该时间段");
            } else {
                log("[guard] 提交结果未知，台账保留 pending（不会自动重试）");
            }
            // 服务端对上传失败有 3 天窗口（App 文案：「成绩已暂时保存至本地，
            // 请于3天内上传成绩」）。所以提交失败不等于白跑，别急着重新刷一条
            // ——先确认这条有没有入账，重复提交才是真麻烦。
            log(&format!("! [submit] 提交失败：{}", f.message));
            log(
                "  服务端有 3 天补传窗口：这条记录客户端侧已生成，先到 App 记录页\n  \
                 核对是否入账，别立刻重刷（重复提交比失败更麻烦）",
            );
            return Err(ErrorKind::protocol(f.message));
        }
    };
    out.submitted = true;
    out.record_id = crate::api::submit::extract_record_id(&data);
    if let Some(rrid) = out.record_id {
        // 台账落账失败不该让整次提交失败（记录已经入账了），但要说出来。
        if let Err(e) = guard.accepted(&uuid, rrid) {
            log(&format!(
                "[guard] 警告：台账写 accepted 失败（记录已提交）: {e}"
            ));
        }
    }
    log(&format!("√ [submit] 提交成功，记录 id={:?}", out.record_id));

    // ⑨ OBS：用 rrid 重算桶 id 和 objectKey
    let rrid = out.record_id.unwrap_or(0);
    log(&format!("[obs] 用 rrid={rrid} 上传明细…"));
    // OBS 的 fixed_point_json 要的是裸点位数组，不是主报文那层 envelope。
    // 之前把 envelope 整个塞进来，服务端解不出点位列表。
    // OBS 的 fixed_point_json 要的是**完整 envelope**（含 fivePointJson 内层串、
    // useZip、runAreaId、geoFencesJson、freedomShowFence），不是裸点位数组。
    // 实测真机报文就是这么发的；传裸数组时服务端解析不出点位，于是
    // 「按顺序通过所有点位」永远 false。
    // 从 submission 取（不是 body）：自由跑的 body 已省略 fivePointJson，
    // 但 OBS 明细仍要 envelope（内层空数组），submission 里始终保留。
    let five_pt = submission
        .save_record
        .get("fivePointJson")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    // 点位原样复用提交报文那一份（同一个 `Vec<Value>` 的引用），不重建。
    let payload = detail_payload_rrid(
        &out.sim,
        &uid,
        rrid,
        start_ms,
        &uuid,
        &five_pt,
        &submission.points,
    );
    // 本地时区和 UTC 各传一份：服务端拼 key 用哪个时区没有确定证据，
    // 猜错就等于轨迹对象不存在，记录点开只有标量数据。
    let keys = vec![
        // 10 位（带小时）——历史实现，出处是一句没有 APK 证据的旧注释
        crate::api::obs::detail_key(start_ms, &uuid),
        crate::api::obs::detail_key_utc(start_ms, &uuid),
        // rrid 前 4 位——前端注释的说法
        format!("run_data/{}/{rrid}.json", rrid / 1_000_000),
    ];
    let bytes = serde_json::to_vec(&payload)
        .map_err(|e| ErrorKind::client(format!("明细序列化失败: {e}")))?;
    let (ok, errs) = obs::upload_keys(client, &keys, &bytes);
    for e in &errs {
        log(&format!("  ⚠ {e}"));
    }
    if ok == 0 {
        log("⚠ [obs] 明细上传全部失败，记录已提交但详情页可能无轨迹");
    } else {
        log(&format!("√ [obs] {ok}/{} 个 key 上传成功", keys.len()));
    }
    out.obs_keys = keys;

    log(&format!("  静默窗口 {SILENCE_SEC} 秒内不要再发跑步请求"));

    // ⑩ 回读服务端判定。
    //
    // 服务端把裁定结果写在记录详情里：`isCheat`（作弊标志）、`stepFreqStatus`
    // （步频判定）、`validDis`（服务端算的有效距离）、`reasonList`（逐条规则
    // 的裁定）。这是唯一能确认「这一单到底算不算成绩」的依据——本地自检再
    // 全也只是猜。只读，失败不影响已经入账的记录。
    //
    // 参考：黑盒探测报告里 get_one_record 返回 53 字段，reason 文案形如
    // 「最少要跑2.00公里」「配速有效范围」。
    if let Some(rrid) = out.record_id {
        match crate::api::records::get_record(client, rrid) {
            Ok(d) => {
                let num = |k: &str| d.get(k).and_then(serde_json::Value::as_f64);
                let cheat = d
                    .get("isCheat")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(-1);
                let step_st = d
                    .get("stepFreqStatus")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(-1);
                let vd = num("validDis");
                let td = num("totalDis");
                let mut bad: Vec<String> = Vec::new();
                if cheat != 0 {
                    bad.push(format!("isCheat={cheat}（被判作弊）"));
                }
                if step_st != 0 {
                    bad.push(format!("stepFreqStatus={step_st}（步频异常）"));
                }
                if let (Some(v), Some(t)) = (vd, td)
                    && t > 0.0
                    && v + 1.0 < t
                {
                    bad.push(format!(
                        "validDis={v:.0}m < totalDis={t:.0}m（被扣了 {:.0}m）",
                        t - v
                    ));
                }
                // 记录状态：服务端把分类写在这里（App 记录列表的标签就来自它）。
                // 0=正常；其余按探测报告的状态枚举解释，未知值原样显示。
                let st = d
                    .get("status")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(-1);
                let st_label = match st {
                    0 => "正常",
                    1 => "作弊",
                    2 => "未打卡（点位）",
                    3 => "未上传",
                    4 => "配速过快",
                    5 => "步频过慢",
                    _ => "未知",
                };
                if let Some(info) = d.get("statusInfo").and_then(|v| v.as_str())
                    && !info.is_empty()
                {
                    log(&format!("  · 判定文案：{info}"));
                }
                if st != 0 {
                    bad.push(format!("status={st}（{st_label}）"));
                }
                log(&format!(
                    "√ [verify] 服务端判定：status={st}({st_label}) isCheat={cheat} stepFreqStatus={step_st} validDis={}/{}",
                    vd.map_or_else(|| "?".into(), |x| format!("{x:.0}m")),
                    td.map_or_else(|| "?".into(), |x| format!("{x:.0}m"))
                ));
                if let Some(list) = d.get("reasonList").and_then(|v| v.as_array()) {
                    for r in list {
                        let ok = r
                            .get("complete")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(true);
                        let reason = r.get("reason").and_then(|v| v.as_str()).unwrap_or("");
                        log(&format!("  · {} {}", if ok { "✓" } else { "✗" }, reason));
                        if !ok {
                            bad.push(format!("规则未达标：{reason}"));
                        }
                    }
                }
                if bad.is_empty() {
                    log("√ [verify] 这一条服务端认可：无作弊标记、无扣量、规则全达标");
                } else {
                    log(&format!("! [verify] 服务端有意见：{}", bad.join("；")));
                    // 把「哪条规则没过」映射成「下一步改什么」。
                    // 没有映射时不硬猜——服务端文案会变，猜错比不说更糟。
                    let text = bad.join(" ");
                    let mut tips: Vec<&str> = Vec::new();
                    if text.contains("配速") {
                        tips.push(
                            "配速不达标：调时长或距离，让平均配速落进区间（reasonList 里写了范围）",
                        );
                    }
                    if text.contains("步频") {
                        tips.push("步频不达标：检查 sportType 与步数设置，服务端按每分钟步数判");
                    }
                    if text.contains("点位") || text.contains("打卡") {
                        tips.push(
                            "点位没全过：把锚点挪开、换一条路线，或看 [fixed-point] 那行的下标",
                        );
                    }
                    if text.contains("最少要跑") || text.contains("分钟") {
                        tips.push("距离/时长不够：目标值要是服务端下发的最低要求，别自己往下调");
                    }
                    if text.contains("作弊") || text.contains("扣") {
                        tips.push(
                            "被扣量/判作弊：这一条已经记进违规计数，先停手查 [cheat] 与设备环境",
                        );
                    }
                    for t in tips {
                        log(&format!("    → {t}"));
                    }
                }
            }
            Err(e) => log(&format!("[verify] 回读失败（记录已提交，不影响成绩）: {e}")),
        }
    }

    Ok(out)
}

/// 提交后必须保持静默的时长（秒）。
///
/// 服务端会在提交后一段时间内拒绝新的跑步请求。提前再发就会被判异常。
pub const SILENCE_SEC: i64 = 600;

/// 判断距离上次提交是否已过静默窗口。
#[must_use]
pub fn silence_ok(last_submit_ms: i64, now_ms: i64) -> bool {
    now_ms - last_submit_ms >= SILENCE_SEC * 1000
}

/// 自由跑 / 户外跑的报文形状：整个省略 `fivePointJson`。
///
/// 该字段不进签名（见 submit 的 31 字段表），移除不影响签名；记分跑
/// （`free_run=false`）原样保留。返回是否真的移除了字段。
pub fn omit_five_point_for_free_run(body: &mut Value, free_run: bool) -> bool {
    if !free_run {
        return false;
    }
    body.as_object_mut()
        .is_some_and(|o| o.remove("fivePointJson").is_some())
}

/// 构造 OBS 明细载荷。
///
/// 服务端详情页会读这个对象来画轨迹，字段名要和 App 一致。
#[must_use]
pub fn detail_payload(
    points: &[crate::track::TrackPoint],
    sim: &crate::track::SimResult,
    p: &RunParams,
    uid: &str,
) -> Value {
    let route: Vec<Value> = points
        .iter()
        .map(|q| {
            json!({
                "lat": q.lat,
                "lon": q.lon,
                "time": q.time_ms,
            })
        })
        .collect();

    let speed_per_ten: Vec<Value> = sim
        .speed_buckets
        .iter()
        .map(|b| {
            json!({
                "beginTime": b.begin_time,
                "endTime": b.end_time,
                "distance": b.distance,
            })
        })
        .collect();
    let steps_per_ten: Vec<Value> = sim
        .step_buckets
        .iter()
        .map(|b| {
            json!({
                "beginTime": b.begin_time,
                "endTime": b.end_time,
                "stepsNum": b.steps_num,
                "maxDiff": b.max_diff,
                "minDiff": b.min_diff,
                "avgDiff": b.avg_diff,
            })
        })
        .collect();

    json!({
        "uid": uid,
        "sportType": p.sport_type,
        "totalDistance": sim.actual_length_m,
        "totalTime": p.duration_sec,
        "totalSteps": sim.total_steps,
        "route": route,
        "speedPerTenSec": speed_per_ten,
        "stepsPerTenSec": steps_per_ten,
    })
}

/// 带 rrid 的明细载荷（OBS 用，桶 id 走 `(rrid%100000)*1000+endSec`）。
///
/// `pts` 是**提交报文用的那一份点位数组**（`submit::Submission::points`，
/// 由 `submit::build_points` 造过一次）。这里原样放进 `run_data.allLocJson`，
/// 不再自己拼一份：
///
/// 早先这个函数内部又调了一次 `point_json_full`，而且 seed（`start_ms` 而不是
/// `start_ms ^ φ`）、平滑（不调 `smooth_point_speed`）、打卡点（`checkpoint_idxs`
/// 传空）三处都与 `submit::build` 不同。同一条轨迹于是有 `id` / `count` /
/// `radius` / `type` / `bdA` 两套值，而本地自检校验的是 `build` 那一套——
/// 「自检守 A、上传发 B」（AUDIT-round A4、`docs/fix/FIX-A4-SINGLE-POINT-SOURCE.md`）。
///
/// 现在点位与枚举/平滑/打卡标记全部来自同一份数据，这里只做「取用」。
// OBS 明细要 10 个字段，每个都来自不同的数据源（模拟结果、账号标识、时间
// 窗口、uuid、点位数组），拆结构体只会把这些东西再包一层而不会减少耦合，
// 所以这里保持平铺。
#[must_use]
pub fn detail_payload_rrid(
    sim: &crate::track::SimResult,
    uid: &str,
    rrid: i64,
    start_ms: i64,
    uuid: &str,
    five_point_json: &str,
    pts: &[Value],
) -> Value {
    let mut speed = sim.speed_buckets.clone();
    let mut steps = sim.step_buckets.clone();
    crate::track::buckets::apply_obs_ids(&mut speed, &mut steps, rrid, start_ms);

    // OBS 对象是 10 个 key，每个值都 gzip + base64。
    // 之前传的是明文 JSON，结构也不对，服务端读不出轨迹，详情页就显示
    // 「这条记录没有轨迹坐标」。
    //
    // 点位数组直接取调用方给的那一份（`submit::build_points` 的产物，与提交
    // 报文同源）。`type=2` 的打卡标记在那边已经按坐标标好，这里不再重算，
    // 也不需要复制——`allLocJson` 直接把这个引用序列化出去。

    // 圈数据：真机每 1000m 切一圈（末圈 isFullLap=false）。原来发空数组，
    // 等于告诉服务端「这条轨迹没有分段信息」——而圈配速、分段审核都读它。
    // 与点位同源：直接从即将上传的 pts 反解 totalDis/totalTime/bdA，
    // 步数按里程比例从 totalSteps 分配（真机点位里没有 steps 字段）。
    let laps =
        crate::api::submit::build_laps_from_points(pts, start_ms, i64::from(sim.total_steps));
    // 分段配速：真机是「起步段 + 20 秒窗口 + 收尾段」，`avgSpeed` 填配速
    // （分/公里）而不是 m/s。这里和点位同源，段里程之和精确等于 totalDis。
    let segments =
        crate::api::submit::build_segments_from_points(pts, start_ms, i64::from(sim.total_steps));
    let run_wrap = json!({
        "allLocJson": serde_json::to_string(pts).unwrap_or_else(|_| "[]".into()),
        "useZip": false,
    });

    json!({
        "rrid": gz_str(&rrid.to_string()),
        "uuid": gz_str(uuid),
        "uid": gz_str(uid),
        "run_data": gz_json(&run_wrap),
        "fixed_point_json": gz_str(five_point_json),
        // 原来发空数组（`[]`）。真机这列是 25 段「起步段 + 20 秒窗口」的
        // 分段配速；空数组等于告诉服务端「这条轨迹没有分段信息」，分段
        // 审核和配速曲线都拿不到数据。
        "segment_json": gz_json(&Value::Array(segments)),
        "speed_json": gz_json(&Value::Array(
            speed.iter().map(|b| serde_json::to_value(b).unwrap_or(Value::Null)).collect::<Vec<_>>()
        )),
        "step_freq_json": gz_json(&Value::Array(
            steps.iter().map(|b| serde_json::to_value(b).unwrap_or(Value::Null)).collect::<Vec<_>>()
        )),
        "laps_json": gz_json(&Value::Array(laps)),
        // 真机对象顶层只有 10 个键，**没有** extension_json：固定点位、
        // 圈、rrid、runFaceCheck、run_data、分段、速度、步频、uid、uuid。
        // 早先按 Inverx / ydsj-auto 两处实现的说明多发了 extension_json
        // （空串的 gzip）。现在有真机对象直接对拍，多一个键就是差异，
        // 删掉最干净。
        "runFaceCheck": gz_str(""),
    })
}

/// gzip + base64。服务端解这层压缩才读得到内容。
pub(super) fn gz(bytes: &[u8]) -> String {
    use base64::Engine;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    let mut e = GzEncoder::new(Vec::new(), Compression::default());
    let _ = e.write_all(bytes);
    let out = e.finish().unwrap_or_default();
    base64::engine::general_purpose::STANDARD.encode(out)
}

pub(super) fn gz_str(v: &str) -> String {
    gz(v.as_bytes())
}

pub(super) fn gz_json(v: &Value) -> String {
    gz(v.to_string().as_bytes())
}

/// 生成两个 objectKey 并上传。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn upload_detail(
    client: &Client,
    payload: &Value,
    p: &RunParams,
    start_ms: i64,
    uid: &str,
    log: &mut Log,
) -> Result<Vec<String>, Error> {
    let uuid = crate::api::client::uuid_v4();
    let keys = vec![
        obs::detail_key(start_ms, &uuid),
        obs::fallback_key(uid, p.sport_type, start_ms / 1000, &uuid),
    ];
    let bytes = serde_json::to_vec(payload)
        .map_err(|e| ErrorKind::client(format!("明细序列化失败: {e}")))?;
    log(&format!("[obs] 上传明细 {} 字节…", bytes.len()));
    let (ok, errs) = obs::upload_keys(client, &keys, &bytes);
    for e in &errs {
        log(&format!("  ⚠ {e}"));
    }
    if ok == 0 {
        return Err(ErrorKind::client("OBS 全部 key 上传失败".into()));
    }
    log(&format!("√ [obs] {ok}/{} 个 key 上传成功", keys.len()));
    Ok(keys)
}
