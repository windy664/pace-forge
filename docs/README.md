# 文档索引

仓库根目录仅保留面向所有读者的 [README.md](../README.md)。使用指南、技术原理、现行结论、审计记录与排查笔记均收录在 `docs/` 目录中，随代码版本同步维护，以便通过 `git grep`、`git blame` 或切换至历史 tag 直接查阅。

**查阅技术结论时请优先查看 [STATUS.md](STATUS.md)**：该表记录每条结论的现行状态、证据等级与最后核对日期。过程文档仅保留「当时如何查证」的背景，结论变更后不再回溯改写原文；两者存在冲突时，以 [STATUS.md](STATUS.md) 与当前代码为准。

## 核心手册与结论索引

| 文件 | 内容 |
|---|---|
| [使用说明.md](使用说明.md) | 下载安装、源码构建、命令行与 Web 控制台用法（含定时任务）、配置与环境变量、坐标口径、出口代理、设备机型配置、提交台账、提交前四道闸门、回读判定、违规自查与退出码、登录故障排查 |
| [技术原理与协议说明.md](技术原理与协议说明.md) | 运动数据一致性建模、速度剖面、路线模式、提交前自检与主体配速、客户端本地校验与硬件指纹、协议要点、项目架构、Rust 库用法、测试覆盖、数据依据与已知偏差 |
| [STATUS.md](STATUS.md) | 协议、轨迹与数据口径的现行结论总表（附证据等级与核对日期） |
| [发布流程.md](发布流程.md) | 打 tag 前要过哪些断言、tag 推送与 `release` 审批、发布失败时怎么收场 |

## 审计清单（`audit/`）

| 文件 | 内容 |
|---|---|
| [AUDIT-round.md](audit/AUDIT-round.md) | 逐项审计清单（A1/A2/A4/A5、C4 等），代码注释中大量按编号引用 |

## 修复与对齐记录（`fix/`）

每篇记录对应一次「发现偏差 → 定位根因 → 修改方案 → 实测数据」的完整过程。修改相关模块前建议先查阅对应记录，了解既有约束与避坑背景：

| 文件 | 主题 |
|---|---|
| [FIX-A1-CHECKPOINT-HIT.md](fix/FIX-A1-CHECKPOINT-HIT.md) | 打卡点命中判定 |
| [FIX-A2-SPEED-UNITS.md](fix/FIX-A2-SPEED-UNITS.md) | `speed` 的三种口径（配速 / m/s / 滤波值） |
| [FIX-A4-SINGLE-POINT-SOURCE.md](fix/FIX-A4-SINGLE-POINT-SOURCE.md) | 自检与上传共用同一份点位数据 |
| [FIX-A5-QUEUE-NUM.md](fix/FIX-A5-QUEUE-NUM.md) | `queueNum` 阶梯分档规则 |
| [FIX-B-DATADIR-ISOLATION.md](fix/FIX-B-DATADIR-ISOLATION.md) | 数据目录隔离，测试不触碰真实 `$HOME` |
| [FIX-B-PARSE-COORD.md](fix/FIX-B-PARSE-COORD.md) | 坐标字段解析（`gLat`/`gLng` 与占位哨兵） |
| [FIX-SAMPLE-RATE.md](fix/FIX-SAMPLE-RATE.md) | 上报节奏改为 5 秒等时间采样 |
| [FIXED-POINT-PARITY.md](fix/FIXED-POINT-PARITY.md) | 必到点字段对齐 |
| [SEGMENT-JSON-PARITY.md](fix/SEGMENT-JSON-PARITY.md) | `segmentJson` 分段对齐 |
| [SEGMENT-AVGSTEP-RECHECK.md](fix/SEGMENT-AVGSTEP-RECHECK.md) | `segment_json.avgStep` 语义复核（段步数与步频区分，issue #12） |
| [FIXED-POINT-MATCH.md](fix/FIXED-POINT-MATCH.md) | 必到点匹配结果类型、`PACE_FIXED_STRICT` 与证据边界（issue #11） |
| [STARTUP-WINDOW-PARITY.md](fix/STARTUP-WINDOW-PARITY.md) | 起步窗口（GPS 未锁定期）对齐 |

## 观测与排查笔记（`notes/` 与 `docs/`）

| 文件 | 内容 |
|---|---|
| [TYPE9-NOTES.md](notes/TYPE9-NOTES.md) | `type=9` 规则观测笔记 |
| [OBS-FORMAT.md](notes/OBS-FORMAT.md) | OBS 明细对象的 10 个键、gzip→base64 层级与未覆盖项（issue #13） |
| [TEST-ISOLATION.md](notes/TEST-ISOLATION.md) | 测试隔离方案说明 |
| [TRAJECTORY-DISPLAY.md](notes/TRAJECTORY-DISPLAY.md) | App 轨迹展示的取数路径 |
| [FRIDADUMP-7420-CHECK.md](notes/FRIDADUMP-7420-CHECK.md) | 第三方 7.4.20 脱壳包（Inverx）对照：签名链路逐字节核实、`goalId="null"` 机理、`more`/`isFixed` 证据冲突与包内盲区 |
| [CROSSCHECK.md](notes/CROSSCHECK.md) | 跨记录自检：连续天数、起跑时刻集中度、里程离散度与轨迹重合 |
| [trajectory-status.html](trajectory-status.html) | 轨迹显示状态静态自测页 |

## 文档归档说明（与 Releases 的分工）

GitHub Releases 仅存放面向使用者的版本变更说明与升级指引，其内容不进入 Git 工作树，无法通过 `git grep`、`git blame` 或切换历史 tag 复核。`docs/` 下的文档属于实现依据，代码注释直接按路径引用（例如 `AUDIT-round.md` 被引用 19 处），因此必须随仓库保留，避免注释失效。
