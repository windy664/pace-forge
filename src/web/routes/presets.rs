#![allow(
    clippy::needless_pass_by_value,
    reason = "参数按值收是路由处理器统一约定"
)]

//! 常用路线预设的网页接口：`GET/POST /api/presets`、`DELETE /api/presets/{id}`。
//!
//! 结构与存盘在 [`crate::presets`]，与命令行 `preset` 共用同一份
//! `presets.json`；这里只做参数校验与增删改查。

use crate::api::session;
use crate::error::{Error, ErrorKind};
use crate::presets::{self, MAX_PRESETS, RoutePreset};
use crate::web::http::{json_err, json_err_kind, json_ok};
use serde_json::{Value, json};

/// 全部预设：`GET /api/presets`，最近更新的排前面。
pub(crate) fn handle_presets_get(request: tiny_http::Request) -> Result<(), Error> {
    let mut items = presets::load();
    items.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
    json_ok(request, json!({ "count": items.len(), "items": items }))
}

/// 新建或更新：`POST /api/presets`。带已知 ID 是更新，否则追加。
pub(crate) fn handle_presets_save(request: tiny_http::Request, body: &Value) -> Result<(), Error> {
    let mut preset: RoutePreset = match serde_json::from_value(body.clone()) {
        Ok(p) => p,
        Err(e) => return json_err(request, &format!("预设参数格式错误: {e}")),
    };
    if let Err(e) = presets::validate(&mut preset) {
        return json_err_kind(request, &e);
    }
    let count = match presets::update_in(&session::data_dir(), |list| {
        if let Some(slot) = list.iter_mut().find(|x| x.id == preset.id) {
            *slot = preset.clone();
        } else {
            if list.len() >= MAX_PRESETS {
                return Err(ErrorKind::client(format!(
                    "最多保存 {MAX_PRESETS} 条路线预设，请先删除旧预设"
                )));
            }
            list.push(preset.clone());
        }
        Ok(list.len())
    }) {
        Ok(count) => count,
        Err(e) => return json_err_kind(request, &e),
    };
    json_ok(request, json!({ "preset": preset, "count": count }))
}

/// 删除一条：`DELETE /api/presets/{id}`。
pub(crate) fn handle_presets_delete(request: tiny_http::Request, id: &str) -> Result<(), Error> {
    let (removed, count) = match presets::update_in(&session::data_dir(), |list| {
        let before = list.len();
        list.retain(|x| x.id != id);
        Ok((list.len() != before, list.len()))
    }) {
        Ok(result) => result,
        Err(e) => return json_err_kind(request, &e),
    };
    json_ok(request, json!({ "removed": removed, "count": count }))
}
