# 7.4.30 脱壳比对结论（2026-12-11）

> 来源：第三方只读逆向资料（被动 `/proc/<pid>/mem` carve，dex 头完整、字符串未加密），
> 只取结论，反编译产物不入库。
> 对应说明文档：`协议分析-7.4.30.md`；配套盐表 `getSecretKey-salts.json`。

## 一句话

**7.4.30（versionCode 413）与 7.4.21 的计分跑提交协议零变化**：字段集合、组装顺序、
签名算法、原生盐全一致，差异只有混淆名重排（每次构建都会变）。

## 坐实的事实

### 签名

- `signature = MD5(sortIgnoreCase(k=v&…) + getSecretKey(5))`，先滤掉 null 值与
  `signature` 键；`originalSign` 是同一批字段按自然序（区分大小写）拼的明文。
- 两处一起设：`HttpUtil.signRunRecord` 先 `OooO0Oo(map)` 写 `originalSign`、
  再 `OooO0oO(map)` 写 `signature`，最后 gson(`serializeNulls`) 序列化整个实体。
- `signRunRecord(entity, false)` 走 `z=false`，签名域里**不含** `roomId`（31 字段）。
- `libswsport.so` 与 7.4.21 的 SHA-256 相同，`getSecretKey(5)` 原样有效：
  `2slhe02lsfiwowlcixisla_sls-_slaor`。盐表里 0–6 共 7 个值，签名只用得到 5。

### 实体字段类型（`UploadFormatEntity`，47 字段）

- `uid` / `selectedUnid` / `policy` 是 **`int`**，报文里是数字字面量。
  我们此前一路按字符串发（`"uid":"123"`），能被服务端接受，但和真机不是同一种类型；
  现在已改成数字，签名串的十进制文本不变（`String.valueOf(int)` 与原来逐字相同）。
- `more` 在类里是 **字段初始化 `= true`**，正常运行路径没有 setter 覆盖；
  这与 JustLikeCheese fork 那份 7.4.20 证据一致，之前的「两说」可以收口。
- `goalId` 是 `Integer`，null 时签名侧仍出现 `goalId=null`（`String.valueOf((Object)null)`）。

### `segmentJson` 恒为空串

`CreditRunPIml.getSportRecord()` 调的是 3 参重载
`setSegmentJson(json, unqualifiedRate, openTimeInterval)`，方法体最后一行**无条件**
`this.segmentJson = ""`（7.4.30 第 485 行）。所以上传 body 里 `segmentJson` 永远是 `""`，
不是空数组、也不是真实分段 JSON。OBS 里那份 `segment_json` 是另一条路（本地存数据）。

### `useMobilityTools` / `status` 的本地算法

同一方法里先算「未达标段」：

- `intervalStepModel == 1`：命中 `is256`，或命中 `is131017` 且
  `avgSpeed < speedStandard/60` → 未达标
- 其它：`!isValid && !is512 && !is65536` → 未达标

再判 `(int)(未达标数 / 总段数 * 100.0f) >= unqualifiedRate && openTimeInterval`：

- 成立 → `useMobilityTools = 1`，并把 `status` 置 1
- 否则 → `useMobilityTools = 0`，`status` 保留全局运行状态

注意两个边角：

1. 百分比是**先除后转 int**（截断），1/25 算 4%，不是四舍五入。
2. `unqualifiedRate == 0` 且 `openTimeInterval == true` 时，`0 >= 0` 成立，
   真机即使一条未达标段都没有，也会发 `useMobilityTools=1 / status=1`。

第 2 条是目前唯一「我们固定发 0/0，真机会发 1/1」的场景。`unqualifiedRate` /
`openTimeInterval` 来自本地 `SportRecord`（学校跑步规则），现有 `runModePolicy` 解析
里没有这两个键，所以先记为观察项，不做公式化。

## 对 pace-forge 的改动

- `SubmitBodyWire.uid` / `selected_unid` / `policy` 由 `String` 改为 `i64`
  （`crates/pace-forge-protocol/src/wire.rs`），组装侧统一走 `entity_int()`：
  `uid`/`policy` 非数字直接报错，`selectedUnid` 空串按 0（未选学校时服务端也是 0）。
  签名串与改前逐字相同。
- 自检 / 预览用的占位身份由 `"probe"` / `"preview"` 换成全数字假号，避免走真机 `int`
  口径后触发上面那条报错。
- 新增断言：`uid` / `selectedUnid` / `policy` 在报文里必须是 JSON 数字，
  且签名串里必须出现对应的十进制文本。
