//! 网页可改的「硬跑」闸门开关。
//!
//! 两道闸门（每日里程上限、违规名单）默认拦截提交。`config.toml` 的
//! `run.ignore_daily_limit` / `run.ignore_cheat_flag` 与对应的 `PACE_*`
//! 环境变量属于启动期开关，手机上的 APK 既没有终端也够不着配置文件，
//! 所以这里再提供一层运行期开关：网页「更多设置 → 硬跑闸门」写入
//! `<数据目录>/gates.json`，进程内缓存，重启后仍然生效。
//!
//! 判定取「配置层 || 运行期开关」：配置层只增不减，关掉网页开关不会
//! 撤销用户已经写在 `config.toml` 里的显式授权。

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

use crate::error::{Error, ErrorKind};

/// 两道闸门的运行期状态。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gates {
    /// 超过服务端 `dayGoal` 时仍然提交。
    pub ignore_daily_limit: bool,
    /// 账号已在违规名单里时仍然提交。
    pub ignore_cheat_flag: bool,
}

const FILE_NAME: &str = "gates.json";

/// 进程内缓存。首次访问时从数据目录读一次，之后只由 [`save`] 改写。
static CACHE: OnceLock<RwLock<Gates>> = OnceLock::new();

fn cache() -> &'static RwLock<Gates> {
    CACHE.get_or_init(|| RwLock::new(load_from(&crate::api::session::data_dir())))
}

fn read_cell() -> Gates {
    *cache()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 当前生效的运行期开关。
#[must_use]
pub fn current() -> Gates {
    read_cell()
}

/// 每日上限闸门是否放行。
#[must_use]
pub fn ignore_daily_limit() -> bool {
    read_cell().ignore_daily_limit
}

/// 违规名单闸门是否放行。
#[must_use]
pub fn ignore_cheat_flag() -> bool {
    read_cell().ignore_cheat_flag
}

/// 写入数据目录并更新缓存。
///
/// # Errors
///
/// 磁盘不可写时返回 [`ErrorKind::Client`]：开关必须落盘，否则重启后
/// 用户以为已经打开、实际又回到拦截状态。
pub fn save(g: Gates) -> Result<(), Error> {
    save_in(&crate::api::session::data_dir(), g)?;
    *cache()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = g;
    Ok(())
}

/// 同上，数据目录由调用方指定（测试用）。
pub(crate) fn save_in(data_dir: &Path, g: Gates) -> Result<(), Error> {
    let body = serde_json::json!({
        "ignoreDailyLimit": g.ignore_daily_limit,
        "ignoreCheatFlag": g.ignore_cheat_flag,
    });
    crate::api::session::write_file_private(&path_in(data_dir), body.to_string().as_bytes())
        .map_err(|e| ErrorKind::client(format!("写硬跑开关失败: {e}")))
}

/// 读数据目录里的开关；文件缺失或内容坏了都回到全关。
///
/// 读失败不当作错误：开关属于附加设置，坏文件不该让整个进程起不来。
pub(crate) fn load_from(data_dir: &Path) -> Gates {
    let Ok(text) = std::fs::read_to_string(path_in(data_dir)) else {
        return Gates::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Gates::default();
    };
    Gates {
        ignore_daily_limit: flag(&v, "ignoreDailyLimit"),
        ignore_cheat_flag: flag(&v, "ignoreCheatFlag"),
    }
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn roundtrip_in_isolated_dir() {
        let t = TestDir::new("gates");
        let data = t.data();
        assert_eq!(load_from(&data), Gates::default(), "没有文件时全关");

        let g = Gates {
            ignore_daily_limit: true,
            ignore_cheat_flag: false,
        };
        save_in(&data, g).unwrap();
        assert!(path_in(&data).exists(), "开关应写进数据目录");
        assert_eq!(load_from(&data), g);
    }

    #[test]
    fn broken_file_falls_back_to_default() {
        let t = TestDir::new("gates-broken");
        let data = t.data();
        crate::api::session::write_file_private(&path_in(&data), b"{not json").unwrap();
        assert_eq!(load_from(&data), Gates::default());
    }

    #[test]
    fn missing_keys_default_to_false() {
        let t = TestDir::new("gates-partial");
        let data = t.data();
        crate::api::session::write_file_private(&path_in(&data), br#"{"ignoreCheatFlag": true}"#)
            .unwrap();
        let g = load_from(&data);
        assert!(!g.ignore_daily_limit);
        assert!(g.ignore_cheat_flag);
    }
}
