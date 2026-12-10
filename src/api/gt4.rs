#![allow(
    clippy::cast_precision_loss,
    reason = "整数转浮点是距离、像素与计数口径，值域远小于 2^53"
)]
#![allow(
    clippy::doc_markdown,
    reason = "文档里这些是专有名词和路径，加反引号会把正文切碎"
)]
#![allow(
    clippy::format_collect,
    reason = "逐段拼接是为了和真机报文对齐，不是通用格式化"
)]
#![allow(
    clippy::format_push_string,
    reason = "逐段拼接是为了与真机报文逐字节对齐，换行和分隔由后续片段决定"
)]
#![allow(
    clippy::match_wildcard_for_single_variants,
    reason = "枚举将来会加变体，这里必须显式走通配兜底"
)]

//! GT4 滑块验证（极验 v4，全程本地）。
//! 本文件包含衍生自 `NekoSportsWorldTool`（CC BY-NC 4.0）的代码，见 `THIRD-PARTY.md`。
//!
//! 流程：
//! ```text
//! GET /load        → bg / slice / lot_number / payload / process_token / pow_detail
//!   → 下载两图 → 缺口识别（gt4image）→ PoW（sha256 前导 "00"）
//!   → get_w（AES-CBC 明文 + RSA 加密 str16 拼接）
//! GET /verify      → 四凭证（lotNumber / captchaOutput / passToken / genTime）
//! ```
//!
//! 求解流程如下，
//! 仅替换了 agent 构造与日志钩子，协议细节未改动。
//!
//! 注意：这条链路直连 `gcaptcha4.geetest.com`，**不经过**运动世界的加密信封。

use crate::error::{Error, ErrorKind};
use rand::RngExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::gt4image::get_distance_original;

const GEE_HOST: &str = "https://gcaptcha4.geetest.com";
const STATIC_HOST: &str = "https://static.geetest.com/";
const UA_WEB: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                      (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

fn make_agent() -> ureq::Agent {
    crate::api::egress::with_extra_ca(
        ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)),
    )
    .build()
}

fn ureq_err(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Status(c, r) => ErrorKind::network(format!("HTTP {c}: {}", r.status_text())),
        other => ErrorKind::network(format!("网络错误: {other}")),
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// jsbn 28bit limb 数组 → RSA 公钥（e=65537）。
fn gee_rsa_public_key() -> rsa::RsaPublicKey {
    const LIMBS: [u32; 37] = [
        134_982_529,
        254_232_810,
        164_556_709,
        234_907_349,
        134_685_994,
        35_463_984,
        258_277_946,
        12_518_857,
        44_638_621,
        93_783_641,
        212_253_739,
        62_792_472,
        186_688_352,
        109_500_232,
        182_488_077,
        261_196_188,
        26_354_094,
        103_248_217,
        106_891_695,
        165_771_045,
        41_530_993,
        263_704_736,
        111_785_174,
        12_753_611,
        232_116_673,
        155_524_985,
        218_291_229,
        122_452_343,
        248_250_238,
        118_739_550,
        251_169_095,
        129_059_733,
        149_835_464,
        5_498_868,
        71_719_731,
        154_456_417,
        49635,
    ];
    let dv = rsa::BigUint::from(1u8) << 28usize;
    let mut n = rsa::BigUint::from(0u8);
    for limb in LIMBS.iter().rev() {
        n = n * &dv + rsa::BigUint::from(*limb);
    }
    // The limbs above are the vendor's published modulus, so validation is skipped on purpose.
    rsa::RsaPublicKey::new_unchecked(n, rsa::BigUint::from(65537u32))
}

/// 4 个随机 hex 字符。
fn four_random_chart(rng: &mut impl RngExt) -> String {
    let v = crate::number::f64_to_i64((65536.0 * (1.0 + rng.random::<f64>())).trunc())
        .and_then(crate::number::i64_to_u32)
        .unwrap_or(65_536);
    let s = format!("{v:x}");
    s[1..5].to_string()
}

/// 16 个随机 hex 字符。
fn get_str_16(rng: &mut impl RngExt) -> String {
    (0..4).map(|_| four_random_chart(rng)).collect()
}

/// `PoW` 尝试次数上限：bits=5 时命中概率约 1/256，正常几百次内就能找到；
/// 异常参数下不能死循环占满一个线程。
const POW_MAX_ATTEMPTS: u64 = 200_000;

/// 找 nonce（16 个随机 hex 字符）使 sha256(base+nonce) 以 "00" 开头。
fn get_pow_msg_str_16(pow_msg_base: &str, log: &mut dyn FnMut(&str)) -> Result<String, Error> {
    get_pow_nonce(pow_msg_base, POW_MAX_ATTEMPTS, log)
}

fn get_pow_nonce(
    pow_msg_base: &str,
    max_attempts: u64,
    log: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut rng = rand::rng();
    let mut attempts = 0u64;
    loop {
        // 上限检查放在**掷骰子之前**。原来的顺序是先算一把哈希、再查上限，
        // 上限传 0 时第一把仍有 1/256 的概率直接命中 00 开头返回 Ok——
        // 「给 0 次机会」结果还允许试一次，断言 is_err 的测试跟着随机挂，
        // CI 上真的踩中过。放前面之后 0 次上限必然立刻报错，给的次数预算
        // 一次不少（max_attempts=N 仍然允许恰好 N 次尝试）。
        if attempts >= max_attempts {
            return Err(ErrorKind::protocol(format!(
                "PoW 超过 {max_attempts} 次仍未找到 nonce"
            )));
        }
        let nonce: String = (0..16)
            .map(|_| HEX[rng.random_range(0..16)] as char)
            .collect();
        let mut hasher = Sha256::new();
        hasher.update(pow_msg_base.as_bytes());
        hasher.update(nonce.as_bytes());
        let hash = bytes_to_hex(&hasher.finalize());
        attempts += 1;
        if hash.starts_with("00") {
            log(&format!("[gt4] PoW 找到 nonce（尝试 {attempts} 次）"));
            return Ok(nonce);
        }
    }
}

/// `pow_msg` = version|bits|hashfunc|datetime|captchaId|lot||nonce。
fn get_pow_msg(
    pow_detail: &Value,
    captcha_id: &str,
    lot_number: &str,
    log: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    let base = format!(
        "{}|{}|{}|{}|{}|{}||",
        pow_detail["version"].as_str().unwrap_or(""),
        pow_detail["bits"],
        pow_detail["hashfunc"].as_str().unwrap_or(""),
        pow_detail["datetime"].as_str().unwrap_or(""),
        captcha_id,
        lot_number
    );
    let nonce = get_pow_msg_str_16(&base, log)?;
    Ok(format!("{base}{nonce}"))
}

/// `pow_sign` = `sha256(pow_msg)` hex。
fn get_pow_sign(pow_msg: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pow_msg.as_bytes());
    bytes_to_hex(&hasher.finalize())
}

/// AES-128-CBC(key=str16, IV 为 ASCII "0"x16, PKCS7) → hex。
fn aes_o(plaintext: &str, str_16: &str) -> Result<String, Error> {
    let ct = crate::crypto::envelope::aes128_cbc_encrypt_iv(
        str_16.as_bytes(),
        b"0000000000000000",
        plaintext.as_bytes(),
    )
    .map_err(|e| ErrorKind::protocol(format!("GT4 AES 加密失败：{e}")))?;
    Ok(bytes_to_hex(&ct))
}

fn bytes_to_hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// RSA `PKCS1v15` 加密 → hex。
fn encrypt_data(pub_key: &rsa::RsaPublicKey, plaintext: &str) -> Result<String, Error> {
    // rsa 0.9 still consumes rand_core 0.6, which is a different type from rand 0.9's
    // ThreadRng; Pkcs1v15 encryption is deterministic anyway, so hand it rsa's OsRng.
    let ct = pub_key
        .encrypt(
            &mut rsa::rand_core::OsRng,
            rsa::Pkcs1v15Encrypt,
            plaintext.as_bytes(),
        )
        .map_err(|e| ErrorKind::protocol(format!("GT4 RSA 加密失败：{e}")))?;
    Ok(bytes_to_hex(&ct))
}

/// w = hex(AES(plaintext)) + hex(RSA(str16))。
fn get_w(
    set_left: usize,
    lot_number: &str,
    pow_msg: &str,
    pow_sign: &str,
    str16: &str,
) -> Result<String, Error> {
    // lot_number 要按字节切 [6,14)、[7,11)、[26,30)；短报文直接切片会越界
    // panic。先校验长度，不够就明确报错交给外层重试。
    if lot_number.len() < 30 {
        return Err(ErrorKind::protocol(format!(
            "lot_number 长度 {} 不足 30，无法切片",
            lot_number.len()
        )));
    }
    let pk = gee_rsa_public_key();
    let userresponse = set_left as f64 / 1.005_946_666_666_666_5 + 2.0;
    let lf = |a: usize, b: usize| lot_number[a..b].to_string();
    let plaintext = format!(
        "{{\"setLeft\":{},\"passtime\":1887,\"userresponse\":{},\"device_id\":\"\",\"lot_number\":\"{}\",\"pow_msg\":\"{}\",\"pow_sign\":\"{}\",\"geetest\":\"captcha\",\"lang\":\"zh\",\"ep\":\"123\",\"biht\":\"1426265548\",\"gee_guard\":{{\"roe\":{{\"aup\":\"3\",\"sep\":\"3\",\"egp\":\"3\",\"auh\":\"3\",\"rew\":\"3\",\"snh\":\"3\",\"res\":\"3\",\"cdc\":\"3\"}}}},\"YciC\":\"P3Vn\",\"{}\":\"{}\",\"em\":{{\"ph\":0,\"cp\":0,\"ek\":\"11\",\"wd\":1,\"nt\":0,\"si\":0,\"sc\":0}}}}",
        set_left,
        userresponse,
        lot_number,
        pow_msg,
        pow_sign,
        lf(26, 30) + &lf(7, 11),
        lf(6, 14),
    );
    let r = encrypt_data(&pk, str16)?;
    let i = aes_o(&plaintext, str16)?;
    Ok(i + &r)
}

fn jsonp_value(text: &str) -> Result<Value, Error> {
    let start = text
        .find('(')
        .ok_or_else(|| ErrorKind::protocol("JSONP 缺左括号".into()))?;
    let end = text
        .rfind(')')
        .ok_or_else(|| ErrorKind::protocol("JSONP 缺右括号".into()))?;
    if end <= start {
        return Err(ErrorKind::protocol("JSONP 格式错误".into()));
    }
    serde_json::from_str(&text[start + 1..end])
        .map_err(|e| ErrorKind::protocol(format!("JSONP JSON 解析失败: {e}")))
}

/// 完整 GT4 求解（带重试）。返回 `{lotNumber, captchaOutput, passToken, genTime}`。
///
/// # Errors
///
/// 失败时返回 [`Error`]：`ErrorKind` 区分登录态、限频、网络、厂商拒绝、围栏几何
/// 与本机 IO，调用方按类别决定提示与是否重试。
pub fn solve_gt4(captcha_id: &str, log: &mut dyn FnMut(&str)) -> Result<Value, Error> {
    let mut last_err = String::new();
    for attempt in 1..=5 {
        match solve_once(captcha_id, log) {
            Ok(v) => return Ok(v),
            Err(e) => {
                log(&format!("× [gt4] 第 {attempt} 次失败: {e}"));
                last_err = e.to_string();
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
    }
    Err(ErrorKind::network(format!("GT4 连续 5 次失败: {last_err}")))
}

fn solve_once(captcha_id: &str, log: &mut dyn FnMut(&str)) -> Result<Value, Error> {
    let agent = make_agent();
    let challenge: String = super::client::uuid_v4().replace('-', "");
    let callback = format!("geetest_{}", crate::crypto::envelope::now_ms());
    let load_url = format!(
        "{GEE_HOST}/load?callback={callback}&captcha_id={captcha_id}&challenge={challenge}&client_type=web&risk_type=slide&lang=zh"
    );
    let resp = agent
        .get(&load_url)
        .set("User-Agent", UA_WEB)
        .call()
        .map_err(ureq_err)?;
    let text = resp.into_string()?;
    let data = jsonp_value(&text)?["data"]
        .as_object()
        .ok_or_else(|| ErrorKind::protocol("GT4 /load 缺 data".into()))?
        .clone();
    let bg = data["bg"]
        .as_str()
        .ok_or_else(|| ErrorKind::protocol("GT4 /load 缺 bg".into()))?
        .to_string();
    let slice = data["slice"]
        .as_str()
        .ok_or_else(|| ErrorKind::protocol("GT4 /load 缺 slice".into()))?
        .to_string();
    let lot_number = data["lot_number"]
        .as_str()
        .ok_or_else(|| ErrorKind::protocol("缺 lot_number".into()))?
        .to_string();
    let payload = data["payload"]
        .as_str()
        .ok_or_else(|| ErrorKind::protocol("缺 payload".into()))?
        .to_string();
    let process_token = data["process_token"]
        .as_str()
        .ok_or_else(|| ErrorKind::protocol("缺 process_token".into()))?
        .to_string();
    let pow_detail = data["pow_detail"].clone();

    let bg_png = download(&agent, &format!("{STATIC_HOST}{bg}"))?;
    let slice_png = download(&agent, &format!("{STATIC_HOST}{slice}"))?;

    let dist = get_distance_original(&bg_png, &slice_png)?;
    log(&format!("[gt4] 缺口识别 distance={dist}"));
    // 模板匹配失败的典型特征是 distance=0 或贴到左边。这种结果必然被判 fail，
    // 与其等极验返回 fail 再重试，不如当场换一张图重来（每张图都是新缺口）。
    if dist < 20 {
        return Err(ErrorKind::protocol(format!(
            "缺口识别结果异常 distance={dist}，换图重试"
        )));
    }

    let pow_msg = get_pow_msg(&pow_detail, captcha_id, &lot_number, log)?;
    let pow_sign = get_pow_sign(&pow_msg);
    let str16 = get_str_16(&mut rand::rng());
    let w = get_w(dist, &lot_number, &pow_msg, &pow_sign, &str16)?;

    let cb = format!("geetest_{}", crate::crypto::envelope::now_ms());
    let verify_url = format!(
        "{GEE_HOST}/verify?callback={cb}&captcha_id={cid}&client_type=web&lot_number={lot}&risk_type=slide&payload={pl}&process_token={pt}&payload_protocol=1&pt=1&w={w}",
        cid = captcha_id,
        lot = urlencode(&lot_number),
        pl = urlencode(&payload),
        pt = urlencode(&process_token),
        w = urlencode(&w),
    );
    let resp = agent
        .get(&verify_url)
        .set("User-Agent", UA_WEB)
        .call()
        .map_err(ureq_err)?;
    let text = resp.into_string()?;
    let root = jsonp_value(&text)?;
    if root["status"].as_str() != Some("success") {
        return Err(ErrorKind::network(format!(
            "GT4 /verify 请求失败: {}",
            truncate(&text, 200)
        )));
    }
    // 关键：status=success 只表示 API 调用成功。滑块是否真的通过要看 data.result。
    // 漏掉这一层会把 "result":"fail" 当成通过，后续拿到一堆 null 凭证。
    let result = root["data"]["result"].as_str().unwrap_or("");
    if result != "success" {
        let dist = root["data"]["distance"].as_i64();
        return Err(ErrorKind::protocol(format!(
            "GT4 滑块未通过 result={result} fail_count={} 识别距离={dist:?}",
            root["data"]["fail_count"]
        )));
    }
    let seccode = &root["data"]["seccode"];
    Ok(json!({
        "lotNumber": seccode["lot_number"],
        "captchaOutput": seccode["captcha_output"],
        "passToken": seccode["pass_token"],
        "genTime": seccode["gen_time"],
    }))
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, Error> {
    let resp = agent
        .get(url)
        .set("User-Agent", UA_WEB)
        .call()
        .map_err(ureq_err)?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader(), &mut buf)?;
    Ok(buf)
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::traits::PublicKeyParts;

    #[test]
    fn gee_rsa_key_shape() {
        let pk = gee_rsa_public_key();
        assert_eq!(pk.e().to_bytes_be(), vec![1, 0, 1]); // 65537
        assert!(pk.size() >= 128, "GT4 key size={}", pk.size());
        let s = get_str_16(&mut rand::rng());
        assert_eq!(s.len(), 16);
        assert!(s.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn pow_msg_and_sign() {
        let detail = json!({
            "version": "v1", "bits": 5, "hashfunc": "sha256",
            "datetime": "2026-09-09T00:00:00"
        });
        let mut logf = |_s: &str| {};
        let msg = get_pow_msg(&detail, "cid123", "lot456", &mut logf).unwrap();
        assert!(msg.starts_with("v1|5|sha256|2026-09-09T00:00:00|cid123|lot456||"));
        assert_eq!(msg.len() - msg.rfind('|').unwrap() - 1, 16);
        let sign = get_pow_sign(&msg);
        assert_eq!(sign.len(), 64);
        let mut h = Sha256::new();
        h.update(msg.as_bytes());
        assert_eq!(bytes_to_hex(&h.finalize()), sign);
    }

    #[test]
    fn w_parameter_shape() {
        let lot = "a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6";
        let w = get_w(
            123,
            lot,
            "pow|msg||nonce1234567890ab",
            "sign",
            "0123456789abcdef",
        )
        .unwrap();
        assert!(w.len() > 260, "w len={}", w.len());
        assert!(w.chars().all(|c| c.is_ascii_hexdigit()));
    }

    /// 短 lot_number 不能再靠越界切片 panic，要明确报错。
    #[test]
    fn get_w_rejects_short_lot_number() {
        let short = "a1b2c3";
        assert!(get_w(123, short, "m", "s", "0123456789abcdef").is_err());
    }

    /// PoW 达到次数上限必须放弃，不能死循环占满线程。
    #[test]
    fn pow_nonce_gives_up_after_cap() {
        let mut logf = |_s: &str| {};
        // 上限 0 次：必然立刻报错，不进入随机循环
        assert!(get_pow_nonce("base", 0, &mut logf).is_err());
    }

    #[test]
    fn jsonp_parses() {
        let v = jsonp_value(r#"geetest_123({"status":"success","data":{}})"#).unwrap();
        assert_eq!(v["status"], "success");
        assert!(jsonp_value("no parens").is_err());
    }
}
