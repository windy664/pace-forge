//! 硬跑闸门的读取与保存。
//!
//! 手机端没有终端，改不了 `PACE_*` 环境变量，所以这两道闸门要在网页上
//! 能开关；状态落在数据目录的 `gates.json`，重启后仍然生效。

use serde_json::{Value, json};

use crate::api::gates::{self, Gates};
use crate::error::Error;
use crate::web::http::{json_err, json_ok};

/// 当前运行期开关，附带 `config.toml` / 环境变量里的启动期值。
///
/// 两个来源是「或」的关系：启动期已经打开时，网页上显示为已开，网页
/// 开关关掉也不会撤销配置层的授权。
pub(crate) fn handle_gates_get(request: tiny_http::Request) -> Result<(), Error> {
    json_ok(request, snapshot(gates::current()))
}

/// 保存网页上的开关。body 里至少给一个布尔字段。
pub(crate) fn handle_gates_put(request: tiny_http::Request, body: &Value) -> Result<(), Error> {
    let Some(next) = merge(body, gates::current()) else {
        return json_err(
            request,
            "body 里至少要有 ignoreDailyLimit 或 ignoreCheatFlag",
        );
    };
    gates::save(next)?;
    let mut out = snapshot(next);
    out["note"] = json!("已保存，下一次提交生效");
    json_ok(request, out)
}

/// 缺省字段沿用当前值；两个字段都没有时返回 `None`。
fn merge(body: &Value, base: Gates) -> Option<Gates> {
    let daily = body.get("ignoreDailyLimit").and_then(Value::as_bool);
    let cheat = body.get("ignoreCheatFlag").and_then(Value::as_bool);
    if daily.is_none() && cheat.is_none() {
        return None;
    }
    let mut next = base;
    if let Some(v) = daily {
        next.ignore_daily_limit = v;
    }
    if let Some(v) = cheat {
        next.ignore_cheat_flag = v;
    }
    Some(next)
}

/// 网页要看到的值：运行期开关与配置层取「或」。
fn snapshot(g: Gates) -> Value {
    let cfg = &crate::config::global().run;
    json!({
        "ignoreDailyLimit": g.ignore_daily_limit || cfg.ignore_daily_limit,
        "ignoreCheatFlag": g.ignore_cheat_flag || cfg.ignore_cheat_flag,
        "fromConfig": {
            "ignoreDailyLimit": cfg.ignore_daily_limit,
            "ignoreCheatFlag": cfg.ignore_cheat_flag,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_body_keeps_other_switch() {
        let base = Gates {
            ignore_daily_limit: false,
            ignore_cheat_flag: true,
        };
        let got = merge(&json!({"ignoreDailyLimit": true}), base).unwrap();
        assert!(got.ignore_daily_limit);
        assert!(got.ignore_cheat_flag, "没给的字段不能被清掉");
    }

    #[test]
    fn empty_body_is_rejected() {
        assert!(merge(&json!({}), Gates::default()).is_none());
    }
}
