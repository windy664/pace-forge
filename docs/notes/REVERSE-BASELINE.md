# 逆向基线修正（7.4.20，2026-11-23）

对 `com.zjwh.android_wh_physicalfitness` **7.4.20（code 411）** 与 **7.4.01（code 409）**
做了三路静态逆向（Dart AOT / 原生 so / 壳与 dex）+ 版本差分。完整报告在
`/root/work/msworld/运动世界校园-7.4.20-逆向报告.md`（不在仓库内）。

本文只记**对仓库内既有结论的修正**，避免继续按错的基线推理。

## 一、撤回的三条旧结论

| 旧说法（出自 `运动世界校园-逆向报告.md`，v7.3.11） | 7.4.20 实测 |
|---|---|
| 「App 只有 38 个端点」 | 实际 **58**（7.3.11）/ **74**（7.4.20）。旧统计漏了 `/api/<模块>/v<版本>/…` 整类，`/api/v70260/runnings/save/record` 就在其中 |
| 「App 从不用 `v70320`」 | `classes.dex` 明文里有 `v70320/runnings/get_one_record`。Dart 层用 `v70260`，两套并存。**pace-forge 用 v70320 不算错**，但改回 v70260 需一次真机验证 |
| 「DEX 只有易盾壳，业务全在 libapp.so」 | dex 前 66 KB 是壳的 30 个类，**其后 73 MB 是明文主体**：72,125 个类、245 条 API 字面量、完整 Room DDL 可直接读 |

## 二、`crypto/consts.rs` 的出处更正

旧注释写「全部数值来自对 `libnetseckit-4.2.4.so` 的静态分析」。把该 so 的 `.text`
全量反汇编（303,458 槽位）后：

- 三段 KDF 的 `ror #8` / `#24`、`lsr#24 + lsl#8 + eor` 组合：**0 命中**
- MD5 K 表 `d76aa478`、IV `67452301`：**0 命中**
- `SIGN_SALT` / `md5_key` / `keyData*` / `d,h,k,p,t`：**0 命中**
- 236 个导出里唯一业务导出是 `JNI_OnLoad`

它是易盾 NetSecKit 的通用密码学 JNI 后端（SM2 完整曲线、rijndael、LibTomMath、
base64、zlib、jsoncpp、`ptrace` 反调试）。**这些常量的真实来源未定位**，
现有值按【实机联调】这一级引用，不要再说「从 so 里读出来的」。

## 二之二、7.4.21 复核：两条常量出处的实证（2026-11-29）

上一节说「该 so 里常量全 0 命中」，7.4.21（code 412）复核后要收窄——K 表与盐确实不在，
但**响应验签公钥在**：

- `RESP_VERIFY_SPKI_B64`：完整 PKCS#1 `RSAPublicKey` DER 在 `libnetseckit-4.2.4.so`
  文件偏移 `0x1719ae`（`30 81 89 02 81 81 00 cc b3 a6 c5 85 be 65 …`），与
  `crypto/consts.rs` 里的 base64 解码结果逐字节一致（9 字节特征片段全包唯一命中）。
  推测厂商把验签钥匙托管给了 NetSecKit 的密码学后端。
- `GT_KEY`：XOR `0x6e` 混淆形态同时出现在 `libgtcore.so` @`0x5807` 与
  `libgtc4core.so` @`0x54e7`，解混淆后与 `crypto/geetoken.rs` 的
  `b"WS1nbWQfMJ1merhqY5RsFZIxrJ/54JE="` 一致。
- **仍然全库 0 命中**：`SIGN_SALT`、请求 RSA 公钥（模数 `b9a6a953…`）、
  `KEYDATA_TAIL`（`ABCDEFGHIJKLMN12`）——dex 字符串表、全部 so 的 base64 / 原始 DER /
  十进制 byte-array 三种形态都不在，维持【实机联调】证据级。
- 反例提醒：dex 里 13 条 `MIGfMA0GCSqGSIb3` 开头、尾部乱码的字符串是第三方 SDK 的
  混淆存钥形态（前 16 字符保留可读前缀），与业务两把钥匙无字符关系，后续搜索别当命中。

## 二之三、两个未实现端点的存活探测（2026-11-29）

7.4.20/7.4.21 的 dex 里有两个字符串端点，代码从未调用过。用无凭据请求确认
它们**真的在服务端路由表里**（不是脱壳残留的死字符串）：

| 请求 | 结果 |
|---|---|
| `POST /api/runnings/upload/originalSign`，无 `appVersion` 头 | `500`，`ClientParameterException`，`message = 版本号格式错误!` |
| `POST /api/v670/runnings/hardware/antCheating/details`，无 `appVersion` 头 | 同上（`500` + 版本号格式错误） |
| 同上两个路径，带 `appVersion: 7.4.20` + 一套设备头 | `200`，`content-length: 0`（无登录态时服务端兜底空响应） |
| 对照：`POST /api/runnings/upload/notExistProbe`（随机路径） | `404`，`Not Found` |
| 对照：`POST /api/runnings/upload`（真实前缀但不完整） | `404`，`Not Found` |

结论：**两个端点都注册在服务端**。判断依据是 `500` 业务异常与 `404` 路由缺失
的差别——前者说明请求已经进到控制器、只在版本号校验处被拦下。带版本头后拿到
`200` 空体，说明往下需要登录态和 `headerSign` 信封，浏览器/curl 层探不动了。

`originalSign` 的语义还没坐实：名字像是「把 originalSign 单独上传」，也可能是
`save/record` 的补校验通道。要判断必须带有效账号跑一次（`docs/notes/FRIDADUMP-7420-CHECK.md`
§7 已记）。`antCheating/details` 同理，它对应实体
`AntCheatingDetailsEntity{config, list}`，读回来能知道服务端记了哪些硬件反作弊项。

## 三、7.4.20 相对 7.4.01 的真实变化

| 项 | 结论 |
|---|---|
| `libnetseckit-4.2.4.so`、`libswsport.so` | **md5 完全相同**，加密/签名层没变 |
| 提交端点 `v70260/runnings/save/record` | **一字未动** |
| 极验 `GT_KEY` | 与 `crypto/geetoken.rs` 逐字节一致 |
| 组件表（329/60/20/30） | 零增零减 |
| 权限 | 71 → 70，只少了 `MANAGE_EXTERNAL_STORAGE` |
| 端点 | +27/−11，主体是版本号平移（v70300→v70380 等），新增 `v70410/user/getShieldList` |
| **新增** | 学校配速/步频区间的**点级**校验：`isPaceOutOfRange`、`isStepMaxOutOfRange`、`isStepMinOutOfRange`、`paceLimitLines`、文案「*学校要求配速范围在 / *学校要求步频范围在」 |
| 人脸 | 商汤模型下线，改**百度 + 支付宝**（`v70380/run/alipay/auth`、`v70103/user/face/upload`） |
| 旧报告漏掉的端点 | `api/runnings/upload/originalSign` |

## 三之二、7.4.20 → 7.4.21：协议面零变化（2026-11-29）

两版脱壳实物差分（`Inverx/Reverse-Archive`）：

| 对照项 | 结果 |
|---|---|
| `v7xxxx` 端点字面量 | 62 = 62，逐一相同 |
| `/api/` 完整路径 | 22 = 22，无增删 |
| `zjwh` 抽为 native 的方法清单 | diff 为空 |
| 点级校验相关字段 | 两版同名同量 |

差异只有 versionName/versionCode（411 → 412）与混淆名翻新，是纯跟版 patch。
`DEFAULT_APP_VERSION` 仍留 `7.4.20`：协议没变，且服务端是否对版本号设下限尚未验证
（本次无真机流量对照）。要升到 7.4.21 得先答这个问题，别只因为「样本更新」就改。

点级校验字段是**双层**设计，核对时先分清层，否则会得出「字段被改名」的假结论：

- Dart 层（`libapp.so`）：`isPaceOutOfRange` / `isStepMaxOutOfRange` /
  `isStepMinOutOfRange` / `paceLimitLines`；
- dex 配置层：`paceLimitEnabled` / `stepLimit`。

## 四、仍然只有推断的（别当结论用）

1. OBS key `run_data/{YYYYMMDDHH}/{uuid}.json` —— **线上探测**得出（13 候选逐个 GetObject），
   Dart 层没有 `run_data` 字面量。不是客户端代码依据。
2. `segment_json` / `extension_json` / `runFaceCheck` 留空 —— 7.3.11 真机确认，**7.4.20 未复核**。
3. `avgStep` 是段步数还是步频 —— issue #12 未决。
4. `131072` 状态位 —— 只有「首段恒打」的观测。
5. `speedStandard=900` / `intervalStepModel=0` —— 单一学校样本的常量。
6. **埋点零上报**：`crypto/consts.rs::hosts` 里的 `DATAPOINT` / `PARTNER` 声明后
   全仓库无消费者，而真机 7.4.21 会发 `v76/startup/pv`、`v76/datacollection/pv`、
   `v70260/datacollection/ad/pv`、`v70240/run/pv`。服务端把提交表与埋点表按 uid join
   就能看到「有记录、pv 0 条」。目前没有证据表明服务端强制校验它（#51 的判定与这个
   缺口的关联未证实），但这属于已知盲区，改判定策略前先记住它。

## 四之二、真机采样点距差 3 倍（别再按单一"真机值"改代码）

两条真机记录的采样点距并不一致：

| 样本 | 距离 | 点数 | 点距 |
|---|---:|---:|---:|
| rrid 1362680775 | 1.93 km | 406 | **4.75 m** |
| rrid 1328288734 | 1683.83 m | 114 | **14.77 m** |

同一个 App、同一套协议，点距差 3 倍——说明采样点距跟设备 GPS 更新率/系统调度有关，
**不是一个固定常数**。pace-forge 生成 13.7 m/点，贴着上面第二条，属正常范围。

历史教训：旧逆向报告只看到 4.75 m 那一条，就把 `sample_step_m` 从 10 改成 5
（`6aa841e`），后来又发现 5 秒采样下点距本来就是 13~14 m —— 改的是规划步长，
不是上报点距，两件事别混。**以后要改采样，先确认改的是 `sample_step_m`（几何）
还是 `SAMPLE_INTERVAL_SEC`（上报节奏），并至少拿两条不同设备的真机记录对照。**

## 五、201「app 参数数据异常」

客户端里**不存在**这条文案（Dart 两种编码 + 73 MB dex 明文穷举，0 命中，也没有
错误码字典），纯服务端业务码。三个候选成因：

1. ~~极验/DeepKnow 收据~~ —— 已排除：同类工具 `NekoSportsWorldTool`（7.3.70 协议）
   的 `checkGeeUse`/`geevalidate` 同样只挂在**登录**链路。
2. **点级/桶级区间校验口径** —— 最可能。`preflight` 原来只校验平均配速
   （`PACE_OUT`）与平均步频（`CADENCE_OUT`），现已补 `PACE_OUT_BODY` /
   `BUCKET_PACE_OUT` / `BUCKET_CADENCE_OUT` 三条对冲提示。
3. `runFaceCheck` 为空的语义 —— 无证据，暂不动。

## 六、设备侧结论（同一轮验证）

- Shizuku 通道可用（`uid=2000(shell)`），但 App 设了 `FLAG_SECURE`：截图与无障碍读屏都拿不到界面。
- DSH 虚拟屏 `dsh-background` 的 `canHostTasks=false`，App 启动即退（Flutter 依赖 GPU 合成）。
- App **不打印业务请求日志**（`logcat --pid` 全量只有字节跳动/快手广告 SDK 的输出）。
  「`ApiService` 会打全量参数」不成立——那是类名，不是日志 tag。
- 无 root → `frida` / `tcpdump` 都不可用。
- 抓包期间设备上有 Clash 在跑，`oplusDnsOpenProxy` 连接被拒（`errno=111`）。
  **出口走代理会改变服务端看到的 IP**，排查 201 时必须算进这一项。
