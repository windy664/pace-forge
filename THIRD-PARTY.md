# 第三方代码与许可边界

本仓库主体是独立实现：协议细节来自对官方 App（7.4.20 / 7.4.21）的逆向与真机实测，
方法与证据记在 `docs/notes/REVERSE-BASELINE.md`、`docs/notes/FRIDADUMP-7420-CHECK.md`。

但**不是所有文件都独立**。下面这些模块来自或改写自 NekoSportsWorldTool，
按它的许可（CC BY-NC 4.0）单独处理，不适用本仓库的 MIT。

## NekoSportsWorldTool

- 作者：YanamiNeko
- 原仓库：https://github.com/YanamiNeko/NekoSportsWorldTool
  （原作者已于 2026-11-03 执行「停止维护，仓库清空归档」，原地址当前为空仓库）
- 可核对的镜像：https://github.com/GAN1112233131/NekoSportsWorldTool
- 许可：CC BY-NC 4.0（署名—非商业性使用 4.0 国际）
- 许可全文：[`THIRD-PARTY-LICENSES/NekoSportsWorldTool-CC-BY-NC-4.0.txt`](THIRD-PARTY-LICENSES/NekoSportsWorldTool-CC-BY-NC-4.0.txt)

### 一、复制并改写（衍生自其代码，CC BY-NC 4.0）

| 文件 | 与上游的重合情况 |
| --- | --- |
| `src/api/gt4image.rs` | 首提交时与上游同名文件 99% 相同、**242 行连续相同**；当前仍有 61 行连续相同（Sobel、非极大值抑制、模板匹配） |
| `src/api/gt4.rs` | 首提交时 80% 相同、110 行连续相同；当前 13 行连续相同（`get_w` 明文拼接、验证响应解析） |

这两个文件按 CC BY-NC 4.0 分发：**保留署名，禁止商业使用**。

### 二、复用片段（CC BY-NC 4.0）

| 文件 | 与上游的重合情况 |
| --- | --- |
| `src/api/cheat.rs` | 规范化后 74 行相同，含 7 条中文提示文案 |
| `src/api/guard.rs` | 规范化后 46 行相同 |

同样按 CC BY-NC 4.0 分发。

### 三、曾参考思路、现已重写消除表达重合（MIT）

2026-12-05 全仓审计（见下）后，下列文件里残留的少量同构片段已全部按原语义重写，
当前与上游**不存在任何连续 ≥5 行完全相同**的代码块：

| 文件 | 处理 |
| --- | --- |
| `src/track/biomech.rs` | 步态结构体注释、步幅钳位分支、OU 序列函数签名与局部名重写；数值行为不变 |
| `src/track/kinematics.rs` | 参数注释、热身 ramp 写法、`fit_capped` 局部名与容差常量重写；数值行为不变 |
| `src/api/ai.rs` | 列表解析改为显式循环；报文键名保留（协议事实，见「其它」） |
| `crates/pace-forge-protocol/src/crypto/sign.rs` | 规范化拼接改为显式循环；排序与输出字节不变 |
| `src/api/submit.rs` | 分段循环局部变量改名；输出报文不变 |

重写由 610 个测试（含字节级 golden）护栏验证，全部通过。

## 全仓许可审计记录（2026-12-05）

应 #87 中 @AptS-1547 的要求「调查全仓库把所有可能违规的地方纠正」执行：

- 基线：`GAN1112233131/NekoSportsWorldTool` 镜像 `555c059`（原仓库已清空，镜像为上游停更前最后状态）
- 方法：两侧全部 `.rs` 逐对做归一化（去首尾空白、滤短行）最长公共块比对，阈值 **连续 ≥5 行完全相同**；文档阈值 ≥3 行
- 结果：
  - 命中集中在第一、二节的 4 个 CC BY-NC 文件（gt4image 153 行、gt4 50 行、cheat 15 行），均已署名并按 CC 分发；
  - 其余文件仅剩 27 行**协议字段名枚举**（见「其它」），属协议事实；
  - 文档 0 块重合；前端 JS/CSS 为手写，上游无对应 web 资产可比；vendored 资产仅 Leaflet（已列）。
- 署名纠正时间线：首次补署名与许可边界 `497105a`（2026-12-04），本次审计重写紧随其后（2026-12-05），
  均在 CC BY-NC 4.0 第 6(b) 条「发现违规后 30 天内纠正可恢复授权」的窗口内。

## 许可边界

- 除上表第一、二节列出的文件外，本仓库其余代码为 MIT。
- 一旦分发包里包含第一、二节的文件，**整个衍生作品**对外分发时受 CC BY-NC 4.0 的非商业条款约束。
- 如需纯 MIT 分发，必须先把 `gt4.rs`、`gt4image.rs`、`cheat.rs`、`guard.rs` 重写到不再包含上游表达。

## Leaflet

- 项目：https://leafletjs.com
- 版本：1.9.4
- 许可：BSD-2-Clause（许可证全文 `src/web/frontend/vendor/leaflet/LICENSE`）

随二进制分发（`/vendor/leaflet/…` 静态路由），不再从 CDN 拉取——外链被拦时
控制台会整页静默失效（#86）。

## 构建工具（不随二进制分发）

控制台前端自 2026-12-05 起走 bun + vite 构建（`web/`，#86 中 @AptS-1547 的建议）：

- vite / esbuild 仅为 devDependency，构建期使用，产物是拼接/压缩后的自有代码与
  原样拷贝的 Leaflet，不引入新的运行时第三方代码；
- `web/dist` 为构建产物随仓库提交（供 `include_bytes!` 嵌入），CI 重新构建并
  diff 钉住一致性；Leaflet 的 BSD-2-Clause 义务仍由上一节覆盖。

## 其它

- 协议字段名（`reason`、`count`、`rrid`、`createTime` 等）、RSA 模数、`setLeft` 换算常数来自服务端报文或官方 JS，属于协议事实，不是任何人的表达。审计后仍保留的字段名枚举只有三处，均已在源码就地注明出处：
  - `src/api/policy.rs`：围栏响应候选键名（`pointList`/`runPointList`/…，服务端实测字段）
  - `src/api/flow.rs`：提交报文顶层键名清单（真机抓包）
  - `src/api/ai.rs`：AI 成绩提交报文键名（厂商接口）
- 文档 `docs/` 与上游 `docs/` 无连续 3 行以上的重合。
- 若原作者认为还有未标注的来源，指出文件与函数即可，这边会补署名或直接重写。
