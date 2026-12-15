#![allow(
    clippy::cast_possible_truncation,
    reason = "时间戳截断到 i64 毫秒，值域远小于 2^63"
)]

//! 换机搬家用的加密迁移包（`.pfbackup`）。
//!
//! 解决换电脑 / 重装系统时的两个硬伤：
//!
//! 1. **漏拷设备标识**：设备号存在 `<HOME>/.pace-forge-device-id[-<scope>]`，
//!    新机器上读不到就会现场生成一个新的 ⇒ 服务端判「换了手机」⇒ 直接回
//!    `10121 此账号已在其他设备登录`，账号锁一小时。
//! 2. **账号库解不开**：`accounts.json` 里的密码用本机指纹（machine-id /
//!    主机名 + 用户名）派生的密钥加密，文件拷到新机器上解不出明文。
//!
//! 迁移包的流程就是替你把这两件事办完：导出时把设备号、机型、账号库（密码
//! 解成明文再封进包里）、手绘禁区与出口代理一起打成一个口令加密的文本包；
//! 导入时**先用新机器自己的密钥重新加密密码**，再按「设备号 → 机型 → 账号库
//! → 禁区」的顺序落盘。
//!
//! 加密格式（Encrypt-then-MAC）：
//!
//! - 口令经 100,000 轮 SHA-256（带 16 字节随机盐）派生 16 字节 AES 密钥与
//!   32 字节 HMAC 密钥，两条派生链用不同前缀做域分离；
//! - AES-128-CBC（PKCS#7）+ 16 字节随机 IV 加密 UTF-8 JSON 载荷；
//! - HMAC-SHA256 覆盖 `盐 ‖ IV ‖ 密文`，解密前常量时间验签 ⇒ 错口令与篡改
//!   都在解密前被挡掉，不会解出垃圾再去写盘。
//!
//! 包里是明文密码，口令强度直接决定安全性：包文件和口令分开放（别塞同一个
//! 网盘），导完把包删掉。

use crate::api::accounts::{self, Account, Book, open_password, seal_password};
use crate::api::client;
use crate::api::session::{data_dir_in, home_dir};
use crate::error::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// 迁移包的文件前缀。版本写在前缀里，未来改格式可以并存。
pub const BACKUP_PREFIX: &str = "pace-forge-backup-v1:";

/// KDF 迭代轮数。100,000 轮在普通机器上是几十毫秒量级，够挡住离线爆破的
/// 暴力尝试，又不至于让 CLI 卡住。
const KDF_ROUNDS: u32 = 100_000;

/// 口令最小长度。包里是明文密码，再短就等于没加密。
const MIN_PASSPHRASE_CHARS: usize = 6;

/// 当前载荷格式版本。
const FORMAT_VERSION: u32 = 1;

/// 包里的账号（密码是**明文**，只在内存与密文出现过）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupAccount {
    id: String,
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    uid: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    unid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    school: String,
    #[serde(default)]
    last_login_ms: i64,
    #[serde(default)]
    last_submit_ms: i64,
    #[serde(default = "default_true")]
    enabled: bool,
}

/// 包里带 `enabled` 缺省为真：老包没有这个字段时按启用处理。
fn default_true() -> bool {
    true
}

/// 迁移包载荷。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupPayload {
    format_version: u32,
    exported_at_ms: i64,
    accounts: Vec<BackupAccount>,
    /// 作用域（手机号；空串代表默认设备）→ 32 位十六进制设备号。
    #[serde(default)]
    device_ids: BTreeMap<String, String>,
    /// 作用域 → 机型代号。
    #[serde(default)]
    device_models: BTreeMap<String, String>,
    /// 本地手绘禁区（建筑/水面轮廓）。
    #[serde(default)]
    blockers: Vec<Vec<(f64, f64)>>,
    /// 出口代理，只留 `http://host:port`，不带凭据。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    egress_proxy: String,
    /// 常用路线预设（与网页/命令行共用同一份 presets.json）。
    #[serde(default)]
    presets: Vec<crate::presets::RoutePreset>,
}

/// 导入结果，给 CLI 打印用。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// 恢复的设备号个数。
    pub device_ids: usize,
    /// 恢复的机型个数。
    pub device_models: usize,
    /// 写入或更新的账号个数。
    pub accounts: usize,
    /// 恢复的禁区块数。
    pub blockers: usize,
    /// 恢复的路线预设条数。
    pub presets: usize,
}

// ---------------------------------------------------------------------------
// 加密
// ---------------------------------------------------------------------------

/// 标准 HMAC-SHA256（RFC 2104）。只为这一个用途，不引 `hmac` 依赖。
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let mut h = Sha256::new();
        h.update(key);
        k[..32].copy_from_slice(&h.finalize());
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner);
    let out = outer.finalize();
    let mut tag = [0u8; 32];
    tag.copy_from_slice(&out);
    tag
}

/// 常量时间比较：验签失败也要走完整轮，别让计时差泄露前缀信息。
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 迭代 SHA-256 派生 `(enc_key[16], mac_key[32])`。
///
/// 两条链用不同的域前缀起步，否则同一份中间状态会同时当两把钥匙用。
fn derive_keys(passphrase: &str, salt: &[u8; 16]) -> ([u8; 16], [u8; 32]) {
    let iterated = |domain: &[u8]| -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(domain);
        h.update(salt);
        h.update(passphrase.as_bytes());
        let mut digest = h.finalize();
        for _ in 0..KDF_ROUNDS {
            let mut h = Sha256::new();
            h.update(digest);
            h.update(salt);
            digest = h.finalize();
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    };
    let enc = iterated(b"pace-forge-backup/enc");
    let mac = iterated(b"pace-forge-backup/mac");
    let mut enc_key = [0u8; 16];
    enc_key.copy_from_slice(&enc[..16]);
    (enc_key, mac)
}

/// 把载荷封成一个可复制粘贴的文本包。
fn seal(payload: &BackupPayload, passphrase: &str) -> Result<String, Error> {
    use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
    use base64::Engine;
    use rand::RngExt;
    type Enc = cbc::Encryptor<aes::Aes128>;

    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(ErrorKind::client(format!(
            "口令至少 {MIN_PASSPHRASE_CHARS} 个字符：包里有明文密码"
        )));
    }
    let mut rng = rand::rng();
    let mut salt = [0u8; 16];
    let mut iv = [0u8; 16];
    rng.fill(&mut salt);
    rng.fill(&mut iv);

    let json = serde_json::to_vec(payload)?;
    let (enc_key, mac_key) = derive_keys(passphrase, &salt);
    let ct = Enc::new(&enc_key.into(), &iv.into()).encrypt_padded_vec::<Pkcs7>(&json);

    let mut mac_input = Vec::with_capacity(32 + ct.len());
    mac_input.extend_from_slice(&salt);
    mac_input.extend_from_slice(&iv);
    mac_input.extend_from_slice(&ct);
    let tag = hmac_sha256(&mac_key, &mac_input);

    let mut blob = mac_input;
    blob.extend_from_slice(&tag);
    Ok(format!(
        "{BACKUP_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(blob)
    ))
}

/// 校验并解开文本包。错口令、被改过一个字节、截断都在这里挡住。
fn open(content: &str, passphrase: &str) -> Result<BackupPayload, Error> {
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    use base64::Engine;
    type Dec = cbc::Decryptor<aes::Aes128>;

    let text = content.trim();
    let Some(b64) = text.strip_prefix(BACKUP_PREFIX) else {
        return Err(ErrorKind::client(format!(
            "不是 pace-forge 迁移包：缺少 {BACKUP_PREFIX} 前缀"
        )));
    };
    let blob = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| ErrorKind::client(format!("迁移包不是合法 base64：{e}")))?;
    if blob.len() < 16 + 16 + 32 {
        return Err(ErrorKind::client("迁移包被截断".into()));
    }
    let (salt, rest) = blob.split_at(16);
    let (iv, rest) = rest.split_at(16);
    let (ct, tag) = rest.split_at(rest.len() - 32);

    let mut salt_arr = [0u8; 16];
    salt_arr.copy_from_slice(salt);
    let (enc_key, mac_key) = derive_keys(passphrase, &salt_arr);

    let mut mac_input = Vec::with_capacity(blob.len() - 32);
    mac_input.extend_from_slice(salt);
    mac_input.extend_from_slice(iv);
    mac_input.extend_from_slice(ct);
    let want = hmac_sha256(&mac_key, &mac_input);
    if !ct_eq(&want, tag) {
        return Err(ErrorKind::client(
            "口令不对或迁移包被改动过（HMAC 校验失败）".into(),
        ));
    }

    let mut iv_arr = [0u8; 16];
    iv_arr.copy_from_slice(iv);
    let json = Dec::new(&enc_key.into(), &iv_arr.into())
        .decrypt_padded_vec::<Pkcs7>(ct)
        .map_err(|_| ErrorKind::client("解密失败：密文长度或填充不合法".into()))?;
    let payload: BackupPayload = serde_json::from_slice(&json)
        .map_err(|e| ErrorKind::client(format!("迁移包内的 JSON 解析失败：{e}")))?;
    if payload.format_version > FORMAT_VERSION {
        return Err(ErrorKind::client(format!(
            "迁移包格式版本 {} 高于本程序支持的 {FORMAT_VERSION}，请升级",
            payload.format_version
        )));
    }
    Ok(payload)
}

// ---------------------------------------------------------------------------
// 收集与落盘
// ---------------------------------------------------------------------------

/// 导出：`base` 是 HOME 基目录，`dir` 是数据目录（默认 `<base>/.pace-forge`）。
fn collect(base: &Path, dir: &Path) -> BackupPayload {
    let book = accounts::load_in_dir(dir);
    let mut accounts_out = Vec::with_capacity(book.accounts.len());
    for acc in &book.accounts {
        // 换过机器 / 改过主机名时旧密文解不开：此时密码留空，导入后需要重登，
        // 但不能因此让整份迁移失败（设备号与账号信息照样有用）。
        let password = if acc.password_enc.is_empty() {
            String::new()
        } else {
            open_password(&acc.password_enc).unwrap_or_default()
        };
        accounts_out.push(BackupAccount {
            id: acc.id.clone(),
            username: acc.username.clone(),
            password,
            uid: acc.uid.clone(),
            token: acc.token.clone(),
            unid: acc.unid.clone(),
            name: acc.name.clone(),
            school: acc.school.clone(),
            last_login_ms: acc.last_login_ms,
            last_submit_ms: acc.last_submit_ms,
            enabled: acc.enabled,
        });
    }

    let mut device_ids = BTreeMap::new();
    let mut device_models = BTreeMap::new();
    // 默认设备（旧版本共用那一份）也要带走：只有一个账号的老用户就是它。
    let mut scopes: Vec<String> = vec![String::new()];
    for acc in &book.accounts {
        if !acc.username.is_empty() {
            scopes.push(acc.username.clone());
        }
    }
    scopes.sort();
    scopes.dedup();
    for scope in &scopes {
        let path = client::device_id_path_in(base, scope);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            let id = raw.trim().to_string();
            if id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()) {
                device_ids.insert(scope.clone(), id);
            }
        }
        if !scope.is_empty()
            && let Some(model) = client::device_model_in(base, scope)
        {
            device_models.insert(scope.clone(), model);
        }
    }

    let exported_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);

    BackupPayload {
        format_version: FORMAT_VERSION,
        exported_at_ms,
        accounts: accounts_out,
        device_ids,
        device_models,
        blockers: crate::track::roadnet::load_local_blockers_in(base),
        egress_proxy: sanitize_proxy(&crate::config::global().network.egress_proxy),
        presets: crate::presets::load_in(dir),
    }
}

/// 出口代理只留 `scheme://host[:port]`：`http://user:pass@host:port` 里的
/// 凭据不该跟着迁移包到处跑。
///
/// 不引 `url` crate（它只是 `ureq` 的传递依赖）：这里只要「协议 + 主机端口」，
/// 手写两刀比拉一个新直接依赖划算，也更明确地拒绝畸形值。
fn sanitize_proxy(raw: &str) -> String {
    let t = raw.trim();
    let Some((scheme, rest)) = t.split_once("://") else {
        return String::new();
    };
    // 凭据在最后一个 `@` 之前；路径、查询串一律丢掉。
    let host_port = rest.rsplit('@').next().unwrap_or(rest);
    let host_port = host_port.split('/').next().unwrap_or(host_port).trim();
    if scheme.is_empty() || host_port.is_empty() {
        return String::new();
    }
    format!("{scheme}://{host_port}")
}

/// 导入：先设备号、再机型、再账号库，最后禁区。
///
/// 顺序有讲究：设备号必须最先落盘，后面的重建客户端才会带着**旧设备**去连，
/// 否则导入后又是一个新设备，等于白导。
fn apply(
    base: &Path,
    dir: &Path,
    payload: &BackupPayload,
    overwrite: bool,
) -> Result<ImportReport, Error> {
    let mut report = ImportReport::default();

    for (scope, id) in &payload.device_ids {
        client::write_device_id_in(base, scope, id)?;
        report.device_ids += 1;
    }
    for (scope, model) in &payload.device_models {
        client::save_account_model_in(base, scope, Some(model))?;
        report.device_models += 1;
    }

    let mut book = if overwrite {
        Book::default()
    } else {
        accounts::load_in_dir(dir)
    };
    for ba in &payload.accounts {
        let password_enc = if ba.password.is_empty() {
            String::new()
        } else {
            seal_password(&ba.password)?
        };
        book.upsert(Account {
            id: ba.id.clone(),
            username: ba.username.clone(),
            password_enc,
            uid: ba.uid.clone(),
            token: ba.token.clone(),
            unid: ba.unid.clone(),
            name: ba.name.clone(),
            school: ba.school.clone(),
            last_login_ms: ba.last_login_ms,
            last_submit_ms: ba.last_submit_ms,
            enabled: ba.enabled,
        });
        report.accounts += 1;
    }
    accounts::save_in_dir(dir, &book)?;

    if !payload.blockers.is_empty() {
        crate::track::roadnet::save_local_blockers_in(base, &payload.blockers)?;
        report.blockers = payload.blockers.len();
    }
    if !payload.presets.is_empty() {
        // 按 ID 合并：同 ID 覆盖，新 ID 追加；`--overwrite` 时整份替换。
        let mut list = if overwrite {
            Vec::new()
        } else {
            crate::presets::load_in(dir)
        };
        for p in &payload.presets {
            if let Some(slot) = list.iter_mut().find(|x| x.id == p.id) {
                *slot = p.clone();
            } else if list.len() < crate::presets::MAX_PRESETS {
                list.push(p.clone());
            }
        }
        crate::presets::save_in(dir, &list)?;
        report.presets = payload.presets.len();
    }
    Ok(report)
}

/// 导出前的内容清单：给网页「导出」按钮显示「这次会带走什么」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSummary {
    /// 账号数。
    pub accounts: usize,
    /// 设备号个数。
    pub device_ids: usize,
    /// 机型个数。
    pub device_models: usize,
    /// 手绘禁区块数。
    pub blockers: usize,
    /// 路线预设条数。
    pub presets: usize,
    /// 是否配了出口代理（凭据不带走）。
    pub has_proxy: bool,
    /// 生成文件名用的时间戳（毫秒）。
    pub exported_at_ms: i64,
}

/// 读一遍本机状态，汇总迁移包会带走的内容（不加密、不写盘）。
#[must_use]
pub fn summary() -> ExportSummary {
    let p = collect(&home_dir(), &accounts_data_dir());
    ExportSummary {
        accounts: p.accounts.len(),
        device_ids: p.device_ids.len(),
        device_models: p.device_models.len(),
        blockers: p.blockers.len(),
        presets: p.presets.len(),
        has_proxy: !p.egress_proxy.is_empty(),
        exported_at_ms: p.exported_at_ms,
    }
}

/// 导出迁移包（生产路径）。
///
/// # Errors
///
/// 口令短于 6 位、载荷序列化失败或加密失败时返回 [`Error`]。
pub fn export(passphrase: &str) -> Result<String, Error> {
    let base = home_dir();
    let dir = accounts_data_dir();
    seal(&collect(&base, &dir), passphrase)
}

/// 导入迁移包（生产路径）。
///
/// # Errors
///
/// 前缀/编码不对、口令不对、HMAC 校验失败、包内 JSON 不合法、或落盘失败时
/// 返回 [`Error`]；调用方应当先验证再写盘，失败时不要留下半份状态。
pub fn import(content: &str, passphrase: &str, overwrite: bool) -> Result<ImportReport, Error> {
    let payload = open(content, passphrase)?;
    let base = home_dir();
    let dir = accounts_data_dir();
    apply(&base, &dir, &payload, overwrite)
}

/// 账号库所在目录：设了 `PACE_FORGE_DATA_DIR` 就跟着走，否则 `<HOME>/.pace-forge`。
fn accounts_data_dir() -> std::path::PathBuf {
    crate::api::session::data_dir_override().unwrap_or_else(|| data_dir_in(&home_dir()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    fn payload() -> BackupPayload {
        let mut device_ids = BTreeMap::new();
        device_ids.insert(
            String::new(),
            "0123456789abcdef0123456789abcdef".to_string(),
        );
        device_ids.insert(
            "13800000000".to_string(),
            "fedcba9876543210fedcba9876543210".to_string(),
        );
        let mut device_models = BTreeMap::new();
        device_models.insert("13800000000".to_string(), "PHK110".to_string());
        BackupPayload {
            format_version: FORMAT_VERSION,
            exported_at_ms: 1_766_000_000_000,
            accounts: vec![BackupAccount {
                id: "acc-1".into(),
                username: "13800000000".into(),
                password: "secret-pass".into(),
                uid: "u1".into(),
                token: "t1".into(),
                unid: "n1".into(),
                name: "小明".into(),
                school: "某大学".into(),
                last_login_ms: 1,
                last_submit_ms: 2,
                enabled: true,
            }],
            device_ids,
            device_models,
            blockers: vec![vec![
                (47.38, 103.95),
                (47.3801, 103.95),
                (47.3801, 103.9501),
            ]],
            egress_proxy: "http://127.0.0.1:7890".into(),
            presets: vec![
                serde_json::from_value(serde_json::json!({
                    "id": "p1", "name": "东区操场 2km", "mode": "stadium", "lane": 3,
                    "distance": 2.0, "paceMin": 5.5, "paceMax": 6.6,
                }))
                .expect("样例预设"),
            ],
        }
    }

    /// 封包 → 解包：字段一个不少，密码还是明文（导入时才重新加密）。
    #[test]
    fn seal_and_open_roundtrip() {
        let p = payload();
        let text = seal(&p, "correct horse").unwrap();
        assert!(text.starts_with(BACKUP_PREFIX));
        let back = open(&text, "correct horse").unwrap();
        assert_eq!(back.accounts.len(), 1);
        assert_eq!(back.accounts[0].password, "secret-pass");
        assert_eq!(back.device_ids.len(), 2);
        assert_eq!(back.blockers.len(), 1);
        assert_eq!(back.egress_proxy, "http://127.0.0.1:7890");
    }

    /// 错口令与篡改都必须在校验阶段被拒，不能解出半截数据。
    #[test]
    fn wrong_passphrase_and_tamper_are_rejected() {
        let text = seal(&payload(), "correct horse").unwrap();
        assert!(open(&text, "wrong horse").is_err());

        let mut body = text.trim_start_matches(BACKUP_PREFIX).to_string();
        // 翻转 base64 中间一个字符，密文与 HMAC 同时变，验签必须失败。
        let mid = body.len() / 2;
        let ch = body.as_bytes()[mid];
        let flipped = if ch == b'A' { "B" } else { "A" };
        body.replace_range(mid..=mid, flipped);
        let tampered = format!("{BACKUP_PREFIX}{body}");
        assert!(open(&tampered, "correct horse").is_err());
    }

    /// 短口令直接拒绝封包：包里是明文密码，六个字符是底线。
    #[test]
    fn short_passphrase_is_rejected() {
        assert!(seal(&payload(), "12345").is_err());
        assert!(seal(&payload(), "123456").is_ok());
    }

    /// 缺前缀 / 截断的输入要说清是什么问题，而不是崩或解出垃圾。
    #[test]
    fn malformed_input_errors_are_explicit() {
        let e = open("hello", "correct horse").unwrap_err();
        assert!(e.to_string().contains("前缀"), "{e}");
        let e = open(&format!("{BACKUP_PREFIX}AAAA"), "correct horse").unwrap_err();
        assert!(e.to_string().contains("截断"), "{e}");
    }

    /// 导出 → 导入：设备号、机型、账号（密码用新机器密钥重封）与禁区都到位。
    #[test]
    fn export_then_import_restores_device_id_and_accounts() {
        let src = TestDir::new("backup-src");
        let dst = TestDir::new("backup-dst");

        // 源机器：一个账号 + 一个设备号 + 一个机型
        let mut book = Book::default();
        book.upsert(Account {
            id: "acc-1".into(),
            username: "13800000000".into(),
            password_enc: seal_password("secret-pass").unwrap(),
            ..Default::default()
        });
        accounts::save_in(src.home(), &book).unwrap();
        client::write_device_id_in(
            src.home(),
            "13800000000",
            "0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        client::save_account_model_in(src.home(), "13800000000", Some("PHK110")).unwrap();

        let dir_src = crate::api::session::data_dir_in(src.home());
        let text = seal(&collect(src.home(), &dir_src), "correct horse").unwrap();

        // 目标机器：换台机器导进去
        let payload = open(&text, "correct horse").unwrap();
        let dir_dst = crate::api::session::data_dir_in(dst.home());
        let report = apply(dst.home(), &dir_dst, &payload, false).unwrap();
        assert_eq!(report.accounts, 1);
        assert_eq!(report.device_ids, 1);

        let restored = accounts::load_in(dst.home());
        let acc = restored.by_username("13800000000").unwrap();
        assert_eq!(open_password(&acc.password_enc).unwrap(), "secret-pass");

        let id_path = client::device_id_path_in(dst.home(), "13800000000");
        let id = std::fs::read_to_string(&id_path).unwrap();
        assert_eq!(id.trim(), "0123456789abcdef0123456789abcdef");
        assert_eq!(
            client::device_model_in(dst.home(), "13800000000").as_deref(),
            Some("PHK110")
        );
    }

    /// 代理凭据不进迁移包：只留 `scheme://host:port`。
    #[test]
    fn proxy_credentials_are_stripped() {
        assert_eq!(
            sanitize_proxy("http://u:p@1.2.3.4:7890"),
            "http://1.2.3.4:7890"
        );
        assert_eq!(sanitize_proxy("socks5://127.0.0.1"), "socks5://127.0.0.1");
        assert_eq!(sanitize_proxy("  "), "");
    }
}
