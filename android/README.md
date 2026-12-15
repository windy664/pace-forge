# Android 壳

把 `pace-forge` 交叉编译成 arm64 的 `libpace_forge.so`，塞进 `jniLibs`，由
`ServerService` 在前台服务里启动；界面是 WebView 打开 `127.0.0.1:<port>`，
所以手机自己就能跑控制台，不需要电脑。

- 二进制落在 `nativeLibraryDir` 才允许执行（Android 10+ 的 W^X），所以文件名是
  `lib*.so`，不是 assets。
- 数据在应用私有目录（`PACE_FORGE_DATA_DIR`），不需要存储权限，卸载即清。
- 端口由 `ServerSocket(0)` 现挑，避免和别的应用抢 9999。
- 日志在 `/data/data/dev.irmsk.paceforge/files/server.log`，启动失败时界面会显示路径。

构建由 `.github/workflows/android.yml` 负责，同时出 arm64-v8a 与 x86_64（模拟器），
产物是 release 构建、用 `keystore/pace-forge-test.jks` 签名的 APK artifact。那把手写
密码的测试钥匙是为了让 CI 每次签出同一把证书，手机能直接覆盖安装；它**不是**发布
签名，真要分发得换成自己的 keystore 并进 Secrets。
