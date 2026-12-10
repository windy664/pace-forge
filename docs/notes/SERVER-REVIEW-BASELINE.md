# 服务端审核判定基线（取证汇总）

> 来源：`windy664/pace-forge` 分支 `docs/notes/REVIEW-BASELINE-2026-11-30.md`
> （4 个提交，`40b10fa`…`e25fe3a`，未提 PR）。这里按本仓库口径重写，
> 只保留**可复现的事实**与它们对代码的影响，不搬运原文。

## 一句话结论

服务端对提交的判定里，唯一会翻车的是 **`type=0「运动数据有问题」`**——它对原始上报
轨迹做黑盒反作弊；点位顺序、距离、时间、步频、配速这五项即使全 PASS，也可能被
`type=0` 单独判死。

## 已知事实

### 1. `free` 模式的直线穿场会吃 `type=0`

- 被标记的 2 条记录（rrid 1371568189 / 1367213418）失败项都是 `type=0`，
  其余五项 PASS。
- 这两条都走 `free` 轨迹模式——在打卡点之间**直线穿场**，地图上是一串尖刺。
- 改用操场样条环（`stadium`）后提交的第一条（rrid 1380439984，3.0km / 18.3min）
  六项全 PASS，无 `type=0`、无扣量。
- **对本仓库的含义**：#90 那种"按数组序穿点导致轨迹自交成 8 字"的形状，本质
  就是尖刺，属于同一类风险。PR#91 的「按空间顺序绕圈」不只是好看，是降这一条
  的风险。

### 2. 判定跟着「服务端下发的规则集」走，不是跟代码版本走

| 场景 | 规则集 | 结果 |
|---|---|---|
| 11-17 / 11-21 | 只有 `type=9`（按顺序通过所有点位） | 2/2 被标记 |
| 11-22 起 | `type=2` 必经点 + `type=3` 至少 2 个普通点 | 5/5 干净（4 条已过完整窗口） |

同一个镜像（0.1.5）在 11-21 产出「可疑」、11-22 产出「正常」，中间没有任何配置
变化 ⇒ **别把"代码版本升级"当成合规性的保证**。

### 3. `cheatlist` 的「假清白」

正确的查法：body 里必须带 `unid`，host 必须是 discovery。

```bash
POST /api/v78/cheat/cheatlist
{"pageNum":1,"pageSize":20,"unid":"<unid>"}      host = discovery
```

漏 `unid`（或 host 写成 run）时，服务端认不出人，返回 `{"self":null,"list":[]}`
——和「真的没有记录」长得一模一样。

**本仓库的处置**：`src/api/cheat.rs` 原本 host 已对、body 也带 `unid`，但登录态
取不到 `unid` 时会传 `0`，仍会踩这个坑。已改为：拿不到 `unid` 时 `identity_known
= false`，无论响应是什么一律判 `Unknown`，不再可能报「暂未发现违规记录」。

### 4. 提交时全绿 ≠ 事后判定

- 11-17 / 11-21 两条提交当下都是 `status=0 / isCheat=0`，4~7 天后才翻面。
- 翻面后 `appealStatus=4`（申诉被驳回）、`canAppeal=0`，**不可逆**。
- 所以本地自检全绿只能读作"当下没有可判的错"，不能读作"这条稳了"。复查窗口
  是提交后第 4~7 天。

### 5. `PACE_IGNORE_CHEAT_FLAG` 默认 false 是对的

账号已被标记时，提交前的闸门直接拦。这是有意的：**"提交成功"不等于"没被标记"**，
要越过它必须显式打开。

## 复现命令

```bash
# 逐条裁定
POST /api/v70320/runnings/get_one_record  {"rrid":<id>}   host = run
# 真正的记录在 data.data（外面还包了一层 data）

# 名单自查
POST /api/v78/cheat/cheatlist  {"pageNum":1,"pageSize":20,"unid":"<unid>"}  host = discovery
```

## 我们据此改了什么

1. `cheat.rs`：`unid` 缺失 ⇒ `Unknown`（见上 §3），新增测试
   `unknown_identity_is_never_reported_clean`。
2. 控制台加固（取自 `Lvaxy-dup/pace-forge` 的同批改动，非本文档内容）：
   无口令模式校验 `Host` 防 DNS Rebinding、口令失败按来源限流、静态响应加
   `nosniff` / `X-Frame-Options` / CSP。
3. 未采纳：`free` 模式本身没有删除（有学校就是自由跑），但已知它会吃 `type=0`；
   默认仍不静默切模式。
