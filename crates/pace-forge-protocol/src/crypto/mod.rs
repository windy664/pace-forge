//! `NetSecKit` 4.2.4 协议加密层。
//!
//! 模块划分与行为均以真实服务器联调为准：
//! - [`envelope`] 请求封包（AES-128-CBC + RSA-1024 + 全零 IV）
//! - [`decrypt`]  响应解密与 RSA 验签（fail-closed）
//! - [`kdf`]      响应密钥派生（自定义三段式）
//! - [`sign`]     tokenSign / signature（MD5 + 盐）
//! - [`consts`]   盐、公钥、主机等常量

pub mod consts;
pub mod decrypt;
pub mod envelope;
pub mod geetoken;
pub mod kdf;
pub mod sign;

pub use consts::{CODE_OK, CODE_SERVER_FAULT, SIGN_SALT, hosts};
pub use decrypt::{DecryptedResponse, open};
pub use envelope::{Envelope, SessionKeys, seal};
pub use kdf::response_kdf;
pub use sign::{SignFields, sport_signature, token_sign};

/// 小写十六进制。`digest` 0.11 的 `finalize()` 返回 `Array<u8, _>`，不再实现
/// `LowerHex`，所以 `format!("{:x}")` 那一套在 md-5 0.11 上编不过——这里显式编码，
/// 与 sha2 0.11 迁过来时的改法一致。
#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
