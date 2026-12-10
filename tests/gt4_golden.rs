#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "集成测试里的断言与夹具，失败就该 panic"
)]
//! GT4 求解全链路 golden：PNG 解码 → 灰度 → 高斯 → Canny → ZNCC 匹配。
//!
//! 夹具为合成但**走完整管线**（含 PNG 编解码）的 bg/slice 对：背景渐变 +
//! 亮块缺口，slice 从 x=55 裁出。期望横坐标 55 由构造给定，非求解器自证。
//! 任何改动求解器数值口径的提交都会在这里红。

#[test]
fn gt4_pipeline_golden_distance() {
    let bg = include_bytes!("golden/gt4/bg.png");
    let slice = include_bytes!("golden/gt4/slice.png");
    let (gray, w, h) = pace_forge::api::gt4image::decode_gray(bg).unwrap();
    assert_eq!((w, h), (200, 100));
    assert_eq!(gray.len(), w * h);
    let x = pace_forge::api::gt4image::get_distance_original(bg, slice).unwrap();
    assert_eq!(x, 55, "缺口横坐标必须等于夹具构造原点");
}
