# keyStats 数据库架构对比分析

> 对比对象：`debugtheworldbot/keyStats`（macOS Swift + Windows C# + Node 同步服务端）
> 本方：`key_monitor`（Rust，SQLite 本地 + 可选 MongoDB 云端，单二进制）
> 结论先行：单机单设备场景下我们的 schema 够用；**一旦启用多设备同步，`revision` 缺失是真实正确性 bug**；**E2E 每记录都跑 PBKDF2 是最大性能隐患**，缓存派生密钥即可解决。

---

## 1. keyStats 的存储架构（三层）

| 层 | 介质 | 粒度 / 模型 | 说明 |
|----|------|------------|------|
| 本地 | 每设备每"天"一个 JSON 文件 | `DailyStats`（per-day bucket） | `StatsModels.swift` / `DailyStats.cs` 直接 `Codable` 序列化落盘 |
| 同步服务端 | SQLite（生产可能为 Postgres） | 事件溯源（append-only `history_changes`） | `services/sync-worker/migrations/*.sql` |
| 同步契约 | JSON Schema（`contracts/sync/v1`） | `CoreDaySnapshotV1`（明文载荷）+ `EncryptedSyncRecordV1`（密文记录） | 客户端加密后才传输 |

服务端核心表：
- `vaults`：`id, recovery_auth_hash, created_at, deleted_at, changes_pruned_through` —— 多设备分组 + 恢复码 + 裁剪游标
- `devices`：完整设备身份与同步状态（`token_hash, revoked_at, last_sync_at, sync_utc_day, sync_count, current_record_id, current_revision, current_nonce/ciphertext/tag/ciphertext_hash, last_idempotency_*`）
- `history_changes`：事件溯源主体（`cursor AUTOINCREMENT, vault_id, device_id, record_id, revision, tombstone, payload_pruned, nonce, tag, ciphertext_hash, ciphertext_size, r2_key, r2_entry_index, created_at`），`UNIQUE(vault_id, record_id, revision)`
- `pairing_sessions`：设备配对 / 恢复流程
- `rate_limits`：服务端限流

并发安全：`0003` 用 **BEFORE INSERT 触发器**强制 `revision` 单调递增（`RAISE(ABORT, 'history revision is not newer')`），保证多设备并发不会静默覆盖。

---

## 2. Schema 字段对照表

| 维度 | keyStats | 我们（key_monitor） | 差距 |
|------|----------|---------------------|------|
| 主键粒度 | `(vault_id, record_id, revision)` 事件溯源 | SQLite: `PRIMARY KEY(date, key)`；Mongo secure: `(device_id, date)` 覆盖写 | 我们无 revision，多设备并发 last-write-wins 会丢数 |
| 按键总数 | `keyPresses: Int64` 单独存 | 由 `SUM(count)` 现算 | 等价（我们省存储） |
| 逐键计数 | `keyPressCounts: {canonicalKey: Int64}`，**最多 512 键/天，键名 ≤64 UTF-8 字节，无控制字符** | `key TEXT, count INTEGER`，**任意字符串，无规范化** | 我们无键规范化 → "Enter"/"Return"/"KEY_ENTER" 碎片成多行，既涨存储又稀释热力图 |
| 鼠标按键 | `left/right/middle/sideBack/sideForward` 结构化字段 | 作为通用 key（如 `mouse_left`） | 我们无结构化，但能采到 |
| 鼠标移动距离 | `mouseDistance: Double`（米） | **无** | 缺 |
| 滚轮距离 | `scrollDistance: Double` | 仅方向键名（`mouse_scroll_up/down`） | 缺量化距离 |
| 峰值 KPS/CPS | `peakKPS / peakCPS`（当日 1s 滑窗峰值） | **无** | 缺（需在采集端维护滑窗） |
| 按应用统计 | `appStats: {app: AppStats}` | **无** | 缺（需前台窗口/应用识别，OS 集成大） |
| 时间分桶 | 仅 per-day，**无 per-hour / 会话 / 活跃时长** | 仅 per-day | 两边都没存子天级序列 |
| 派生聚合 | `activeDays, mostActiveWeekday, maxDaily*, firstDate/lastDate` | 现算 | 等价 |
| E2E 密文格式 | `nonce(96bit) + ciphertext + tag(128bit) + ciphertextHash=SHA256(nonce‖ct‖tag)`，**密钥由 vault key 一次派生复用，记录内无 salt** | `base64(salt[16] ‖ nonce[12] ‖ tag[16] ‖ ciphertext)`，**每记录 PBKDF2(10万) 重派生** | 我们每记录重算 KDF，年同步 = 365 次 PBKDF2；且缺 ciphertextHash |
| 完整性 / 幂等 | `ciphertextHash` + `last_idempotency_key/hash` | 仅 GCM tag | 我们无篡改外证据、无幂等键 |
| 软删 / 历史 | `tombstone, payload_pruned, deleted_at, changes_pruned_through` 全量保留可审计 | 覆盖写，无历史 | 我们不可回放/不可审计 |
| 设备身份 / 恢复 | `vaults + devices + pairing_sessions`（恢复码、配对、吊销） | 仅 `.device_id` 文件里一个 `dev-xxxxxxxx` 字符串 | 我们无多设备治理 |

---

## 3. 我们缺的字段（按价值排序）

1. **`revision`（乐观并发）** —— 多设备同步正确性核心缺口。当前 Mongo secure 是 `(device_id, date)` 覆盖写，两设备同日并发改会静默丢一方数据。
2. **结构化鼠标字段** `left/right/middle/sideBack/sideForward` + `mouseDistance` + `scrollDistance` —— 当前鼠标键当通用 key，丢结构、无法做"移动距离/滚轮里程"可视化。
3. **`peakKPS` / `peakCPS`** —— 当日峰值速率，采集端 1s 滑窗即可得。
4. **`appStats`（按应用）** —— 需前台窗口识别，集成成本最高但信息量最大。
5. **键规范化 + 512 上限** —— 防碎片、控存储、提升热力图准确性（直接复用 keyStats `SyncKeyCanonicalizer` 思路）。
6. **`ciphertextHash` + 幂等键** —— 完整性外证据 + 重试安全。
7. **`vault + 恢复码 + 设备配对`** —— 若真要做"跨设备安全共享"才需要；个人单机用 passphrase 足够。
8. **append-only 历史 / 软删** —— 同步冲突解决与审计用；单机本地属过度设计。

---

## 4. 性能与存储

**写入/查询：**
- 我们 SQLite 用 flat `(date, key, count)`，重打字者 ~100 行/天、~3.6 万行/年。`get_daily_totals` 的 `GROUP BY date` 走 `(date, key)` 索引前缀，效率 OK。
- keyStats 本地用嵌套 JSON（1 文件/天），比 flat 行更省存储；但聚合需解析每天 JSON。我们选 flat 是为了聚合查询快，合理。

**规模（年增量，个人使用）：**
- 我们 SQLite flat：~3 MB/年（行 + 索引）；Mongo secure：1 doc/天 ~ 同等量级。
- keyStats 本地：~365 文件/年，每文件 2–8 KB，~1–3 MB/年。两者同量级，**无需担心存储**。

**关键性能隐患（重点）：**
- 我们的 E2E 每条记录都 `PBKDF2(passphrase, salt, 100_000)` 重新派生 AES 密钥。一年 365 天 = 365 次 10 万次迭代 PBKDF2，同步/恢复时明显卡顿。
- keyStats 一次派生 vault key 后复用，记录内不带 salt。
- **建议（零 schema 改动、高 ROI）：后端初始化时派生一次密钥并缓存**，所有加解密复用，年同步成本从 365 次 PBKDF2 降至 1 次。

**存储开销细节：**
- 我们 wire format 固定开销 `salt16 + nonce12 + tag16 = 44B`，base64 后 ~59B/记录；对日级 blob（1–2 KB）可忽略。
- 真正会涨存储的是**键未规范化导致的碎片行**，应尽早加 canonicalizer + 上限。

---

## 5. 可借鉴的落地建议（按 ROI 排序）

| 优先级 | 动作 | 改动量 | 收益 |
|--------|------|--------|------|
| 🔴 高 | E2E 派生密钥**缓存**（init 时算一次复用） | 低（改 `crypto.rs`/`mongodb.rs`） | 消除每记录 PBKDF2，同步提速 ~365× |
| 🔴 高 | **键规范化 + 512 上限**（canonicalizer 复用 keyStats 思路） | 中 | 控存储、防碎片、准热力图 |
| 🔴 高 | Mongo secure 加 `revision: i64`，写入前校验 `revision > existing`（缺则 ABORT） | 中 | 修多设备静默丢数 |
| 🟡 中 | 结构化鼠标字段 + `mouseDistance/scrollDistance/peakKPS/peakCPS` | 中 | 解锁移动里程、峰值速率可视化 |
| 🟡 中 | wire format 加 `ciphertextHash`（SHA256(nonce‖ct‖tag)） | 低 | 完整性外证据 + 幂等重试 |
| ⚪ 可选 | `vault + 恢复码 + 设备配对` | 高 | 仅当要做跨设备安全共享 |
| ⚪ 可选 | `appStats`（前台窗口识别） | 高 | 按应用维度统计 |

---

## 6. 结论

- 我们的 schema 对**单机单设备**完全够用，且 flat 行利于聚合查询。
- 一旦启用**多设备同步**，`revision` 缺失是真实 bug，必须补；否则并发改同一天会静默丢数据。
- **性能上 PBKDF2-per-record 是头号隐患**，缓存派生密钥即可解决，无需改 schema。
- **存储规模两边同量级（年 MB 级）**，无需担心；但键规范化应尽早加，防碎片与准确性稀释。
- keyStats 的 vault/恢复码/配对/事件溯源历史属于"多设备安全共享 + 审计"重武器，个人单机场景暂不必照搬。
