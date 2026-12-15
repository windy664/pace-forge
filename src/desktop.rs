//! 桌面窗口：把控制台装进系统 WebView 窗口，双击 exe 直接使用，不经浏览器。
//!
//! 只在 Windows 上编译（`cfg(windows)` + `feature = "desktop"`）。窗口加载的是
//! 本进程内绑在 `127.0.0.1:0` 上的同一个控制台，端口由系统分配、只监听回环，
//! 进程退出即关闭，不对外暴露。前端仍是 `web/dist` 那份，不做第二套界面。
//!
//! 窗口本身按桌面应用的惯例处理：记住上次的大小与位置、首次居中打开、给个最小
//! 尺寸，标题栏深浅色交给 tao 跟随系统设置（它在内部读系统主题，不需要本仓碰
//! Win32）。这些是浏览器标签页给不了的确定性。

use std::fs;
use std::path::PathBuf;
use std::thread;

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::{Theme, Window, WindowBuilder};
use wry::{WebViewBuilder, WebViewBuilderExtWindows};

use crate::error::{Error, ErrorKind};
use crate::web;

/// 窗口标题：与命令行 `web` 的启动提示一致，用户能对上"这是同一个控制台"。
const TITLE: &str = "pace-forge 控制台";

/// 首次打开的大小：宽屏正好放下驾驶舱三栏，又不至于铺满屏幕。
const DEFAULT_SIZE: (f64, f64) = (1180.0, 780.0);

/// 再小就会把三栏挤成一栏、地图缩到看不清，设个下限而不是让用户自己拉。
const MIN_SIZE: (f64, f64) = (900.0, 600.0);

/// 上次关闭时的窗口几何。缺省或读不出来时按 [`DEFAULT_SIZE`] 居中打开。
#[derive(Default)]
struct Geometry {
    width: Option<f64>,
    height: Option<f64>,
    x: Option<i32>,
    y: Option<i32>,
}

impl Geometry {
    fn load() -> Self {
        let Some(path) = state_path() else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::default();
        };
        Self {
            width: value["width"].as_f64().filter(|w| *w >= MIN_SIZE.0),
            height: value["height"].as_f64().filter(|h| *h >= MIN_SIZE.1),
            x: value["x"].as_i64().map(|v| v as i32),
            y: value["y"].as_i64().map(|v| v as i32),
        }
    }

    fn save(&self) {
        let Some(path) = state_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let value = serde_json::json!({
            "width": self.width,
            "height": self.height,
            "x": self.x,
            "y": self.y,
        });
        let _ = fs::write(path, value.to_string());
    }
}

/// `%APPDATA%\pace-forge\window.json`，与账号库同一个目录，卸载时不删。
fn state_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("pace-forge").join("window.json"))
}

/// 启动控制台并打开窗口，窗口关闭时进程退出。
///
/// # Errors
///
/// 监听绑定失败、窗口创建失败或 WebView 初始化失败（多为缺 WebView2 运行时）
/// 时返回 [`Error`]，由 `main` 打印后退出。
pub fn run() -> Result<(), Error> {
    let server = web::bind("127.0.0.1:0")?;
    let addr = server
        .server_addr()
        .to_ip()
        .map_or_else(|| "127.0.0.1".to_owned(), |addr| addr.to_string());
    let url = format!("http://{addr}/");
    println!("桌面窗口已启动，控制台地址: {url}");
    println!("窗口关闭即退出");
    thread::spawn(move || {
        if let Err(e) = web::serve_on(&server) {
            eprintln!("控制台退出: {e}");
        }
    });

    let geometry = Geometry::load();
    let event_loop = EventLoop::new();
    let mut builder = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(
            geometry.width.unwrap_or(DEFAULT_SIZE.0),
            geometry.height.unwrap_or(DEFAULT_SIZE.1),
        ))
        .with_min_inner_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1));
    builder = if let (Some(x), Some(y)) = (geometry.x, geometry.y) {
        builder.with_position(PhysicalPosition::new(x, y))
    } else {
        builder.with_position(centered_position(&event_loop))
    };
    let window = builder
        .build(&event_loop)
        .map_err(|e| ErrorKind::client(format!("创建窗口失败: {e}")))?;

    // 首帧背景色跟系统主题一致，避免打开瞬间闪一块白（浅色主题下是浅底）。
    let background: wry::RGBA = match window.theme() {
        Theme::Dark => (0x0f, 0x11, 0x15, 0xff),
        Theme::Light | _ => (0xf2, 0xf4, 0xf8, 0xff),
    };
    let webview = WebViewBuilder::new()
        // shell=desktop 让页面切到桌面外壳的排版与字体，见 console.css 末尾。
        .with_url(format!("{url}?shell=desktop"))
        .with_background_color(background)
        // WebView2 的浏览器快捷键（Ctrl+P / Ctrl+F / Ctrl+滚轮）在这里没有意义，
        // 关掉之后刷新与缩放由页面自己接管。
        .with_browser_accelerator_keys(false)
        // 只让本地控制台在窗口内导航；页脚的作者/项目链接交给默认浏览器，
        // 否则窗口会被 GitHub 顶掉且没有后退按钮。
        .with_navigation_handler(|url| {
            if url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") {
                return true;
            }
            let _ = std::process::Command::new("rundll32")
                .args(["url.dll,FileProtocolHandler", url.as_str()])
                .spawn();
            false
        })
        .build(&window)
        .map_err(|e| {
            ErrorKind::client(format!(
                "加载控制台失败: {e}。Windows 10 需要 Microsoft Edge WebView2 运行时（Windows 11 自带）"
            ))
        })?;
    event_loop.run(move |event, _, control_flow| {
        let _keep = &webview;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                save_geometry(&window);
                *control_flow = ControlFlow::Exit;
            }
            Event::LoopDestroyed => save_geometry(&window),
            _ => {}
        }
    });
}

/// 主显示器正中。没有位置记录时用，避免窗口开在屏幕左上角。
fn centered_position(event_loop: &EventLoop<()>) -> PhysicalPosition<i32> {
    let Some(monitor) = event_loop.primary_monitor() else {
        return PhysicalPosition::new(120, 80);
    };
    let screen = monitor.size();
    let scale = monitor.scale_factor();
    let width = (DEFAULT_SIZE.0 * scale) as i32;
    let height = (DEFAULT_SIZE.1 * scale) as i32;
    let origin = monitor.position();
    PhysicalPosition::new(
        origin.x + ((screen.width as i32 - width) / 2).max(0),
        origin.y + ((screen.height as i32 - height) / 2).max(0),
    )
}

fn save_geometry(window: &Window) {
    let size = window.inner_size();
    let position = window.outer_position().ok();
    Geometry {
        width: Some(f64::from(size.width) / window.scale_factor()),
        height: Some(f64::from(size.height) / window.scale_factor()),
        x: position.map(|p| p.x),
        y: position.map(|p| p.y),
    }
    .save();
}
