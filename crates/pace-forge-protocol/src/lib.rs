// Tests panic on purpose; the workspace lints deny that only in production code.
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "assertions in tests"
    )
)]

//! pace-forge 的协议基础层。
//!
//! 这三个模块都是纯函数与常量，不依赖主 crate 的其余部分，所以单独成
//! crate（#38）：改了它们不用重编终端的 api / web / track 层。
//!
//! - [`error`]  类型化错误（`ErrorKind` 分类 + 中文 `Display`）
//! - [`number`] 数字转换约定（外部数据走检查函数，不用裸 `as`）
//! - [`crypto`] `NetSecKit` 4.2.4 加密（信封、验签、派生、tokenSign）
//! - [`wire`]   提交报文的类型化线格式（速度单位 newtype、点位与报文主体结构）

pub mod crypto;
pub mod error;
pub mod number;
pub mod wire;
