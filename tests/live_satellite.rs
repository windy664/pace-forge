#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "集成测试里的断言与夹具，失败就该 panic"
)]
#![allow(clippy::ignore_without_reason, reason = "该测试需要真实数据，默认不跑")]

//! 真实卫星瓦片下的跑道识别（默认不跑，避免 CI 依赖外网）。
//!
//!     cargo test --test live_satellite -- --ignored --nocapture
//!
//! 用默认起跑锚点（高德 GCJ-02）拉一圈 z18 影像：这个点旁边就是一块
//! 红色椭圆跑道，识别结果应给出 1.4~2.6 的长宽比、100~260m 的长轴。

use pace_forge::track::satellite::detect_around;

#[test]
#[ignore = "需要真实高德卫星瓦片"]
fn detects_track_at_default_anchor() {
    let (lat, lng) = (34.220_931, 117.201_678);
    let fit = detect_around(lat, lng, 160.0)
        .expect("瓦片拉取失败")
        .expect("默认锚点旁边应有椭圆跑道");
    println!("{fit:#?}");
    assert!(
        (100.0..=260.0).contains(&fit.outer_major_m),
        "长轴 {}",
        fit.outer_major_m
    );
    assert!(
        (50.0..=145.0).contains(&fit.outer_minor_m),
        "短轴 {}",
        fit.outer_minor_m
    );
    let aspect = fit.outer_major_m / fit.outer_minor_m;
    assert!((1.4..=2.6).contains(&aspect), "长宽比 {aspect}");
    assert!(
        (20.0..=45.0).contains(&fit.radius_m),
        "半径 {}",
        fit.radius_m
    );
}
