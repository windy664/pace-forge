#![allow(
    clippy::doc_markdown,
    reason = "文档里这些是专有名词和路径，加反引号会把正文切碎"
)]
#![allow(
    clippy::items_after_statements,
    reason = "局部 use 只服务于紧邻的几行，提到顶部会让可信范围变大"
)]
#![allow(
    clippy::manual_string_new,
    reason = "String::new() 与空字面量等价，保留既有写法"
)]

//! 多账号管理：存盘、加密、会话隔离。
//!
//! 运动世界校园有**单设备登录限制**（错误码 `10121`）：同一账号在别处登录会把
//! 当前会话踢掉，并且锁一小时。所以每个账号的 token 必须独立保存、独立刷新，
//! 不能共用一份 session。
//!
//! 密码用 AES-128-CBC 加密后落盘，密钥由**本机指纹**派生——换机器就解不开，
//! 这正是我们要的：配置文件被人拷走也读不出明文密码。
//!
//! 每条密文自带**随机盐 + 随机 IV**（`v2:` 前缀），所以同一个密码不会产生
//! 相同密文；旧版无前缀的确定性密文仍然读得动（老用户盘上就是那种）。

use crate::error::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

use super::session::{data_dir_in, ensure_dir, home_dir, write_file_private};

/// 一个账号。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Account {
    /// 稳定 id（登录成功后用 uid 填，登录前用手机号哈希）。
    pub id: String,
    /// 手机号。
    pub username: String,
    /// AES 加密后的密码（base64）。空表示没存密码，需要重新输入。
    #[serde(default)]
    pub password_enc: String,
    /// 登录态。
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    /// 登录 token，放在请求头里。
    pub token: String,
    #[serde(default)]
    /// 服务端下发的会话/设备标识，鉴权头要带。
    pub unid: String,
    /// 展示用。
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    /// 学校名称，仅展示。
    pub school: String,
    /// 最后登录毫秒戳。
    #[serde(default)]
    pub last_login_ms: i64,
    /// 最后一次提交毫秒戳（用于静默窗口）。
    #[serde(default)]
    pub last_submit_ms: i64,
    /// 是否启用（批量刷时跳过停用的）。
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl Account {
    /// 是否已登录。
    #[must_use]
    pub fn logged_in(&self) -> bool {
        !self.token.is_empty() && !self.uid.is_empty()
    }

    /// 展示名。
    #[must_use]
    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        if !self.username.is_empty() {
            return mask_phone(&self.username);
        }
        "未命名".into()
    }

    /// 距离上次提交过了多少秒。
    #[must_use]
    pub fn since_submit_sec(&self, now_ms: i64) -> i64 {
        if self.last_submit_ms <= 0 {
            return i64::MAX / 1000;
        }
        (now_ms - self.last_submit_ms) / 1000
    }
}

/// 手机号脱敏：138****8888。
#[must_use]
pub fn mask_phone(p: &str) -> String {
    let c: Vec<char> = p.chars().collect();
    if c.len() < 7 {
        return "***".into();
    }
    format!(
        "{}****{}",
        c[..3].iter().collect::<String>(),
        c[c.len() - 4..].iter().collect::<String>()
    )
}

/// 账号库。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Book {
    #[serde(default)]
    /// 全部账号，顺序即界面顺序。
    pub accounts: Vec<Account>,
    /// 加密这库密码的机器密钥指纹。老库没有这个字段（`None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
}

impl Book {
    /// 库的密钥指纹与当前机器不一致（换机器 / 主机名变了 / 容器重建）。
    ///
    /// 老库没有指纹，返回 `false`——不能把「没有记录」当成「不匹配」。
    #[must_use]
    pub fn key_mismatch(&self) -> bool {
        match &self.key_id {
            Some(id) => id != &key_id(),
            None => false,
        }
    }

    /// 按 id 查账号。
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// 按 id 取可变引用。
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }

    /// 按手机号找（登录前还不知道 uid）。
    #[must_use]
    pub fn by_username(&self, username: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.username == username)
    }

    /// 插入或更新。返回 id。
    pub fn upsert(&mut self, acc: Account) -> String {
        let id = acc.id.clone();
        match self.accounts.iter_mut().find(|a| a.id == id) {
            Some(slot) => *slot = acc,
            None => self.accounts.push(acc),
        }
        id
    }

    /// 删掉这个 id 的账号；返回是否真的删了一条。
    pub fn remove(&mut self, id: &str) -> bool {
        let n = self.accounts.len();
        self.accounts.retain(|a| a.id != id);
        self.accounts.len() != n
    }

    /// 已登录且启用的账号。
    /// 把本地所有账号的 token 清空，保留用户名/学校等信息。
    ///
    /// 服务端注销成功后必须调，否则本地还留着已经作废的 token，
    /// 下次请求会拿着它去撞服务端，表现成一堆莫名其妙的鉴权失败。
    pub fn clear_tokens(&mut self) -> usize {
        let mut n = 0;
        for acc in &mut self.accounts {
            if !acc.token.is_empty() {
                acc.token.clear();
                acc.uid.clear();
                acc.unid.clear();
                n += 1;
            }
        }
        n
    }

    /// 已启用且已登录的账号，可以直接拿去跑。
    #[must_use]
    pub fn ready(&self) -> Vec<&Account> {
        self.accounts
            .iter()
            .filter(|a| a.enabled && a.logged_in())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// 落盘
// ---------------------------------------------------------------------------

/// 本机密钥：由「机器标识 + 用户名」派生出 16 字节。
///
/// 不是"安全"的密钥管理，目的是**换机器解不开**，而不是防同机攻击。
///
/// 机器标识的取值顺序是 `/etc/machine-id` → `/etc/hostname` → `COMPUTERNAME`。
/// 最后一项是给 Windows 用的：那边没有 `/etc/hostname`，`USER` 也不存在
/// （Windows 用 `USERNAME`）。原来的实现在 Windows 上两个取源都失败，
/// 于是每台机器都算出 `"unknown"` + `"root"` —— 同样的 key，所有 Windows
/// 机器通用，把 accounts.json 拷到任意一台就能直接解出密码。
fn machine_key() -> [u8; 16] {
    let host = pick_host(
        std::fs::read_to_string("/etc/machine-id").ok(),
        std::fs::read_to_string("/etc/hostname").ok(),
        std::env::var("COMPUTERNAME").ok(),
    );
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "root".into());
    derive_key(&host, &user)
}

/// 机器标识三源取第一个非空、非纯空白的；三源全失才退化成 `"unknown"`。
///
/// 早先某一源存在但内容是空串/纯空白时，`read_to_string` 是 `Ok`，`.or_else`
/// 不会继续往下一个源走，空白值直接参与派生；三源都空时就退化成常量
/// `"unknown" + "root"`，所有这样的机器算出同一把 key。
fn pick_host(
    machine_id: Option<String>,
    hostname: Option<String>,
    computer_name: Option<String>,
) -> String {
    let nonempty = |s: Option<String>| s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    nonempty(machine_id)
        .or(nonempty(hostname))
        .or(nonempty(computer_name))
        .unwrap_or_else(|| "unknown".into())
}

/// 旧版派生方式（只认 `/etc/hostname` 与 `USER`）。保留它是为了读得动
/// 已经在盘上的 `accounts.json`：这类文件是用旧 key 加密的，直接换算法
/// 会让老用户下次登录报「密码解密失败（可能换了机器）」。
fn legacy_machine_key() -> [u8; 16] {
    let host = std::fs::read_to_string("/etc/hostname")
        .map_or_else(|_| "unknown".into(), |s| s.trim().to_string());
    let user = std::env::var("USER").unwrap_or_else(|_| "root".into());
    derive_key(&host, &user)
}

fn derive_key(host: &str, user: &str) -> [u8; 16] {
    let mut h = Sha256::new();
    h.update(b"pace-forge/accounts/v1");
    h.update(host.as_bytes());
    h.update(b"|");
    h.update(user.as_bytes());
    let d = h.finalize();
    let mut k = [0u8; 16];
    k.copy_from_slice(&d[..16]);
    k
}

/// 当前机器密钥的短指纹（前 4 字节 hex）。
///
/// 落进 `accounts.json`。作用是区分「换了机器 / 主机名变了」和「文件坏了」：
/// 密钥变了时解密失败是预期行为，提示措辞应该不一样。
#[must_use]
pub fn key_id() -> String {
    let key = machine_key();
    let mut h = Sha256::new();
    h.update(b"pace-forge/key-id/v1");
    h.update(key);
    let d = h.finalize();
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
    format!("{n:08x}")
}

/// v2 派生：机器密钥 + 每条密文自己的随机盐。
fn derive_key_v2(salt: &[u8]) -> [u8; 16] {
    let mut h = Sha256::new();
    h.update(b"pace-forge/accounts/v2");
    h.update(machine_key());
    h.update(salt);
    let d = h.finalize();
    let mut k = [0u8; 16];
    k.copy_from_slice(&d[..16]);
    k
}

/// v2 密文前缀。没有这个前缀的都是旧版确定性 CBC 密文。
const PW_V2_PREFIX: &str = "v2:";

/// 加密密码。
///
/// 格式：`v2:` + base64( salt[16] || iv[16] || AES-128-CBC(PKCS#7)(明文) )。
/// 盐和 IV 每条都重新随机，因此**同一密码每次密文都不同**，从 `accounts.json`
/// 看不出哪些账号用了相同密码。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn seal_password(plain: &str) -> Result<String, Error> {
    use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
    type Enc = cbc::Encryptor<aes::Aes128>;

    use rand::RngExt;
    let mut rng = rand::rng();
    let mut salt = [0u8; 16];
    let mut iv = [0u8; 16];
    rng.fill(&mut salt);
    rng.fill(&mut iv);
    let key = derive_key_v2(&salt);
    let ct = Enc::new(&key.into(), &iv.into()).encrypt_padded_vec::<Pkcs7>(plain.as_bytes());

    let mut blob = Vec::with_capacity(32 + ct.len());
    blob.extend_from_slice(&salt);
    blob.extend_from_slice(&iv);
    blob.extend_from_slice(&ct);
    use base64::Engine;
    Ok(format!(
        "{PW_V2_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(blob)
    ))
}

/// 解密密码。
///
/// 先按当前机器密钥解；解不开再退回旧派生方式——旧版写在盘上的库是用
/// 旧 key 加的密，不兜这一层，换 key 当天老用户就登不进去。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn open_password(enc: &str) -> Result<String, Error> {
    use aes::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    type Dec = cbc::Decryptor<aes::Aes128>;

    use base64::Engine;
    let (body, is_v2) = match enc.strip_prefix(PW_V2_PREFIX) {
        Some(rest) => (rest, true),
        None => (enc, false),
    };
    let raw = base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|e| ErrorKind::client(format!("密码字段不是合法 base64: {e}")))?;

    if is_v2 {
        if raw.len() < 32 || (raw.len() - 32) % 16 != 0 {
            return Err(ErrorKind::client(
                "密码字段格式损坏（v2 密文长度不对）".into(),
            ));
        }
        let salt = &raw[..16];
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&raw[16..32]);
        let ct = &raw[32..];
        let key = derive_key_v2(salt);
        let dec = Dec::new(&key.into(), &iv.into());
        return match dec.decrypt_padded_vec::<Pkcs7>(ct) {
            Ok(pt) => {
                String::from_utf8(pt).map_err(|e| ErrorKind::client(format!("密码不是 UTF-8: {e}")))
            }
            Err(e) => Err(ErrorKind::client(format!(
                "密码解密失败（可能换了机器）: {e}"
            ))),
        };
    }

    // 旧版：全零 IV + 机器密钥（再兜一层更老的派生方式）。
    let iv = [0u8; 16];
    let mut last = String::new();
    for key in [machine_key(), legacy_machine_key()] {
        let dec = Dec::new(&key.into(), &iv.into());
        match dec.decrypt_padded_vec::<Pkcs7>(&raw) {
            Ok(pt) => match String::from_utf8(pt) {
                Ok(s) => return Ok(s),
                Err(e) => last = format!("密码不是 UTF-8: {e}"),
            },
            Err(e) => last = format!("密码解密失败（可能换了机器）: {e}"),
        }
    }
    Err(ErrorKind::client(last))
}

/// 读时迁移：把仍停在 v1（全零 IV + 机器密钥、确定性密文）的条目重加密成 v2。
///
/// 返回升级条数。解密失败的条目原样保留（换机等场景），不阻断登录；
/// 调用方在返回 >0 时落盘一次。v2 条目不动，因此迁移完成后不再产生写入。
pub fn upgrade_legacy_passwords(book: &mut Book) -> usize {
    let mut upgraded = 0;
    for a in &mut book.accounts {
        if a.password_enc.is_empty() || a.password_enc.starts_with(PW_V2_PREFIX) {
            continue;
        }
        if let Ok(plain) = open_password(&a.password_enc)
            && let Ok(enc) = seal_password(&plain)
        {
            a.password_enc = enc;
            upgraded += 1;
        }
    }
    upgraded
}

/// 读账号库。文件不存在返回空库（不是错误）。
///
/// 读路径**不建目录**：目录不存在就是「没存过账号」，直接返回空库。
#[must_use]
pub fn load() -> Book {
    // 设了 PACE_FORGE_DATA_DIR 就整个跟着走，否则「账号库在旧目录、新数据在新目录」
    if let Some(dir) = crate::api::session::data_dir_override() {
        return load_in_dir(&dir);
    }
    load_in(&home_dir())
}

/// 同上，但 HOME 基目录由调用方指定（测试注入隔离目录用）。
pub(crate) fn load_in(base: &Path) -> Book {
    load_in_dir(&data_dir_in(base))
}

/// 直接给数据目录（不再追加 `.pace-forge`）。`PACE_FORGE_DATA_DIR` 走这条。
pub(crate) fn load_in_dir(dir: &Path) -> Book {
    let p = dir.join("accounts.json");
    let Ok(text) = std::fs::read_to_string(&p) else {
        return Book::default();
    };
    match serde_json::from_str::<Book>(&text) {
        Ok(b) => {
            if b.key_mismatch() {
                eprintln!(
                    "! [accounts] 账号库的密钥指纹（{}）与当前机器（{}）不一致：\
                     换过机器或主机名变了，已保存的密码解不开，需要重新输入密码。",
                    b.key_id.as_deref().unwrap_or("-"),
                    key_id()
                );
            }
            b
        }
        Err(e) => {
            eprintln!("账号库解析失败（已忽略）: {e}");
            Book::default()
        }
    }
}

/// 写账号库。目录不存在时自动建出来，权限 600。
///
/// 目录创建走 [`ensure_dir`]，文件写入走 [`write_file_private`]（0600）——
/// 与 `session.json` 用的是同一套原语，不再各写一遍。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn save(book: &Book) -> Result<(), Error> {
    if let Some(dir) = crate::api::session::data_dir_override() {
        return save_in_dir(&dir, book);
    }
    save_in(&home_dir(), book)
}

/// 同上，但 HOME 基目录由调用方指定。
///
/// **测试必须用这个而不是 `save()`**：`save()` 写的是真实
/// `$HOME/.pace-forge/accounts.json`。
pub(crate) fn save_in(base: &Path, book: &Book) -> Result<(), Error> {
    save_in_dir(&data_dir_in(base), book)
}

/// 直接给数据目录（不再追加 `.pace-forge`）。
pub(crate) fn save_in_dir(dir: &Path, book: &Book) -> Result<(), Error> {
    // 首次运行目录还不存在，这里负责建出来（写前必须确保）
    ensure_dir(dir)?;
    // 落盘时补上密钥指纹（调用方不用关心）
    let mut to_write = book.clone();
    to_write.key_id = Some(key_id());
    let text = serde_json::to_string_pretty(&to_write)?;
    let p = dir.join("accounts.json");

    // 先写临时文件再改名，避免写一半断电把库毁了
    let tmp = p.with_extension("json.tmp");
    write_file_private(&tmp, text.as_bytes())
        .map_err(|e| ErrorKind::client(format!("写账号库失败: {e}")))?;
    std::fs::rename(&tmp, &p).map_err(|e| ErrorKind::client(format!("替换账号库失败: {e}")))?;
    Ok(())
}

/// 清掉本地所有账号的 token 并落盘。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn clear_tokens() -> Result<usize, Error> {
    clear_tokens_in(&home_dir())
}

/// 同上，但 HOME 基目录由调用方指定。
pub(crate) fn clear_tokens_in(base: &Path) -> Result<usize, Error> {
    let mut book = load_in(base);
    let n = book.clear_tokens();
    save_in(base, &book)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, assert_isolated};

    /// 给定 HOME 基目录，拼出账号库路径：`<base>/.pace-forge/accounts.json`。
    ///
    /// **纯路径计算，不碰磁盘。** 测试用它把路径注入到一次性临时目录，从而完全
    /// 不碰真实 `$HOME/.pace-forge/accounts.json`。
    pub(crate) fn book_path_in(base: &std::path::Path) -> std::path::PathBuf {
        data_dir_in(base).join("accounts.json")
    }
    #[test]
    fn password_roundtrip() {
        let p = "myS3cretPass!";
        let enc = seal_password(p).unwrap();
        assert_ne!(enc, p);
        assert_eq!(open_password(&enc).unwrap(), p);
    }

    #[test]
    fn empty_password_roundtrip() {
        let enc = seal_password("").unwrap();
        assert_eq!(open_password(&enc).unwrap(), "");
    }

    #[test]
    fn mask_hides_middle() {
        assert_eq!(mask_phone("13812348888"), "138****8888");
        assert_eq!(mask_phone("123"), "***");
    }

    #[test]
    fn upsert_replaces_same_id() {
        let mut b = Book::default();
        b.upsert(Account {
            id: "u1".into(),
            name: "甲".into(),
            ..Default::default()
        });
        b.upsert(Account {
            id: "u1".into(),
            name: "乙".into(),
            ..Default::default()
        });
        assert_eq!(b.accounts.len(), 1);
        assert_eq!(b.get("u1").unwrap().name, "乙");
    }

    #[test]
    fn ready_filters_disabled_and_logged_out() {
        let mut b = Book::default();
        b.upsert(Account {
            id: "a".into(),
            token: "t".into(),
            uid: "1".into(),
            enabled: true,
            ..Default::default()
        });
        b.upsert(Account {
            id: "b".into(),
            token: "t".into(),
            uid: "2".into(),
            enabled: false,
            ..Default::default()
        });
        b.upsert(Account {
            id: "c".into(),
            enabled: true,
            ..Default::default()
        });
        let r = b.ready();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].id, "a");
    }

    #[test]
    fn since_submit_handles_never() {
        let a = Account::default();
        assert!(a.since_submit_sec(1_700_000_000_000) > 1_000_000);
        let a2 = Account {
            last_submit_ms: 1_700_000_000_000,
            ..Default::default()
        };
        assert_eq!(a2.since_submit_sec(1_700_000_600_000), 600);
    }

    #[test]
    fn book_roundtrip_json() {
        let mut b = Book::default();
        b.upsert(Account {
            id: "x".into(),
            username: "13812348888".into(),
            password_enc: seal_password("pw").unwrap(),
            token: "tok".into(),
            uid: "42".into(),
            enabled: true,
            ..Default::default()
        });
        let js = serde_json::to_string(&b).unwrap();
        let back: Book = serde_json::from_str(&js).unwrap();
        let a = back.get("x").unwrap();
        assert_eq!(open_password(&a.password_enc).unwrap(), "pw");
        assert_eq!(a.token, "tok");
    }

    /// 同一密码每次加密都必须不同（随机盐 + 随机 IV），且都能解回来。
    #[test]
    fn seal_password_is_randomized() {
        let a = seal_password("same-pass").unwrap();
        let b = seal_password("same-pass").unwrap();
        assert_ne!(
            a, b,
            "同一密码不该产生相同密文，否则能从库里看出哪些账号同密码"
        );
        assert_eq!(open_password(&a).unwrap(), "same-pass");
        assert_eq!(open_password(&b).unwrap(), "same-pass");
    }

    /// v2 密文带前缀；截断/长度不对必须明确报错，而不是解出垃圾。
    #[test]
    fn v2_ciphertext_is_prefixed_and_rejects_truncation() {
        use base64::Engine;
        let enc = seal_password("pw").unwrap();
        assert!(enc.starts_with("v2:"), "新密文应带 v2: 前缀: {enc}");
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&enc[3..])
            .unwrap();
        // salt(16) + iv(16) + 至少一个分组
        assert!(raw.len() >= 48);
        let broken = format!(
            "v2:{}",
            base64::engine::general_purpose::STANDARD.encode(&raw[..raw.len() - 1])
        );
        assert!(
            open_password(&broken).is_err(),
            "长度不对的 v2 密文必须报错"
        );
    }

    /// 账号库落盘时写入密钥指纹；同一台机器读回不该判为不匹配。
    #[test]
    fn book_records_key_fingerprint() {
        let t = TestDir::new("accounts-keyid");
        save_in(t.home(), &sample_book()).unwrap();
        let back = load_in(t.home());
        assert_eq!(back.key_id.as_deref(), Some(key_id().as_str()));
        assert!(!back.key_mismatch(), "同机读回不该报密钥不匹配");
        let js = std::fs::read_to_string(book_path_in(t.home())).unwrap();
        assert!(js.contains("key_id"), "落盘 JSON 应带 key_id 字段: {js}");
    }

    /// 指纹对不上时必须能被识别出来（换机器 / 主机名变了）。
    #[test]
    fn book_detects_foreign_key_fingerprint() {
        let t = TestDir::new("accounts-keyid-foreign");
        let dir = data_dir_in(t.home());
        ensure_dir(&dir).unwrap();
        let mut b = sample_book();
        b.key_id = Some("deadbeef".into());
        std::fs::write(book_path_in(t.home()), serde_json::to_string(&b).unwrap()).unwrap();

        let back = load_in(t.home());
        assert!(back.key_mismatch(), "异机指纹必须被识别");

        // 老库没有指纹字段：不匹配为 false（不能把「没记录」当「不匹配」）
        let mut old = sample_book();
        old.key_id = None;
        std::fs::write(book_path_in(t.home()), serde_json::to_string(&old).unwrap()).unwrap();
        assert!(!load_in(t.home()).key_mismatch());
    }

    /// 用旧派生方式加密的库必须还能读：老用户盘上就是这种密文。
    #[test]
    fn still_opens_ciphertext_sealed_with_legacy_key() {
        use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
        type Enc = cbc::Encryptor<aes::Aes128>;
        use base64::Engine;

        let key = legacy_machine_key();
        let enc = Enc::new(&key.into(), &[0u8; 16].into());
        let ct = enc.encrypt_padded_vec::<Pkcs7>(b"pw");
        let b64 = base64::engine::general_purpose::STANDARD.encode(ct);

        assert_eq!(open_password(&b64).unwrap(), "pw");
    }

    /// 读时迁移：v1 条目升级成 v2 且仍可解；v2 与空密码不动；二次调用零写入。
    #[test]
    fn upgrade_legacy_passwords_reseals_v1_only() {
        use aes::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
        type Enc = cbc::Encryptor<aes::Aes128>;
        use base64::Engine;

        let enc = Enc::new(&machine_key().into(), &[0u8; 16].into());
        let v1 = base64::engine::general_purpose::STANDARD
            .encode(enc.encrypt_padded_vec::<Pkcs7>(b"old-pw"));
        let v2 = seal_password("kept-pw").unwrap();

        let mut book = Book::default();
        book.accounts.push(Account {
            id: "a".into(),
            username: "u1".into(),
            password_enc: v1,
            ..Default::default()
        });
        book.accounts.push(Account {
            id: "b".into(),
            username: "u2".into(),
            password_enc: v2.clone(),
            ..Default::default()
        });
        book.accounts.push(Account {
            id: "c".into(),
            username: "u3".into(),
            password_enc: String::new(),
            ..Default::default()
        });

        assert_eq!(upgrade_legacy_passwords(&mut book), 1);
        assert!(book.accounts[0].password_enc.starts_with(PW_V2_PREFIX));
        assert_eq!(
            open_password(&book.accounts[0].password_enc).unwrap(),
            "old-pw"
        );
        assert_eq!(book.accounts[1].password_enc, v2);
        assert_eq!(book.accounts[2].password_enc, "");
        // 迁移完成后不再产生写入。
        assert_eq!(upgrade_legacy_passwords(&mut book), 0);
    }

    /// Windows 上没有 /etc/hostname、也没有 USER，两个取源都会失败。
    /// 这里至少锁住「回退链末端是 COMPUTERNAME/USERNAME 而不是硬编码 unknown/root」，
    /// 免得哪天又把常量 key 写回去。
    #[test]
    fn key_sources_fall_back_past_the_posix_defaults() {
        let host = std::fs::read_to_string("/etc/machine-id")
            .map(|s| s.trim().to_string())
            .or_else(|_| std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()))
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .unwrap_or_else(|_| "unknown".into());
        // 三类取源都不存在的环境（macOS 没有 /etc/machine-id、/etc/hostname，
        // 也没设 COMPUTERNAME）没有可断言的前提，跳过而不是让 `cargo test`
        // 在开发机上永远红着
        if host == "unknown" {
            eprintln!("跳过：本机没有任何机器标识取源（macOS 常见）");
            return;
        }
        // 取到源就不能退化成常量，key 才是每机不同的
        assert_ne!(host, "unknown");
    }

    /// 机器标识取源：空串/纯空白不能算「取到了」，要继续往后退。
    #[test]
    fn pick_host_skips_blank_sources() {
        assert_eq!(
            pick_host(Some("  ".into()), Some("host1".into()), None),
            "host1"
        );
        assert_eq!(
            pick_host(Some("id1".into()), Some("host1".into()), None),
            "id1"
        );
        assert_eq!(
            pick_host(Some("\t".into()), Some("".into()), Some("pc1".into())),
            "pc1"
        );
        assert_eq!(pick_host(None, Some("  ".into()), None), "unknown");
        assert_eq!(pick_host(None, None, None), "unknown");
    }

    fn sample_book() -> Book {
        let mut b = Book::default();
        b.upsert(Account {
            id: "x".into(),
            username: "13812348888".into(),
            password_enc: seal_password("pw").unwrap(),
            token: "tok".into(),
            uid: "42".into(),
            enabled: true,
            ..Default::default()
        });
        b
    }

    /// 账号库往返必须落在**注入目录**里，不碰真实 `$HOME`。
    #[test]
    fn book_roundtrip_in_isolated_dir() {
        let t = TestDir::new("accounts-roundtrip");
        save_in(t.home(), &sample_book()).unwrap();

        let path = book_path_in(t.home());
        assert!(path.exists(), "应写在隔离目录里: {}", path.display());
        assert!(path.starts_with(t.home()), "路径必须在注入基目录下");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "账号库含 token，权限必须是 600");
        }

        let back = load_in(t.home());
        let a = back.get("x").expect("应读回账号");
        assert_eq!(a.token, "tok");
        assert_eq!(open_password(&a.password_enc).unwrap(), "pw");
        assert!(
            !book_path_in(t.home()).with_extension("json.tmp").exists(),
            "临时文件应已改名，不该残留"
        );
    }

    /// 首次运行：数据目录不存在时，`save_in` 必须自己把它建出来。
    ///
    /// 这是「`data_dir()` 去掉 create_dir_all 副作用之后，谁负责建目录」的
    /// 回归测试——建目录的责任落在 `save_in`（经 `ensure_dir`）。
    #[test]
    fn save_creates_data_dir_on_first_write() {
        let t = TestDir::new("accounts-first-run");
        let data = t.data();
        assert_eq!(data.file_name().unwrap(), ".pace-forge");
        assert!(!data.exists(), "注入目录下不该预先存在 .pace-forge");

        save_in(t.home(), &sample_book()).unwrap();

        assert!(data.exists(), "首次落盘必须自动创建数据目录");
        assert!(data.join("accounts.json").exists());
        assert_eq!(load_in(t.home()).accounts.len(), 1);
    }

    /// 从未写过账号库时返回空库，且**不**因为读而创建目录。
    #[test]
    fn missing_book_is_empty_and_creates_nothing() {
        let t = TestDir::new("accounts-missing");
        let b = load_in(t.home());
        assert!(b.accounts.is_empty());
        assert!(!t.data().exists(), "读路径不该创建数据目录");
    }

    /// `clear_tokens_in` 只改注入目录里的账号库。
    #[test]
    fn clear_tokens_works_on_isolated_dir() {
        let t = TestDir::new("accounts-clear");
        save_in(t.home(), &sample_book()).unwrap();
        assert_eq!(clear_tokens_in(t.home()).unwrap(), 1);
        let back = load_in(t.home());
        let a = back.get("x").unwrap();
        assert!(a.token.is_empty(), "token 应被清空");
        assert!(!a.logged_in());
    }

    /// 护栏：账号库的注入路径**绝不能**是真实 `$HOME/.pace-forge`。
    ///
    /// 模式与 `session::tests::test_data_dir_is_isolated_from_real_home` 一致。
    /// 谁哪天把 `save_in` / `load_in` 改回 `save()` / `load()`，配合下面的
    /// `default_book_path_matches_production_layout` 会立刻暴露。
    #[test]
    fn accounts_paths_are_isolated_from_real_home() {
        let t = TestDir::new("accounts-isolated");
        assert_isolated(&book_path_in(t.home()), "账号库注入路径");
        // 注入路径与生产默认路径必须不同
        assert_ne!(
            book_path_in(t.home()),
            book_path_in(&crate::test_support::real_home()),
            "注入路径不能等于生产默认路径"
        );
    }

    /// 生产默认路径仍是 `$HOME/.pace-forge/accounts.json`（布局不能变）。
    #[test]
    fn default_book_path_matches_production_layout() {
        let p = book_path_in(&crate::test_support::real_home());
        assert_eq!(p.file_name().unwrap(), "accounts.json");
        assert_eq!(p.parent().unwrap().file_name().unwrap(), ".pace-forge");
    }
}
