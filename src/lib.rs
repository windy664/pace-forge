// Tests panic on purpose; the workspace lints deny that only in production code.
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        reason = "assertions in tests"
    )
)]
// 提交报文有 45 个字段，json! 宏默认递归上限不够
#![recursion_limit = "512"]

//! 运动世界校园版协议工具。
//!
//! 分层：
//! - [`crypto`]  `NetSecKit` 加密（已对真实服务器验证，来自 `pace-forge-protocol`）
//! - [`api`]     请求组装与业务接口
//! - [`web`]     Web 控制台（登录 / 记录 / 轨迹地图）
//! - [`track`]   轨迹生成与 10 秒分桶
//! - [`number`] 数字转换约定（外部数据走检查函数，不用 `as`）
//! - `cli`       命令行入口（`pace-forge help`，见 `main.rs`）

pub mod api;
pub mod backup;
pub mod presets;
pub mod track;
pub mod web;

/// 桌面窗口模式：Windows 上把控制台装进 WebView2 窗口（`feature = "desktop"`）。
#[cfg(all(windows, feature = "desktop"))]
pub mod desktop;

/// 协议基础层（`crates/pace-forge-protocol`）：类型化错误、数字转换约定与
/// `NetSecKit` 加密。单独成 crate，改它们不必重编 api / web / track。
pub use pace_forge_protocol as protocol;
pub use pace_forge_protocol::{crypto, error, number};

pub use error::ErrorKind as Error;
/// 配置层（`crates/pace-forge-config`）：`config.toml` + `PACE_*` 环境变量
/// 覆盖，启动时一次性加载校验。入口点（`main`）负责 `config::load` +
/// `config::store`，其余代码只读 [`config::global`]。
pub use pace_forge_config as config;

/// 测试专用的一次性隔离目录（只在 `cargo test` 下编译）。
///
/// 见模块注释：测试里绝不允许碰真实 `$HOME/.pace-forge`。
#[cfg(test)]
pub(crate) mod test_support;

/// 协议层版本。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
