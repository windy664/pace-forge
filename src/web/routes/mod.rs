//! 按业务域拆分的路由处理器；分发仍在 `web::handle`。

mod accounts;
mod backup;
mod extras;
mod gates;
mod login;
mod map_data;
mod meta;
mod presets;
mod recommend;
mod records;
mod schedules;
// `accounts` 的批量跑复用 `run` 里的坐标口径转换，所以这一层要跨模块可见。
pub(crate) mod run;

pub(super) use accounts::*;
pub(super) use backup::*;
pub(super) use extras::*;
pub(super) use gates::*;
pub(super) use login::*;
pub(super) use map_data::*;
pub(super) use meta::*;
pub(super) use presets::*;
pub(super) use recommend::*;
pub(super) use records::*;
pub(super) use run::*;
pub(super) use schedules::*;
