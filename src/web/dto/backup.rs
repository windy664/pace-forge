//! `/api/backup/export`、`/api/backup/import` 的请求体契约。
//!
//! 口令与包体都是字符串；类型不对当没填，由处理器给出中文原因。

use serde::Deserialize;

/// 导出迁移包：只要口令（长度校验在 `backup::export` 里）。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct BackupExportForm {
    /// 包口令。
    #[serde(deserialize_with = "super::opt_string")]
    pub(crate) passphrase: Option<String>,
}

/// 导入迁移包。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct BackupImportForm {
    /// 包口令。
    #[serde(deserialize_with = "super::opt_string")]
    pub(crate) passphrase: Option<String>,
    /// 包体全文（`pace-forge-backup-v1:` 前缀）。老前端叫 `bundle`，一并认。
    #[serde(alias = "bundle", deserialize_with = "super::opt_string")]
    pub(crate) content: Option<String>,
    /// `true` = 覆盖账号库而不是合并。
    #[serde(deserialize_with = "super::opt_bool")]
    pub(crate) overwrite: Option<bool>,
}
