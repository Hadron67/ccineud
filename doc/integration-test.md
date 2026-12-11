# 集成测试框架（ccineud-main）

本文描述 `ccineud-main` 的服务端集成测试框架：测试从哪条边界进入、harness 由什么组成、一次 tick 的可见性延迟，以及四个套件（冒烟、地形传输、编辑、仿真）的用例目录。

## 范围

- 被测对象：`ccineud-main` 的 `Game::main_loop` 与它驱动的全部成员（时钟、工作区、会话、文件请求）。
- 边界：平台侧用假 `Host`，前端侧用协议消息。测试只从这两处观察：出站帧、文件请求、关闭连接，以及 `ClientToServer`/`ServerToClient` 的编解码。workspace 不导出任何给测试用的 accessor。
- 不测：`ccineud-render` 的副本应用与 UI、`ccineud-lib` 的平台实现、wasm 构建、真实文件系统与网络。
- 位置：现阶段放在 `ccineud-main/tests/`。`doc/implementations.md` 里的 `ccineud-testkit` 是目标归宿，但它还依赖尚不存在的 `ccineud-lib`；本 harness 只依赖 main/common/util 的公开 API，`ccineud-testkit` 加入后整体搬过去即可，用例不变。

## 状态

`ccineud-main` 与 `ccineud-common` 仍是代码框架，产品代码大量为 `todo!()`。因此本框架也按代码框架交付：

- harness（`FakeHost`、`Harness`、`Client`、`Inbox`）是**实现**：它是纯记账与协议编解码，不依赖任何待实现的产品逻辑；
- 四个套件里的每个用例是**声明**：函数体为 `todo!()`，文档注释给出编号、前置与断言，与仓库里既有的框架测试写法一致。

因此现在运行 `cargo test -p ccineud-main` 会以 panic 失败，这是预期状态；产品代码逐项落地后，把用例体填上即可转为验收。`cargo check -p ccineud-main --tests` 与 `cargo test -p ccineud-main --no-run` 必须保持通过。

## Tick 模型与可见性延迟

`Harness::tick(events)` 只做一件事：把这一批事件交给 `Game::main_loop`，然后收集本 tick 的出站字节。其余方法都是一次事件批次的语法糖。tick 内顺序固定为 `clock → workspace → connections`，由此得到测试必须遵守的延迟：

| 动作 | 事件批次 | 结果何时可见 |
|:--|:--|:--|
| 连接 | `Connected` | 同 tick 创建会话，状态 `AwaitingHello` |
| 握手 | `Message(Hello)` | 同 tick 末尾 flush：`Welcome` + `ContentCatalog` |
| 命令 | `Message(Command)` | 本 tick 末连接层发布 intent；下一 tick workspace 应用并排队回复，下一 tick 末 flush。因此 `deliver` 之后再 `idle_tick()` 才能取回复 |
| 打开文件 | `Message(OpenDocument)` | intent 慢一 tick；workspace 在其 tick 里排读请求，组合根 publish 给 host；完成事件到达的 tick 内解码并插入，随后回复 |
| 保存 | `Message(Save)` | intent 慢一 tick；workspace 在其 tick 里编码并排写请求；完成事件到达的 tick 内回答 `Saved` |
| 文件完成 | `FileRead`/`FileWritten` | 同 tick 处理；未知请求 id 被丢弃 |
| 时钟 | `Clock` | 同 tick 更新 `TickInfo`；running 文档每 tick 推进 `steps_per_tick` 个标称步 |
| 断开 | `Disconnected` | workspace 先丢弃该连接的在途打开，连接层回收会话 |

帧的字节流按线上格式拆分：小端 `u32` 长度前缀 + 载荷；harness 用 `ccineud_util::packet::Splitter` 拆包后解码为 `ServerToClient`。

## Harness 结构

| 类型 | 职责 |
|:--|:--|
| `FakeHost` | 平台：内存文件表、待完成读写请求、关闭记录、出站帧；`fail_writes` 注入写失败；`complete_pending` 生成完成事件；`sent_total` 保留完整出站字节流用于逐字节比较 |
| `Harness<'a>` | 组合根：持有 `Game<'a, BuiltinProvider>` 与 `FakeHost`，提供 tick 原语（`tick`/`idle_tick`/`clock_tick`/`run_ticks`/`complete_files`）、会话脚本（`connect`/`connect_ready`/`disconnect`/`deliver`/`shutdown`）、会话上限（`set_limits`）、协议动作（`hello`/`ping`/`new_document`/`edit`/`simulate`/`request_frame`/`save`/`open`/`close_document`）、内容查询（`element`/`line`/`placement`） |
| `Client` | 连接句柄；`ConnectionId` 由 harness 依序分配，main 只把它当键 |
| `Inbox` | 一个连接自上次 `take` 以来收到的消息：按请求 id 取 `applied`/`partially_applied`/`rejected`/`saved`/`open_failed`，取 `new_document`、`closed`、`fatal`、`pong`、`catalog`，并按文档过滤 `deltas`/`world_updates`/`metas`/`sims`/`frames` |

`ServerToClient` 没有值相等（含行为包与浮点），所以 `Inbox` 提供借用视图而不是整体比较；`WorldUpdate`、`Frame`、`DocumentDelta` 可整体比较。

### 使用形态

```rust
use ccineud_common::proto::element::WorldUpdateRequest;
use ccineud_main::content::BuiltinProvider;

use harness::{Harness, ELEMENT_BUS, PACK, PRESET_FLAT};

let mut provider = BuiltinProvider::new();
let mut h = Harness::new(&mut provider);

let a = h.connect_ready();
let doc = h.new_document(a, PACK, Some(PRESET_FLAT));

let (transform, schematic) = h.placement(0);
let request = h.edit(
    a,
    doc,
    vec![WorldUpdateRequest::NewElement {
        proto: h.element(ELEMENT_BUS),
        transform,
        schematic,
        name: None,
        params: Vec::new(),
    }],
);
h.idle_tick();

let inbox = h.take(a);
let applied = inbox.applied(request).expect("the element is created");
assert_eq!(applied.created.len(), 1);
```

（示例是意图说明；`todo!()` 未实现前它不会通过。）

## 用例目录

编号在测试函数上方的文档注释里重复出现，便于从代码回到本表。

### 冒烟（`tests/smoke.rs`）

| 编号 | 用例 | 断言 |
|:--|:--|:--|
| SMK-1 | `game_loads_the_builtin_pack_and_starts_empty` | 内建包加载成功、默认预设 `preset.flat`、workspace 为空；空 tick 无出站帧、无文件请求 |
| SMK-2 | `the_handshake_sends_welcome_and_the_content_catalog` | 同 tick 依次 `Welcome`、`ContentCatalog`；空 workspace 无 `NewDocument`；会话 ready |
| SMK-3 | `a_protocol_version_mismatch_closes_the_session` | `Fatal` + 关闭一次；无目录、无快照 |
| SMK-4 | `a_command_before_hello_is_fatal` | 相位错误只关闭该会话 |
| SMK-5 | `a_malformed_frame_is_fatal_for_that_session_only` | 坏帧只影响该会话；另一会话仍可下命令 |
| SMK-6 | `an_oversized_inbound_frame_is_fatal` | 超过 `max_packet_bytes` 的入站帧 → `Fatal`，不撑大缓冲 |
| SMK-7 | `ping_is_answered_with_pong` | nonce 原样回显；不占 `RequestId`、不标脏 |
| SMK-8 | `an_idle_tick_sends_nothing` | 静默后空 tick 无帧、无 `Fatal`、无文件请求 |
| SMK-9 | `a_late_session_receives_the_whole_snapshot` | `NewDocument`（terrain/sim/title/path/dirty）+ 重放流；无 `CommandResult`、无编辑历史 |
| SMK-10 | `shutdown_closes_every_session_and_drops_pending_requests` | 每条连接关闭一次、outbox 多刷一次、在途请求丢弃 |
| SMK-11 | `identical_event_scripts_produce_identical_bytes` | 同脚本两套 harness 出站字节逐字节相同 |

### 地形传输（`tests/terrain.rs`）

| 编号 | 用例 | 断言 |
|:--|:--|:--|
| TER-1 | `a_new_document_carries_the_preset_terrain` | `preset.flat`：10 m tile、`(0,0)` `16×16`、全 state 0；`NewDocument` 先于任何帧 |
| TER-2 | `tile_edits_are_validated_and_echoed` | 区域内改水 → `Applied` + `SetTiles` 回声；随后可出帧 |
| TER-3 | `a_tile_outside_every_region_is_rejected` | `Terrain(NoTerrain)`，无更新；迟到会话仍见旧地形 |
| TER-4 | `an_unknown_tile_state_is_rejected` | 未声明 state → `Terrain(UnknownTile)`，cell 不变 |
| TER-5 | `a_batch_of_tile_edits_is_atomic` | 一批含非法项 → 整批拒绝，合法项也不落盘 |
| TER-6 | `terrain_regions_can_be_added_and_removed_at_runtime` | 增删区域各得 `Applied` + 对应更新；删不存在 origin → `Rejected` |
| TER-7 | `invalid_terrain_regions_are_rejected` | 重叠区域、含未声明 state 的区域都被拒绝 |
| TER-8 | `a_late_session_receives_the_edited_terrain` | 迟到会话的 `NewDocument.terrain` 是改后地形；重放不重复 tile |
| TER-9 | `terrain_survives_a_save_and_reopen` | 保存字节重开后 tile、区域、cell 一致，时间为存档值 |

### 编辑（`tests/edit.rs`）

| 编号 | 用例 | 断言 |
|:--|:--|:--|
| EDT-1 | `new_document_allocates_an_identity_and_initial_metadata` | 回复 `DocId`；标题/无路径/`dirty=false`/初始 `SimState`；`DocId` 不复用 |
| EDT-2 | `an_element_is_created_and_echoed_with_its_identity` | `Applied` + `CreatedObject`；`NewElement` 含 proto/transform/schematic；下一批可引用 |
| EDT-3 | `element_parameters_and_names_are_edited` | 改名、改参数被回声；越界 index/类型不符被拒绝且无更新 |
| EDT-4 | `the_first_edit_marks_the_document_dirty_once` | 两次编辑只产生一次 false→true `Meta`；保存清 `dirty` |
| EDT-5 | `a_request_list_stops_at_its_first_failure` | `PartiallyApplied{failed_request}`；前缀已广播且 `created` 只含前缀 |
| EDT-6 | `a_request_list_cannot_refer_to_objects_it_creates` | 同批新对象不可互引，接线必须第二轮 |
| EDT-7 | `connecting_two_ports_creates_a_shared_net` | `NewNet` + `Connect`（或合并形式）；重复连接幂等 |
| EDT-8 | `a_line_is_created_complete_between_two_elements` | `CreatedObject` + 单条 `NewLine` 含两端/waypoint/参数/路线/分组 |
| EDT-9 | `an_element_in_use_cannot_be_removed` | 有线路时拒绝；删线后成功并把 `Disconnect`/`DeleteNet` 镜像出去 |
| EDT-10 | `unknown_and_stale_identities_are_rejected` | 未分配与已删除身份都 `UnknownIdentity`，无更新 |
| EDT-11 | `line_groups_group_and_ungroup_lines` | 建组/改名/归组/删组的更新齐全；删组不删线 |
| EDT-12 | `closing_a_document_broadcasts_close_and_retires_its_identity` | 广播 `CloseDocument`；旧 `DocId` 后续命令被拒；新文档新身份 |
| EDT-13 | `a_save_is_answered_once_and_the_bytes_round_trip` | 一次 `Saved{ok}`；`Meta` 带路径并清脏；就地保存；从未写过时 `ok=false` |
| EDT-14 | `a_corrupt_or_missing_file_fails_the_open` | `NotFound`/坏 magic/版本不符 → `OpenFailed`，不插入半解码文档 |

### 仿真（`tests/simulation.rs`）

| 编号 | 用例 | 断言 |
|:--|:--|:--|
| SIM-1 | `a_new_document_is_paused_and_produces_a_first_frame` | `SimState` 初始值；首帧 `time=0`；列数按外部端口/线路 2 端，每端 6 个有限值 |
| SIM-2 | `run_advances_steps_per_tick_per_tick` | 每 tick 前进 `1/target_tps`；每 tick 一帧，`frame.time` 与镜像时间一致且单调 |
| SIM-3 | `a_tick_without_a_clock_event_does_not_advance` | 无 `Clock` 事件不推进、不出帧 |
| SIM-4 | `pause_stops_the_document_and_keeps_the_state` | `Paused` 保留时间；后续 tick 静默；`Run` 从该时间续跑 |
| SIM-5 | `step_advances_a_paused_document_by_the_requested_time` | `0.5 s` = 5 tick × 10 × 0.01 s；余量留在 pending；时间到 0.5 |
| SIM-6 | `cancel_step_discards_the_unconsumed_time` | 取消后剩余时间不再执行 |
| SIM-7 | `simulation_commands_are_rejected_in_the_wrong_phase` | 错误相位与 `0`/负/`NaN`/`inf` 全部拒绝，状态不变 |
| SIM-8 | `start_time_of_day_is_validated_and_mirrored` | `[0,86400)` 内接受并镜像；越界拒绝；跨零点回绕 |
| SIM-9 | `simulation_progress_does_not_mark_the_document_dirty` | 运行/暂停/步进/设时刻都不产生脏标记 |
| SIM-10 | `two_ready_sessions_receive_the_same_frames` | 两会话同 tick 收到相同的 `Frame` 序列，广播按连接 id 升序 |

## 与首版验收场景的对应

`doc/features.md`「首版验收场景」的 1–6 条对应关系：

1. 新建文档并选地形预设 → SMK-9、TER-1。
2. 放置发电机/母线/负荷与线路、接线、调整示意坐标 → EDT-2/3/6/7/8/11。
3. 断路器 `closed` 投切与诊断 → EDT-3；诊断消息与 `Faulted` 恢复见下节待补。
4. 起始时刻、暂停/继续、按时间步进与取消、带时间和端子值的帧 → SIM-1…9。
5. 保存、关闭、重开 → EDT-12/13/14、TER-9。
6. 一组编辑的顺序应用、失败即停止、前缀保留、身份回填、两轮往返 → EDT-5/6。

## 不覆盖与待补

- `Faulted` 恢复与 `Diagnostics` 消息：需要 core 能稳定复现的故障夹具。当前内建内容（母线、断路器、负荷、发电机、一条架空线）只能构造合法电路，等 core 诊断/内容补齐后补 SIM-11 与相应编辑用例。
- 出站 outbox 溢出与单条消息超限（`OutboxOverflow`/`OutboxTooLarge`）：入站超限由 SMK-6 覆盖，出站路径等 `PacketLimits` 有可构造的大消息后再补。
- 内容重载（`Game::reload_content`）的成功替换、失败回滚与目录广播。
- 大文档快照分片、批量请求互引：见 `doc/todo.md`，协议当前明确不支持。
- 性能与分配：由 `ccineud-core/tests/alloc_hot_path.rs`、`alloc_profile.rs` 覆盖；本框架只测行为。
- 帧的渲染应用、UI 状态、wasm 与多线程平台：不在本工作区。

## 运行方式

```sh
cargo check -p ccineud-main --tests          # harness 与套件必须编译
cargo test -p ccineud-main --no-run          # 四个测试目标都能构建
cargo test -p ccineud-main --test smoke      # 产品代码落地后逐个套件转绿
```

当前 `cargo test` 会以 `todo!()` panic 失败，这是代码框架阶段的预期结果，不是回归。
