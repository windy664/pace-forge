//! 只在 Windows 上给可执行文件嵌图标与版本信息，Linux/musl 构建不受影响。

fn main() {
    println!("cargo:rerun-if-changed=assets/pace-forge.ico");
    #[cfg(windows)]
    {
        let mut resource = winres::WindowsResource::new();
        resource.set_icon("assets/pace-forge.ico");
        resource.set("FileDescription", "pace-forge 控制台");
        resource.set("ProductName", "pace-forge");
        resource.set("LegalCopyright", "MIT License");
        resource.set("OriginalFilename", "pace-forge.exe");
        if let Err(error) = resource.compile() {
            // 构建脚本里没有更好的上报通道：警告 + 非零退出让 CI 直接红。
            println!("cargo:warning=嵌入 Windows 资源失败: {error}");
            std::process::exit(1);
        }
    }
}
