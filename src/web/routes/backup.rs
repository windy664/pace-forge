//! 换机搬家（迁移包）的网页接口：导出与导入。
//!
//! 与命令行 `backup export|import` 共用 [`crate::backup`]：口令校验、
//! Encrypt-then-MAC、导入顺序（先设备号再账号库）都在那一层，这里只做
//! HTTP 进出。包体走 JSON 字符串字段，前端拿到后自己落盘成 `.pfbackup`。
//!
//! 安全口径与控制台其它写接口一致：口令链 + 跨站写拦截；包里是明文密码
//! 加密后的密文，只回给本机控制台，不写日志。

use serde_json::{Value, json};

use crate::backup;
use crate::error::Error;
use crate::web::dto::backup::{BackupExportForm, BackupImportForm};
use crate::web::http::{json_err, json_err_kind, json_ok};

/// 导出：`{passphrase}` → `{bundle}`。
pub(crate) fn handle_backup_export(request: tiny_http::Request, body: &Value) -> Result<(), Error> {
    let form: BackupExportForm = match serde_json::from_value(body.clone()) {
        Ok(f) => f,
        Err(e) => return json_err(request, &format!("请求体不合法: {e}")),
    };
    let Some(pass) = form.passphrase.as_deref().filter(|s| !s.is_empty()) else {
        return json_err(request, "请给迁移包设一个口令");
    };
    match backup::export(pass) {
        Ok(content) => {
            let summary = backup::summary();
            json_ok(
                request,
                json!({
                    "filename": format!("pace-forge-{}.pfbackup", summary.exported_at_ms),
                    "content": content,
                    "summary": {
                        "accounts": summary.accounts,
                        "deviceIds": summary.device_ids,
                        "deviceModels": summary.device_models,
                        "blockers": summary.blockers,
                        "presets": summary.presets,
                        "hasProxy": summary.has_proxy,
                    },
                }),
            )
        }
        Err(e) => json_err_kind(request, &e),
    }
}

/// 导入：`{passphrase, bundle, overwrite?}` → 各类恢复计数。
pub(crate) fn handle_backup_import(request: tiny_http::Request, body: &Value) -> Result<(), Error> {
    let form: BackupImportForm = match serde_json::from_value(body.clone()) {
        Ok(f) => f,
        Err(e) => return json_err(request, &format!("请求体不合法: {e}")),
    };
    let Some(pass) = form.passphrase.as_deref().filter(|s| !s.is_empty()) else {
        return json_err(request, "请输入迁移包口令");
    };
    let Some(content) = form.content.as_deref().filter(|s| !s.is_empty()) else {
        return json_err(request, "请先选择迁移包文件");
    };
    match backup::import(content, pass, form.overwrite.unwrap_or(false)) {
        Ok(r) => json_ok(
            request,
            json!({
                "importedAccounts": r.accounts,
                "restoredDeviceIds": r.device_ids,
                "restoredModels": r.device_models,
                "restoredBlockers": r.blockers,
                "restoredPresets": r.presets,
            }),
        ),
        Err(e) => json_err_kind(request, &e),
    }
}
