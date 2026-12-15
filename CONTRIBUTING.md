# 参与贡献

欢迎按以下三种方式参与 `pace-forge` 的维护与改进：

- **问题反馈与实测报告**：提交 Issue（使用 Bug 模板），并完整附上 `[track]` 日志；
- **协议核对与逆向结论**：提交 Issue（使用「协议核对」模板），并注明依据的证据等级；
- **代码改动**：提交 Pull Request，保持一个提交聚焦一个主题，且可独立通过测试。

## 证据分级规范

**真机样本 > 线上探测 > APK 静态分析 > 推断。**

凡涉及「某字段语义为 X」「服务端按 Y 规则校验」的表述，均须标明证据等级。标注为真机样本依据时，应提供 `rrid` 或可复核的特征描述（例如 `obs_real` 样本口径）；仅有推断时请明确写明属于推断——无论推断最终对错均有参考价值，但错标等级会误导后续维护者。

## 修改限制与谨慎项

- **真机校准参数**：起步窗口分布、配速剖面、步频回归锚点、海拔噪声、抖动参数在 `14.9m` 间距下的标定，以及 `obs_real` 逐字节断言涉及的全部口径均经过对齐。如需修改，须先提供新的真机样本，并说明新样本更具代表性的原因。
- **报文字段语义**：在缺乏证据支持前，不要仅凭猜测修改报文字段含义；建议先提交「协议核对」Issue 讨论确认后再改动代码。

## 提交纪律

- 提交前确保 `cargo test --lib` 全部通过、`cargo clippy --all-targets` 零警告；
- 严格区分三套检查码与配置体系：
  - `PACE_*` 为配置开关（环境变量覆盖 `config.toml`），键名、词汇表与默认值统一维护在 `crates/pace-forge-config` 的注册表中；新增开关须在注册表、`Config` 字段与 `key_values` 展示三处同步，遗漏任意一处都会导致测试失败；
  - `AUDIT_*` 为 `audit` 子命令的阈值命中码（定义在 `src/api/audit.rs` 的常量表）；
  - `preflight` 的检查码为提交前自检使用的第三套编码（定义在 `src/track/preflight.rs`）。
- 提交信息应只描述问题本身：说明哪里会出错、在什么条件下触发以及如何修复。不使用外部编号体系（如 `B-01`），保持单个提交对应单一主题并能独立通过测试；
- 行为修复须附带回归测试；同样欢迎仅修正注释或文档的提交（更正过时依据同样重要）。

## 发版

发版由维护者操作，流程与打 tag 前的断言见 [`docs/发布流程.md`](docs/发布流程.md)：先跑 `python3 tools/release_preflight.py --tag vx.y.z`，通过后再打附注 tag 推送。

## 开发环境

- **Rust**：使用 Rust stable 工具链；运行 `cargo test --lib` 无需联网。
- **前端控制台**：源码位于 `web/src`（React 19 + TypeScript + Tailwind v4，入口 `main.tsx`；整套取自 Lvaxy-dup 的 fork，见 `THIRD-PARTY.md`）。构建使用 pnpm + Vite：执行 `cd web && pnpm install --frozen-lockfile && pnpm run build`，构建产物位于 `web/dist` 并**随仓库提交**，Rust 侧通过 `rust-embed` 在编译期嵌入整棵目录（因此未安装 Node 工具链也可直接执行 `cargo build`）。修改前端源码后必须重新构建并一并提交 `web/dist`，CI 会重新构建并比对差异，不一致将直接失败。
- **前端检查**：提交前运行 `cd web && pnpm run check && pnpm run test`（biome + tsc + vitest，测试在 `web/test`）；构建期 `tsc -b` 与 Vite 会再解析一次产物。上游可控文本（点位名称、围栏名称、报错原文等）一律走 React 文本插值自动转义，**禁止** `dangerouslySetInnerHTML` / `.innerHTML`（`src/web/assets.rs` 有源码级断言把关）。
- **biome 口径**：格式化是硬门；`a11y/*`、`noNonNullAssertion`、`noArrayIndexKey`、`useExhaustiveDependencies` 在采用的控制台代码上设为 warn——为迎合它们改写整套外部实现，等于把刚统一的前端又分叉一次。新写代码仍按 error 的标准要求自己。

## 非代码贡献方式

- **逆向分析**：7.4.01 及以上版本的 APK、加固壳或 `libnetseckit` 签名层的任何新进展，直接提交 Issue 分享结论即可；
- **协议核对**：对照真机样本核验字段语义——`src/api/submit/` 注释中包含逐点对拍表与允许误差，结合真机记录比对即可发现新的差异点；
- **实测反馈**：附带完整 `[track]` 日志与截图的反馈远比笼统的「不能用」更有排查价值。

## 维护者发版流程

预览构建（Pull Request、推送 `main` 或手动触发工作流）仅用于检查构建产物，不会创建 Release。正式发版前，须先确认 `Cargo.toml` 中的版本号与目标 Git tag 一致，再推送 `v*` tag（例如 Cargo 版本 `1.2.3` 对应 tag `v1.2.3`）。通过验证的 tag 工作流会自动创建 GitHub Release，附带 Windows/Linux 发布包及汇总校验文件 `SHA256SUMS`。

## 提交前的本地敏感信息检查

- Linux / macOS：在仓库根目录执行 `git config --local core.hooksPath .githooks`；
- Windows：确认 `python` 指向 Python 3.11 及以上版本，随后执行 `git config --local core.hooksPath .githooks/windows`（如已配置其他钩子目录，请先保留原有钩子）。

同一套钩子还带一个 `pre-push`：推 `refs/tags/v*` 之前自动运行 `tools/release_preflight.py --pushing`，版本号、发版说明、`CHANGELOG` 与附注 tag 任一不合规就拒绝推送。需要 Python 3.11 及以上版本（用到 `tomllib`）。

启用后，每次 `git commit` 会自动运行 `tools/check_secrets.py --staged`，一旦扫描到 GitHub Token、云厂商密钥、私钥块或 11 位手机号即会拦截提交。CI 中的 `secrets` 任务执行相同检查，本地钩子用于提前发现问题。

扫描命中时不会打印敏感原文，仅报告文件名、行号与类型，避免日志贴入 Issue 时造成二次泄露。测试所需的占位号码统一登记在 `EXAMPLE_PHONE_NUMBERS` 中。

## 文档与对外文案写作约定

`README.md`、`docs/` 下的现行手册、`config.example.toml` 注释与界面文案的中文表达约定，统一维护在 [AGENTS.md](AGENTS.md)：现行文档只描述当前状态、术语贴合实际技术动作、标题面向目录检索。修改上述文件前请先按该文自查。版本差异与改动背景写入 `CHANGELOG.md` 或 PR 描述，不写进现行手册。
