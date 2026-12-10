# Artemis 标题交互：原生驱动模型（设计笔记）

2026-12-08。基线 `fork-main-integration` HEAD `5707a656`。只读证据：`launcher.exe`
反汇编（RVA 均指 PE 映像内偏移，`adis.py` 读，从不执行）与仓外解出的
`system/first.iet`、`system/ui.asb`、`system/adv/mainloop.lua`、`system/ui/title.lua`、
`system/ui/button.lua`、`system/adv/keyconfig.lua`、`system/csv_android.tbl`。素材副本留在
a local residue directory，游戏目录全程只读。

本篇只回答一个问题：`system/first.iet` 的 `*title` 块在 `[stop]`（第 55 行）之后，
原生引擎靠什么驱动标题画面、输入与「开始」。它冻结了适配器下一批的改动面。

## 1. 帧驱动：一个 tick 函数，脚本状态分派

引擎的每帧推进是**同一个函数** `0x14f510`（下称 tick）。tick 里与脚本有关的三段：

| 位置 | 动作 | 证据 |
| --- | --- | --- |
| `0x14f644..0x14f67a` | 遍历 `[engine+0x8c]..[engine+0x90]` 的 0x20 字节登记项，逐项 `call [ecx+4]` | 0x14f654..0x14f668 |
| `0x14f68c` | 触发 `onEnterFrame`（`[engine+0x3970]` 槽） | 0x14f68c..0x14f6e3 |
| `0x14f807..0x14f812` | `eax = [engine+0xb60]`（脚本状态），`cmp eax, 0xe`，`jmp [eax*4+0x551080]` | 0x14f807..0x14f812 |

状态跳表 `0x151080` 共 15 项（状态 0..14）：

| 状态 | 目标 |
| --- | --- |
| 0 | `0x14f819`（唯一进队列的入口） |
| 1, 3, 4 | `0x14fc16` |
| 2 | `0x1509e9` |
| 5/6/7/8 | `0x150aa8`/`0x150b80`/`0x150ce5`/`0x150d78` |
| 9..13 | `0x1503bb` |
| 14 | `0x14f7c5`（退出） |

**队列只在状态 0 被消费。** `0x14f819` 读队列长度 `[engine+0xb1c]`，非零就跳
`0x14fb57`；全函数只有这一处 `jne 0x54fb57`，即状态 1/3/4… 都不取队列。

## 2. 队列的形状与消费顺序

队列在 `engine+0xb0c`（`_Map` 风格的三字头，元素 0x40 字节，一元素一块）：
`+0xb10` `_Map`、`+0xb14` `_Mapsize`、`+0xb18` `_Myoff`、`+0xb1c` `_Mysize`。

`0x14fb57..0x14fbe6` 是**先取队首、再执行**：

1. `0x14fb57..0x14fb82` 取 `_Map[(_Mapsize-1) & _Myoff]` 指向的元素，复制 0x40 字节到
   栈上局部 `[ebp-0x6c]`；
2. `0x14fb8e..0x14fba8` 用同一索引对队首元素调一次虚函数（`push 0` + `call [eax]`，
   析构形态）；
3. `0x14fbaa..0x14fbbf` 做 `pop_front`：`--_Mysize`，归零则 `_Myoff = 0`，否则
   `++_Myoff`；
4. `0x14fbc5..0x14fbd7` 把局部复制体推入栈（`sub esp,0x40`）并以 `push 0`、
   `ecx = engine` 调 `0x154e70`——**和 `e:tag` 用的是同一个原生标签派发器**；
5. `0x14fbeb` 重新读状态，`jmp 0x54f7fa` 回到状态分派。

因为第 5 步回到分派而不是回到取流，**一次 tick 内队列被清空后才轮到脚本流前进一项**。
适配器把队列挂在 `[wt]` 后面（`vm.rs` `step` 的 `if self.waiting`），形状相近，触发点不同。
〔勘误 2026-12-08：该触发点已按本节替换，现为取流项前的循环头清空，见 §10.1。〕

## 3. `e:tag` 与 `e:enqueueTag` 是两个动作

luabind 登记链在 `0x1bc0d4..`（`push 体; push 名` 成对，名串取自 `.rdata`）：

| 名 | 名串 RVA | 体 RVA | 体做什么 |
| --- | --- | --- | --- |
| `tag` | `0x3d8468` | `0x1c0620` | 表转标签（`0x1c0665 call 0x1c0760`），成功后 `ecx=[edi+0x20]`（engine）、`push 0`、`0x1c0691 call 0x154e70` —— **立即派发** |
| `enqueueTag` | `0x3e1768` | `0x1c06c0` | 同样转换，成功后 `ecx = engine + 0xb0c`、`0x1c072b call 0x17ef40` —— **入队** |

`0x17ef40` 是 deque 的 `push_back`（`[ebx+0x10]` 与 `[ebx+8]` 比较后 `call 0x1839b0`
取新块）。派发器 `0x154e70` 的入口闸门：`[tag+0x20]==0` → `0x1557d3`；`[engine+0x33d4]==0`
→ `0x15550e`；第二实参（`e:tag` 与队列都是 `push 0`）非零 → `0x15550e`；标签名首字节
`0x0b`（编译器内部跳转标记）→ `0x15550e`。

框架侧的 `eq` 不是派发器字段，只是 `tag()` 助手的转辙器
（`system/adv/func.lua:4-6`：`if p.eq then e:enqueueTag(p) else e:tag(p) end`）。

**适配器把两者合并了**：`bindings.rs` 的 `"tag" | "enqueueTag" => self.enqueue(...)`
（第 989 行）让 `e:tag` 也入队。这是本批的根因 D1。

## 4. `[stop]` 是什么

原生 `stop` 处理器 `0x157690`：

- `0x1576b8..0x1576fc`：按 `[engine+0x24]/+0x25/+0x26` 与 `[engine+0x33d0]` 选一条路径，
  对层集合调 `[edi+0xe4]`（隐藏窗口层集合 `+0x3450` 或 `+0x3544`）；
- `0x157715..0x157726`：`eax = [engine+0xb60]`；`cmp eax,0xd`（13）则跳过；
  否则 `[engine+0xb64] = eax`（记前值），`[engine+0xb60] = 3`；
- `0x157730..0x157743`：`[engine+8]` 的 `vtable+0x18(0)`，再 `0x15773c call 0x1434f0`
  （调试跳读闸门）；
- `0x157770`：`[engine+0x3421]` 非零则 `0x15777f call 0x145d20(0,0)`；
- **不碰 `engine+0xb0c` 队列，也不清空它。**

状态 3 的 tick 路径 `0x14fc16` 因此不取队列。所以「脚本停在 `[stop]`」的语义是：
**流停了，队列留着，帧还在走，输入还在收**。

## 5. 标题画面怎么被组装起来

`system/first.iet` 的 `*title` 块（第 51–57 行）：

```
*title
[loading off logo]
[lydel id="2"]
[calllua function="title_init"]
[stop]
```

`title_init`（`system/ui/title.lua:4-66`）在 `[calllua]` 里做四件事：

1. `csvbtn3("ttl1", "500", csv.ui_title)`（`title.lua:31`）建按钮层集合；
2. `scr.uifunc = 'ttl1'`、`title_page()`（`title.lua:32-33`）切普通/おまけ两页；
3. `flg.ui = {}`、`setonpush_ui(true)`（`title.lua:36-37`）装键盘/手柄推入；
4. `e:tag{"var", name="t.bgm"}` 与 `e:tag{"jump", file="system/ui.asb",
   label="title1_next"}`（`title.lua:52-66`；`title1_next` 只在
   `titlepage or conf.sysani == 0` 分支，`android` 走 `title_android`，其余走
   `title_windows`——实跑取后者，见 §10.3）。

第 4 步是 `e:tag`，**原生在其内部立即派发**：`jump` 处理器（`0x1577a0`）读 `label`
与 `file`，经 `0x1579f7 call 0x144a30`（`0x144a99 call 0x154360` 定位标签）把脚本游标
搬到 `system/ui.asb` 的 `title1_next`。于是 `first.iet` 第 55 行的 `[stop]` **不是下一条**。

`ui.asb` 侧（`asb_dump.py` 的项号）：

| 项 | 内容 | 源行 |
| --- | --- | --- |
| 226 | `*title1_next` | 323 |
| 227 | `calllua title_button` | 327 |
| 228 | `bgm file="$t.bgm"` | 329 |
| 229 | `uitrans 0="$t.time"` | 333 |
| 230 | `*title1_next2` | 336 |
| 231 | `calllua title_cursor` | 337 |
| 232 | `allkeyon` | 338 |
| 233 | `stop` | 338 |

即**标题画面的稳态就是再一个 `[stop]`**：按钮已建、按键已放（`allkeyon` 只是
`allkeystop = nil`，`system/adv/system.lua:173`），等输入。

## 6. 输入与按钮

`csvbtn3` 给每个按钮层挂一条 `lyevent`（`system/ui/button.lua:100`）：

```lua
lyevent{ id=(id..p.id..'.0'), click="btn_click", over="btn_over", out="btn_out",
         name=(name), key=(k) }
```

`lyevent` 是原生标签（名串 RVA `0x3d8690`，7 字节；事件名块在 `0x3deb54`..`0x3deb80`：
`click`/`rollover`/`rollout`/`dragin`/`drag`/`dragout`，另有 `penetration` `0x3deb88`、
`enable` `0x3deb94`、`disable` `0x3deb9c`），处理器 RVA `0x16a460` 已定位、
"层命中→回调"的泵未定位（❓ 见 §9，进展见 §10.5）。键盘侧另有
`setonpush`：`keyconfig.lua:382-391` 把注册改写成
`e:tag{"setonpush", key=…, handler="calllua", ["function"]="setonpush_calllua", …}`，
原生 `setonpush` 处理器在 `0x1708b0`，泵到 `setonpush_calllua`（`keyconfig.lua:85`）。

命中后链路（全是 Lua）：

`btn_click(e, param)`（`button.lua:166-198`）→ `getBtnInfo(btn.cursor).exec` →
`call_lua(param, p.exec)`。标题的每个按钮都把 `exec` 填成同一个名字
（`system/csv_android.tbl:588-598`，`csv.ui_title`：`bt_start` = 层 `500.bt.2`、
矩形 `339,628,136,66`、`exec="title_click"`；`bt_load`/`bt_config`/`bt_extra`/
`bt_cg`/`bt_event`/`bt_music`/`bt_back`/`bt_info` 同）。另有 `exit` 行
`com="key"`、`key="EXIT"`、`exec="title_exitcheck"`。

`title_click`（`title.lua:122-153`）按 `btn.cursor` 分派，`bt_start` 走
`title_start(1)`。

## 7. 开始路径

`title_start(no)`（`title.lua:291-309`）：

```lua
flg.gamestart = no
titlepage = nil
se_start()
allkeyoff()          -- allkeystop = true
delbtn('ttl1')       -- 删按钮层集合
bgm_stop(e, {})
local file = game.path.ui.."manual99"
tag{"var", name="t.manual", data=(file)}
tag{"jump", file="system/ui.asb", label="game_start"}
```

`ui.asb` 的 `game_start`（项 234–245）：

| 项 | 内容 | 源行 |
| --- | --- | --- |
| 235 | `sestop id="901" time="1500"` | 350 |
| 236–240 | `lydel` id = 1 / 500 / 600 / ui / titlecache | 352–356 |
| 241 | `lyc id="1" file=":bg/white"` | 357 |
| 242 | `uitrans 0="1000"` | 358 |
| 243 | `wait time="1000"` | 360 |
| 244 | `reset2` | 376 |
| 245 | `stop` | 377 |

`reset2`（`title.lua:313-357`）清空脚本栈到 `first.iet *top`、清 `scr`/`extra`、
`vartable_init()`、`reset_backlog()`、`key_reset()`、`sv.delpoint()`、`adv_flagreset()`、
删 `lydel id="1"`/`"titlecache"`、铺白 `startmask`、`allkeyon()`，然后
`readScriptStart(init.start_script)` 进正篇。

所以「开始」之后不是同一条流继续，而是 `reset2` 重建整条脚本栈再进 `.ast`。

## 8. 这个模型对适配器的判定

| 编号 | 现状 | 原生 | 后果 |
| --- | --- | --- | --- |
| D1 | `bindings.rs:989` 把 `tag` 与 `enqueueTag` 同一处理，都入队 | `tag` 立即派发（`0x1c0691` → `0x154e70`），`enqueueTag` 入队（`0x1c072b`） | `title_init` 里 `e:tag{"jump", …}` 留在队列；`first.iet:55` 的 `[stop]` 先执行，`halted` 成为终态，标题脚本永不进入 |
| D2 | 队列只在 `[wt]` 之后消费（`step` 的 `if self.waiting`） | 队列在状态 0 的 tick 里**先于脚本流**清空（`0x14f819` → `0x14fb57` → `0x14f7fa`） | 没有 `[wt]` 的段落里排队的标签永远不动 |
| D3 | `[stop]` 之后 `step` 立刻返回 `Halted` 并永不前进 | 状态 3 只是"流停"：tick 继续、输入继续、后续 `e:tag{jump}` 能把游标搬走 | 标题画面与开始按钮无入口 |

D1 与 D2 的**可观测差异只有一处**：`e:tag` 在 Lua 调用**内部**生效（原生），还是
在该 Lua 项返回后、下一条流项之前生效（适配器可行方案）。差别只在
"Lua 函数在 `e:tag` 之后继续读游标"这种写法；零售语料里 `e:tag{"jump"}` 都写在
函数末尾（`title.lua:56`、`title.lua:308`），故按后者落地并把偏差记在此处。

### 第一步（最小闭环）范围

落地 D2 的触发点：`step` 每次取流项**之前**先把队列清空（一项一项派发，受 `budget`
约束），把 `[wt]` 从"触发器"降为"一个普通等待"。这一条就能让 `title_init` 的
`jump` 在 `[stop]` 之前生效，停点从 `title:34:halted` 前进到 `ui.asb` 的
`title1_next2`（项 233，源行 338）。
〔勘误 2026-12-08：实跑落在 `title_windows`（`title_init` 的 else 分支），停点是
`title_windows:38` 的 `lytween` Open 行，不是 `title1_next2`——见 §10.3。〕

同一步必须顺带处理 `csvbtn3` 的 `lyevent`：队列一旦真的清空，`lyevent` 会被派发，
而 `host_map` 现在把它记为 `Route::Open("native editor model not established")`
（`host_map.rs:279`），会按名失败。原生 `lyevent` 只做登记（同 `setEventHandler` 的
形态：登记不回调），登记面 = 层 id + `click`/`over`/`out`/`drag`/`name`/`key`，
事件词汇为 `click`/`rollover`/`rollout`/`dragin`/`drag`/`dragout`/`penetration`/
`enable`/`disable`（`0x3deb53` 起）。

## 9. 待证（❓）

1. **状态 3 的复位点**：脚本停在 `[stop]` 时，按钮侧 `e:tag{"jump"}` 之后谁把
   `[engine+0xb60]` 从 3 写回 0。候选：状态写手 `0x1558a0`（输入路径会用到）、
   状态 3 尾巴的 `0x155d90`（`0x14fc54` 之后）、`0x154e70` 的某条闸门分支。
   未定位前"点开始能进正篇"只是脚本侧可读、引擎侧未证。
2. **`lyevent` 处理器 RVA**：名串与属性词汇已定位，处理器体与"层命中→`click` 名
   回调"的泵未定位。
3. **`over`/`out` 属性名**：`csvbtn3` 传 `over`/`out`，而词汇块里是
   `rollover`/`rollout`。两者是不同命名空间（属性名 vs 事件类型）还是别名，
   未证。
4. **`call_lua(param, name)`**：`button.lua:192` 调用的助手在
   `system/adv/func.lua`（本批未解出该文件），它把 `exec` 名字交给
   `e:tag{"calllua"}` 还是直接调 Lua 全局未证。

## 10. 落地记录（batch 8，2026-12-08）

本节记 §1–§9 落地后的实际代码位置与实测结果；基线为 `fork-main-integration`
`8dd10e64`（代码+测试）。§2 末段所记的 `if self.waiting` 触发点已被勘误。

### 10.1 代码位置

| 面 | 位置 | 做什么 |
| --- | --- | --- |
| 队列先行 | `crates/crysirror-artemis/src/vm.rs:1406` | 每轮取流项前先清空 `engine+0xb0c`（`0x14f819` → `0x14fb57` → `0x14f7fa`），一项一项派发，受 `budget` 约束 |
| `[wt]` | `vm.rs:1478`（`tag.name == "wt"` 臂）、`vm.rs:1513` `next_item_is_wait` | `[wt]` 只保留帧让出（`VmYield::WaitUntil`）；清空让位给它，维持"每帧一次 yield"。原生 `[wt]` 是 `wait` 无谓词形态（状态 4），排在清空之后；适配器让它先花掉这一帧，排队项在此后的下一帧、后随流项之前运行 |
| `[stop]` 后仍在帧 | `vm.rs:1368` | `halted` 的返回移到 `fire_event`（`0x14f68c`）/`drain_host_requests`/`poll_audio`/`poll_fonts` 之后：状态 3 只停流，不停 tick |
| 状态 3 不取队列 | `vm.rs:1392` | 流内 `[stop]` 之后仍按原生"状态 3 不取队列"停住，队列留着 |

### 10.2 测试钉住

- `artemis_queued_tag_runs_before_the_next_stream_item`（`tests/vm.rs:4603`）：排队的
  `var` 在下一流项读到时已生效（对照 `tag` 体 `0x1c0620` → `0x1c0691` 立即派发，
  `enqueueTag` `0x1c06c0` → `0x1c072b` 入队）。
- `artemis_jump_queued_from_a_call_outruns_the_following_stop`（`tests/vm.rs:4634`）：
  `calllua` 里的 `e:tag{"jump"}` 使游标先移走，旧文件的 `[stop]` 不再执行（原生
  `jump` `0x1577a0` → `0x1579f7` → `0x144a30`）。
- `test_vm_handled_tags_dispatch_to_host_services`：框架 `system/init.lua` 的
  `e:tag{"seplay"}` 在首帧循环头派发，`queued:0`，随后落到 `[@]` 点击等待。

### 10.3 实测停点

`ARTEMIS_CENSUS_GAME=<game dir> cargo test -p crysirror-artemis
--release`（`8dd10e64`，2026-12-08）的 `test_real_boot_passes_if_gate` 原文：

```
boot_passed_if=title_windows:38:error:queued tag (label `title_windows`, item 748): native tag `lytween` is Open: tween model has no shared mapping yet
```

即：`title_init` 的 `jump` 现在生效，流离开 `system/first.iet` 的 `*title` 进入
`system/ui.asb` 的标题容器（`title_init` 的 else 分支，`system/ui/title.lua:55-66`；
`game.os` 取原生系统查询的答案 `windows`，`bindings.rs:982`/`host_map.rs:877`），
在派发第 748 个排队标签（`origin` 记作 `queued tag`，序号来自 `Machine::queued_index`）
时停在 `lytween`——`SATD-artemis-layer-and-tween` 的既有 Open 行，
不是本批引入的失败。上一批的停点是 `title:34:halted`（`SATD-artemis-queued-tag-attribute-vocabulary`
batch 7 记录），已经被越过。

### 10.4 标题交互的实际状态：未交互

本轮只跑 boot 探针，**没有驱动任何输入**，探针的 `HostServices` 不产生按键/点击：

- 点击路径要 `lyevent` 登记之后的命中泵（层命中 → 把存下的标签交给 `0x154e70`）才
  会到 `btn_clickex`，该泵未建模（`SATD-artemis-event-callbacks`）；
- 键盘路径要 `setonpush` 记录的泵，同样未建模；
- 因此点「开始」不会走 `title_click` → `title_start(1)`（`title.lua:122-153`,
  `291-309`）。"能进正篇"仍是 §9 ❓1 的脚本侧可读、引擎侧未证。

标题层是否已画出来：本轮无截图，不作断言；可确认的是流已停在标题容器内的 `lytween`，
容器尚未走完，稳态 `[stop]`（`ui.asb` 项 233）未到达。

### 10.5 §9 待证的进展

- ❓1（状态 3 的复位点）仍开放；§10.1 只证明 tick 在状态 3 继续跑，未定位写回 0 的手。
- ❓2 已定位处理器：`lyevent` 体 RVA `0x16a460`（名串 `0x3d8690`，绑定点 `0x14ad41`
  `mov edx,0x56a460`）。体只推四个属性名——`id` `0x3de38c`、`type` `0x3de37c`、
  `mode` `0x3de2b0`、`penetration` `0x3deb88`——`type` 过六个名字
  `0x3deb54..0x3deb80`；它先把 0x40 字节标签整体复制（`0x16aa71` 预留、`0x5510c0`
  取标签），再把事件发布到层对象 vtable `+0x80`（`0x16a9b7`）。`mode` 有四值：
  `init` `0x3de518`、`reset` `0x3d8538`、`enable` `0x3deb94`、`disable` `0x3deb9c`。
  命中→`calllua` 的泵仍未定位。
- ❓3 已解：`over`/`out` 是 Lua 包装器 `lyevent(param)` 的输入键
  （`system/adv/keyconfig.lua:442-498`，`system/adv/func.lua:487-520`），标签上的
  `type` 才写 `rollover`/`rollout`。包装器把 `tcopy(param)` 交出去
  （`system/adv/func.lua:211-217`），输入键原样进标签，故两者并存于同一标签。
- ❓4 已解：`call_lua(p, com)`（`system/adv/system.lua:221-226`）写
  `p[1]="calllua"`、`p["function"]=com` 后调 `tag(p)`（`system/adv/func.lua:4-6`，
  `p.eq` 决定 `e:tag` 或 `e:enqueueTag`），不直接调 Lua 全局。

## 11. 落地记录（batch 9，2026-12-08）

本节记 `lytween`/`lytweendel` 与命中泵落地后的代码位置、测试钉住与实测停点。基线
`fork-main-integration` `b786bb7a`，代码+测试提交 `7dee121b`（残片编译绿）、
`c7645951`（`p.eq` 布尔文本化的断言面）与本批末的 tween 词表/位置键提交。

### 11.1 代码位置

| 面 | 位置 | 做什么 |
| --- | --- | --- |
| `lytween` 记录 | `crates/crysirror-artemis/src/vm.rs:2567` `begin_tween`（handler `0x16c600`） | `param` 过六个字面量（`0x7d8060`/`0x7d8008`/`0x7d8010`/`0x7d8110`/`0x7d8118`/`0x7d8068`）；`from`/`to` 用 `atof`（`0x6c879f`）；`time` 缺省回落 `msec`，两者与 `delay` 用 `atoi`（`0x6cbcef`）；曲线只建无 shaping 与 `easeout_quad` |
| 词表 | `vm.rs:610` `TWEEN_ATTRIBUTES` | 折叠三元组 `param`/`from`/`to` 加包装器留下的源键（`x`/`y`/`alpha`/`rotate`/`xscale`/`yscale`/`zoom`），源键作 transport 不读 |
| 帧推进 | `vm.rs:2652` `advance_tweens` | 每帧先于 `onEnterFrame` 采样（帧表 `0x14f644`），每个采样按原生 completion 合成一条 `lyprop` 派发（字面量 `0x16e969`），故写表、染色与 `PutVisual` 走 `lyprop` 同一条路 |
| `lytweendel` | `vm.rs:2639` `end_tweens`（handler `0x16eb50`） | 按层 id 移除记录，属性保留最后采样值 |
| 命中泵 | `vm.rs:2704` `pump_input` | 悬停变化发 `rollout` 再 `rollover`；按下发 `click`；同一帧的按键按 `host_map::KEY_BINDINGS` 发 `setonpush` 记录。层事件排在按键之前，依据框架自身的两道闸门（`system/ui/button.lua:159-172` 写 `flg.btnclick`，`system/adv/keyconfig.lua:147-151` 无它则拒） |
| 命中框 | `vm.rs:2829` `hit_test`、`vm.rs:2870` `layer_rect` | 候选取 `clip` 的宽高、原点取该层或最近祖先的 `left`/`top`（`csvbtn3` 把按钮画在父节点上，`system/ui/button.lua:63`）；最上层按 `z` 再按 id |
| 派发 | `vm.rs:2748` `fire_layer_event`、`vm.rs:2768` `fire_key_push` | 存下的标签整体交给 `calllua` 体（`0x158080`：只读 `function`，表作实参） |
| 位置键 | `vm.rs:393` `Tag::only` | 纯数字键与 `eq` 同为 transport：框架助手把位置值折进具名字段却把位置键留在表里（`wait()` 的 `p["0"]`→`p.time`，`system/adv/func.lua:450-453`），容器记录直接写这个形态（`ui.asb` 第 769 项 `wait 0="2000"`） |

### 11.2 测试钉住

- `artemis_lytween_advances_the_layer_property_over_time`（`tests/vm.rs:4777`）：线性补间在
  500 ms 步进下采到中点 `128`，染色日志出现 `PutVisual.tint:Color([255, 255, 255, 128])`，
  终点落在 `255` 且记录被回收。
- `artemis_lytween_accepts_the_retail_record_shape`（`tests/vm.rs:4840`）：零售形态
  `alpha="0,255"` 与折叠三元组并存时仍起动画、仍到中点。
- `artemis_lytweendel_stops_the_animation`（`tests/vm.rs:4876`）：`lytweendel` 后属性停在
  末值而不是走到 `to`。
- `artemis_lytween_refuses_an_unestablished_shape`（`tests/vm.rs:4924`）：未知 `param`、未建
  曲线、非数字 `from`、`loop="1"` 四种形态各自具名失败。
- `artemis_layer_click_fires_the_registered_handler`（`tests/vm.rs:4978`）：框内按出发 `click`
  并跑起 Lua 处理器；框外按下不发。
- `artemis_key_push_fires_the_setonpush_record`（`tests/vm.rs:5042`）：注册键 13 按下跑起记录，
  未注册键不发。

### 11.3 实测停点（四轮，同一命令）

命令与取值：

```
ARTEMIS_CENSUS_GAME=<game dir> \
  cargo test -p crysirror-artemis --release -- --nocapture
```

逐轮原文（`boot_passed_if`）：

```
batch 8（8dd10e64）:
title_windows:38:error:queued tag (label `title_windows`, item 748): native tag `lytween` is Open: tween model has no shared mapping yet

batch 9，词表未含源键:
title_windows:38:error:queued tag (label `title_windows`, item 748): tag `lytween`: attribute alpha="0,255" is outside the accepted vocabulary ["id", "param", "from", "to", "time", "msec", "delay", "ease", "sys", "event"]

batch 9，位置键未作 transport:
title_windows:54:error:queued tag (label `title_windows`, item 769): tag `wait`: attribute 0="2000" is outside the accepted vocabulary ["input", "se", "time", "video", "scenario"]

batch 9，末态:
title1_next:86:error:system/ui.asb:333 (label `title1_next`, item 86): Lua handler `tags.uitrans` failed: [string "system/extend/image_bg.lua"]:57: attempt to compare number with nil
```

读法：第一轮到第二轮是映射建成但零售记录带源键；第二轮 `lytween` 放行 21 项，停在
框架自己留下的位置键 `p["0"]`；第三轮流离开 `title_windows`，位置写进了 `title1_next`。
末轮整 crate 结果 `135 passed; 0 failed`（`tests/vm.rs` 80 项，含 14 个 gated 探针）。
第四轮停点不是本批引入的失败，是 `uitrans` 的下一份契约（`image_bg.lua:57` 拿到的
`time` 为 nil，容器写的是位置键）。

### 11.4 标题交互的实际状态：仍未交互

- `lytween`/`lytweendel` 已放行：boot 从 `title_windows` 第 748 项走到该容器末段
  （第 769 项的 2000 ms 等待之后），并进入 `title1_next`。
- **未达 `title_click`**：探针的 `HostServices` 不产生按键与点击
  （`Default::default()`），且 `title1_next` 自身先停在 `uitrans`。因此
  `title_click` → `title_start(1)`（`system/ui/title.lua:122-153`、`291-309`）仍未触达。
- **title 是否可点：未证**。命中泵本身有合成证据（11.2 的两项），但真实数据上还没跑到
  标题容器的稳态 `[stop]`，也就没有"点开始进正篇"的真实观测。§9 ❓1（状态 3 的复位点）
  仍开放。

### 11.5 §9 待证的进展

- ❓2（`lyevent` 命中→`calllua` 的泵）已建模到可运行：命中框、悬停/按下事件、`setonpush`
  键泵，见 11.1。仍未定位的只剩原生那棵树的走查本身（`clip`/`dragarea` 形状、穿透、
  兄弟次序），所以 `hit_test` 是泵的模型而不是原生实现的复刻（`SATD-artemis-event-callbacks`）。
- ❓1、❓3、❓4 状态不变（❓3/❓4 已在 10.5 解）。

## 12. 落地记录（batch 10，2026-12-08）

本节记 `uitrans` 契约与它暴露的两个面：属性 `$` 替换的作用域，和标题 BGM 的音频记录。
基线 `fork-main-integration` `7df69ae3`（batch 9 末）。

### 12.1 `uitrans` 的契约

失败项是 `system/ui.asb:333`（`asb_dump` 项 229）：

```
[229] uitrans (line 333) 0="$t.time"
```

标签只有一个位置键 `0`，值是变量表达式。链路全在 Lua：`uitrans` 不在原生标签表里
（`host_map::native_tag` 无此行），故按 `tags.<name>` 派发——`tags.uitrans(e,p)`
（`system/adv/system.lua:265`）→ `uitrans(p)`
（`system/extend/image_sys.lua:125-130`）：

```lua
p.fade = conf.sysani == 0 and 0 or p.fade or p["0"] or init.ui_fade
p.sys  = true
trans(p)
```

`trans(p)`（`...:16-41`）取 `time = p.time or p.fade or "bg_fade"`、过
`time = init[time] or time`，再 `checkDashTime(time)`；`checkDashTime`
（`system/extend/image_bg.lua:54-61`）的 `tn(time)` 落在第 57 行 `if r > 0 and c > 1`
的 `r` 上。所以 `time` 只来自位置键或 `init.ui_fade`（`system/csv_android.tbl:166`
＝ `250`）。

`t.time` 由 `title_init` 写：`title.lua:55` 写 `init.ui_fade`（`title1_next` 分支），
`title.lua:62` 写 `"0"`（`title_windows` 分支）。实跑取后者（§10.3），故本机真实值是
`"0"`，替换后 `uitrans` 走**瞬时**切换，与零售一致。

### 12.2 nil 的根因：属性没有过 `$` 替换

原生在派发器里对**每个标签的每个属性值**做替换（0x15550e 取属性表、0x155520 逐项、
0x155531 数前导 `$`、0x15558c 取子串、0x155618 调变量管理器访问器 0x13eaa0、
0x155634 回写；0x1556dc 回到 0x155520 直到表走完，之后 0x1556eb 才解析 handler），
`e:tag`（0x1c0691）与队列项（0x14fbd7）都进 0x154e70，故两条路径同一遍。

适配器只在 `if`/`elseif` 里调 `eval_attribute`（`vm.rs` 旧 2020 行），别的标签的值原样
进 Lua。探针（新锚）取值：

```
without the pass: seen = "$t.time|nil;"     -- tostring(p["0"]) .. "|" .. tostring(tonumber(p["0"]))
with the pass:    seen = "250|250;300|300;"
```

即 `tonumber("$t.time")` 为 nil，正是 `image_bg.lua:57` 的 `r`。

### 12.3 代码位置

| 面 | 位置 | 做什么 |
| --- | --- | --- |
| 替换 | `crates/crysirror-artemis/src/vm.rs` `Machine::expand_attributes` | 派发前对整张属性表做 `crate::expr::substitute`；具名值与 `.iet` 的裸词（位置参数）同一遍；答案先收集再回写，因为错误上下文借用标签 |
| 触发点 | `vm.rs` `Machine::run_tag` 入口 | 先替换再分流，`tags.<name>` 过滤器与原生体看到同一份答案；流项与队列项共用 |
| `if`/`elseif` | `vm.rs` `"if" \| "elseif"` 臂 | 删掉臂内第二次 `eval_attribute`：原生只做一遍，重复替换会再解一层 `$$` 的答案 |

替换失败（未确立的运算符等）沿用 `SATD-artemis-estimate-expression` 的具名拒绝，
上下文仍是 `tag `<name>`: attribute expression `<value>``。

### 12.4 测试钉住

- `artemis_dollar_substitution_reaches_every_attribute`（`tests/vm.rs`）：`var` 写
  `t.time=250` 后，`[uitrans 0="$t.time"]` 的 `p["0"]` 是 `250` 且 `tonumber` 得 250；
  随后的 `[uitrans 0="300"]` 原样，两句合一断言 `250|250;300|300;`。
- `artemis_attribute_substitution_reuses_the_estimate_language`（`tests/vm.rs`）：
  `[uitrans 0="$a == 0"]` 在非 `if` 标签上同样以 `operator `==` is Open` 失败，证明
  表达式语言是派发器的一层而不是 `estimate` 的私有物。

### 12.5 实测停点

`ARTEMIS_CENSUS_GAME=<game dir> cargo test -p crysirror-artemis
--release --`（2026-12-08，`137 passed; 0 failed`，`tests/vm.rs` 82 项含 14 个 gated
探针）的 `boot_passed_if` 原文：

```
boot_passed_if=title_windows:36:error:queued tag (label `title_windows`, item 747): tag `splay`: attribute gain="1000" is outside the accepted vocabulary ["file", "loop", "vol"]
```

读法：上一批的 `uitrans` 不再是停点（替换把 `t.time="0"` 送进 `p["0"]`），但**停点比
上一批靠前**：上一批已越过 item 747/748 并停在 `title1_next:86` 的 `uitrans`，本批停在
`title_windows` 的 item 747。原因是
`title_windows` 自己的 `bgm file="$t.bgm"`（`system/ui.asb:264`）现在真的解析出
`t.bgm`（`title.lua:53` 写 `init.title_bgm`），于是零售 `bgm_play`
（`system/media/bgm.lua:21-39`）走到 `e:tag{"splay", …, gain=(sound_gain(...))}`。
`splay` 的原生字段是 `file`/`loop`/`gain`/`pan`/`buffer`（handler 0x173bd0），适配器的
`vol` 不是它的字段——这是 `SATD-artemis-audio-record`，`span`（`bgm.lua:39`，
`Route::Open`）紧随其后。**音频记录不过，标题链到不了 `uitrans` 的下一代停点。**

### 12.6 标题交互的实际状态：仍未交互

- 本轮只跑 boot 探针，`HostServices` 不产生按键/点击（`Default::default()`），
  `title_click` → `title_start(1)`（`title.lua:122-153`、`291-309`）仍未触达。
- **title 是否可点：未证**。本批把墙从 `uitrans` 挪到音频记录，标题容器仍未走到稳态
  `[stop]`（`ui.asb` 项 233）。§9 ❓1（状态 3 的复位点）仍开放。

## 13. 落地记录（batch 11，2026-12-08）

### 13.1 原生契约：`splay` 与 `span`

`splay`（handler RVA 0x173bd0，`push 0x7d89c0`@0x14c370、`mov edx, 0x573bd0`@0x14c39a）
只读六个字段，字段名由 `push` 的字面量确定：`loop`(0x7d8a60)、`buffer`(0x7d5470)、
`file`(0x7d8a68)、`gain`(0x7ded60)、`pan`(0x7ded68)、`time`(0x7de434)。没有 `vol`。

| 字段 | 原生读法 | 单位与缺省 |
| --- | --- | --- |
| `file` | 0x582730 取值 → 装载器 0x614230 | 包内名；未命中走 Shift-JIS「ファイルは見つからないか、対応形式です。」（0x7dea24，0x556a10） |
| `loop` | 有值后按文本与 `"0"` 比较（0x4aa770 / 0x7d7f1c） | 缺省即循环；只有精确文本 `"0"` 关循环，其它文本仍循环 |
| `gain` | `atoi`(0x6cbcef) → 0x53d080 | 0..1000 千分比，1000=unity，即 `sound_gain` 的值域（`system/media/sound.lua:125-133`）；缺省保留装载默认 |
| `pan` | `atoi` → 0x53d210 | -1000..1000，0 居中，即 `sound_pan` 的值域（`...:99-122`）；缺省保留居中 |
| `buffer` | `atoi` → 0x614230 第三参 | 整数，缺省 0；装载器内部用法未隔离 |
| `time` | `atoi` → 播放调用 0x6146c0 第三参 | 毫秒，缺省 0；起播淡入时长 |

`gain`/`pan` 只在键存在时下发给声音对象（0x53d080/0x53d210），缺键即装载默认值。
0x6146c0 的第四参是循环字节，0x174291 的尾段在 handler 第三参字节为 0 时把它写进
窗口对象 `[engine+0x74]+0x44`。调试跳过单元 `[engine+0x33d0]` 最先判（0x173d47），
置位时任何声音装载都不发生。

`span`（RVA 0x174f30，`push 0x7d89f4`@0x14c5d4、`mov edx, 0x574f30`@0x14c5f5）读
`time`(0x7de434) 与 `pan`(0x7ded68)，对上一次 `splay` 存在 `[engine+0x3958]` 的句柄
调用同一个 0x53d210，`time` 作淡入时长。`pan` 取值前没有存在性判断，缺键等于
`atoi("")=0`，即硬左；适配器要求该键而不是复制这个默认。

`seplay`（RVA 0x175280）读同一组 `loop`/`buffer`/`file`/`gain` 之外还读 `id`(0x7de38c)
与 `skippable`(0x7ded6c)，无 `pan` 无 `time` 字面量——零售包装 `system/media/sound.lua:91`
传的 `time` 是运输字段。`voice`（RVA 0x176de0）以同一张表转调 `seplay`（0x576e17）。
`sfadein`（RVA 0x174490）携带完整 `splay` 记录，但淡变族仍停在曲线语义上。

### 13.2 映射到共享音频

- `gain/1000` → `AudioParameters.gain`（共享混音器按线性幅度乘样本，1=unity）；
  `(pan+1000)/2000` → `AudioParameters.pan`（0..1，0.5 居中）；`loop` → `looping`；
  `time` → `fade_ms`。
- `span` → `AudioRequest::SetPan { channel: BGM, pan, fade_ms: time }`。共享 `SetPan`
  对没有在播声音的通道是空操作，所以早于发布到达的 pan 挂在该 pending 记录上，
  发布就绪后再提交，保持原生「先播后 pan」的顺序。
- `buffer`、`seplay` 的 `id`/`skippable` 无共享对应物：`buffer` 接受并记 debug 日志，
  `id`/`skippable` 留在词汇表之外按名拒绝（`SATD-artemis-audio-record`）。

### 13.3 代码位置

- `crates/crysirror-artemis/src/vm.rs`：`play_audio`（每标签词汇表）、`pan_audio`
  （`span`）、`sound_gain`/`sound_pan` 换算、`Stage::Pan` 与 `PendingAudio::deferred_pan`。
- `crates/crysirror-artemis/src/host_map.rs`：`SPLAY_HANDLER`/`SPLAY_ATTRIBUTES`、
  `SEPLAY_HANDLER`/`SEPLAY_ATTRIBUTES`、`SPAN_HANDLER`/`SPAN_ATTRIBUTES`；`span` 行
  改为 `Route::Audio`；淡变族理由改为「fade curve and fade-record semantics not
  established」（音量单位已由本批确定）。

### 13.4 测试钉住（`tests/vm.rs`）

- `test_vm_splay_record_maps_gain_pan_loop_and_fade`：`gain=1000 pan=-1000 loop=0
  time=250` 发布为 `gain=1.000 pan=0.000 loop=false fade=250`。
- `test_vm_splay_record_defaults_to_unity_centre_loop_and_no_fade`：缺省为
  unity/居中/循环/无淡入；`loop="00"` 不是 `"0"`，仍循环。
- `test_vm_span_defers_pan_until_the_splay_voice_is_live`：`span pan=500 time=100`
  在 `PlayResource` 之后提交为 `SetPan.0.pan=0.750.fade=100`。
- `test_vm_sound_records_refuse_foreign_and_out_of_range_fields`：`vol=80` 按名出词汇表，
  `gain=1001`、`pan=-1001` 按名越界，`span` 缺 `pan` 按名拒绝，`seplay id=3` 按名拒绝。
- 四条新测连续运行 10 次均 `4 passed; 0 failed`。

### 13.5 实测停点

`ARTEMIS_CENSUS_GAME=<game dir> cargo test -p crysirror-artemis
--release --`（2026-12-08，`141 passed; 0 failed`，`tests/vm.rs` 86 项含 14 个 gated
探针）的 `boot_passed_if` 原文：

```
boot_passed_if=title1_next2:90:halted
```

读法：第 12.5 节的 `title_windows:36`（item 747）不再是停点，且**停点后移**到
`title1_next2:90` 的自然 `[stop]`（`halted`）。音频记录不再是标题链的墙；`bgm_play`
的 `splay`/`span` 成对通过，标题流跑到自身结尾。

### 13.6 标题交互的实际状态：仍未交互

- 本轮仍只跑 boot 探针，`HostServices` 不产生按键/点击，`title_click` →
  `title_start(1)` 未触达；标题画面是否可点仍未证。
- 遗留：`sfade`/`sfadein`/`sfadeout`/`sxfade`/`sefade*` 与 `sepan` 仍 Open；
  `splay` 的 `buffer` 语义未隔离；`seplay` 的 `id`/`skippable` 无共享对应物。
- §9 ❓1（状态 3 的复位点）仍开放。

## 14. 落地记录（batch 12，2026-12-08）

本节记命中泵的模型从「有合成证据」到「真实数据上走完点击链」，以及它暴露的两条
音频记录。基线 `fork-main-integration` `7b48fabb`，代码+测试提交 `375353ac`。

### 14.1 泵的模型：一帧内五段

模型链：输入帧 → 命中区 → `lyevent` click → `setonpush` → `title_click`。
每一段都有代码位置与原生证据：

| 段 | 位置 | 依据 |
| --- | --- | --- |
| 输入 | `vm.rs:2864` `pump_input`，由 `step` 在取流项之前调用 | 原生 tick 每帧先跑事件登记项与 `onEnterFrame`（0x14f644..0x14f6e3），再分派脚本状态（0x14f807） |
| 命中区 | `vm.rs:3006` `hit_test`；矩形 `vm.rs:3083` `layer_rect` | `csvbtn3` 把按钮画在父节点上（`500.bt.2 left=339 top=628`，`button.lua:63`），子层只带 `clip`（`csv_android.tbl:586`），故取 `clip` 宽高 + 自身或最近祖先的 `left`/`top` |
| 可见性 | `vm.rs:3043` `layer_hidden` | `title_page`（`title.lua:96-107`）只切父层 `500.bt`/`500.ex` 的 `visible`，两个页面的按钮框重叠（`bt_load` 497,628 200x67 vs `bt_cg` 512,628 168x67），隐藏页必须不参与命中 |
| 层事件 | `vm.rs:2908` `fire_layer_event` | 悬停变化先 `rollout` 再 `rollover`，按下发 `click`；记录整体作 `calllua` 的表实参（`0x158080` 只读 `function`） |
| 键泵 | `vm.rs:2934` `fire_key_push` | 同帧按键按 `host_map::KEY_BINDINGS` 发 `setonpush`；层事件在前，因为 `btn_clickex` 先写 `flg.btnclick`（`button.lua:159-172`），`setonpush_calllua` 无它则拒（`keyconfig.lua:147-151`） |
| 泵内队列 | `vm.rs:1926` `run_pump_tags`，调用点 `vm.rs:1585` | 原生 `e:tag` 在 Lua 调用内部即时派发（`0x1c0691` → `0x154e70`），故泵排出的标签必须在同一帧内跑完；`bindings.rs:470` `take_queued_from` 按到达序把泵的产出与 `[stop]` 前留下的队列分开 |

`run_pump_tags` 只取泵新增的项并跑到为空：`btn_click` 的 `call_lua` 会再排一个
`calllua`，就是 `title_click` 那一层（`system/adv/system.lua:221-226`）。
`[stop]` 继承下来的队列不动（§10.1）。

### 14.2 两条音停记录

泵一跑起来，`title_start` 的 `bgm_stop`/`se_active` 就真的到达了：`e:tag{"sstop",
time=(time)}`（`system/media/bgm.lua:61`）与 `e:tag{"seplay", id=…, skippable=…}`
（`system/media/sound.lua:91`）。三条音停标签的词汇表按处理器定（`/voice` 一并列出，
它读不到属性）：

| 标签 | 处理器 | 词汇 | 映射 |
| --- | --- | --- | --- |
| `sstop` | 0x174320（`push 0x7d89dc`@0x14c4a2、`mov edx,0x574320`@0x14c4c3） | `time` | `atoi` → 停止调用 0x53cbb0 的毫秒淡出 = `fade_ms` |
| `sestop` | 0x175fb0（`push 0x7d8a1c`@0x14c76c、`mov edx,0x575fb0`@0x14c78d） | `id`、`time` | `id` 在两张 SE 表里解析（`[engine+0x3968]` 0x52bd10；`[[engine+0x74]+0x3c]` 0x57e250），无共享对应物故记录；`time` → `fade_ms` |
| `/voice` | 0x176ec0 | 无 | 体只把标签复制进 voice 队列（0x176efd） |

`seplay` 的 `id`/`skippable` 由「按名拒绝」改为「接受并记录」：处理器确实读它们
（`0x7de38c`/`0x7ded6c`），且框架每个 SE 都写（`sound.lua:91`），`btn_over` 的
`se_active()`（`button.lua:203`）在每次悬停发 `id="901"`。回退对比（严格词表）实测：

```
the hover step: queued tag (label `title1_next2`, item 790): tag `seplay`:
attribute id="901" is outside the accepted vocabulary ["file", "loop", "gain", "buffer", "time"]
```

即严格词表下每次悬停都是硬失败——旧断言与原生证据相反，改的是断言面不是实现让步。

### 14.3 测试钉住

- `test_vm_sound_records_refuse_foreign_and_out_of_range_fields`（`tests/vm.rs:1709`）：
  `vol` 按名出词汇表、`gain=1001`/`pan=-1001` 按名越界、`span` 缺 `pan` 按名拒绝；
  `seplay id=3 skippable=1` 通过，`seplay vol=80` 仍按名拒绝并列新词汇。
- `artemis_layer_click_fires_the_registered_handler`（`tests/vm.rs:5231`）、
  `artemis_key_push_fires_the_setonpush_record`（`tests/vm.rs:5295`）：命中框内按下
  发 `click`、注册键按下跑记录，框外/未注册不动。
- `test_real_boot_title_button_answers_a_pointer`（`tests/vm.rs:5377`，gated）：
  真实数据上走完五段（原文见 14.4）。

### 14.4 实测停点（gated，同一命令）

```
ARTEMIS_CENSUS_GAME=<game dir> \
  cargo test -p crysirror-artemis --release
```

结果 `87 passed; 0 failed`（`tests/vm.rs` 87 项含 15 个 gated 探针），探针原文：

```
title_parked=title1_next2:90:halted
title_press_outside=title1_next2:90:Halted
title_hovered_layer=Some("500.bt.2.0")
title_hover=Some("0,66,136,66"):Halted
title_click=game_start:98:error:system/ui.asb:357 (label `game_start`, item 98): tag `lyc`: the pack holds no `image/bg/white` or `image/bg/white.png`; the native image manager appends the platform extension (`rule_ext` `.png`, `system/csv_windows.tbl`)
title_click_stop=game_start:101:error:queued tag (label `game_start`, item 976): native tag `glyph` is Open: glyph cache model not established
```

读法：框外按下不动（`allkeystop` 未置、位置不变）；悬停切到 `clip_a` 切片
`0,66,136,66`；同一点按下后**离开 `title1_next2`**，`allkeystop` 已置、脚本状态不再是
3，流进入 `ui.asb` 的 `game_start`（`title_start(1)` 的 `jump`），即
`title_click` → `title_start` 在真实数据上成立。新停点是 `game_start` 项 98 的
`lyc id="1" file=":bg/white"`：适配器两种候选名（原名与补 `.png`）都没打开——路径/
扩展名契约的下一份工作，与本批无关；`glyph` 是既有 Open 行。

### 14.5 标题可点性：泵模型已证，人工可玩未证

- **已证**：合成输入帧驱动下，指针 → 命中 → `lyevent click` → `setonpush` →
  `title_click` → `title_start(1)` → `jump game_start` 全链在零售数据上跑通，
  且链上的每一步都有独立断言（位置、切片、`allkeystop`、脚本状态）。
- **未证**：人工用鼠标/触屏玩通——探针注入的是 `InputFrame`，不经过窗口事件循环、
  坐标变换与真实渲染；也没有截图证明按钮画在屏幕上（§10.4 的保留仍有效）。
- 遗留：`game_start` 的 `lyc :bg/white` 路径/扩展名契约（新停点）、`glyph` 仍 Open、
  `sfade*`/`sepan` 仍 Open、`seplay`/`sestop` 的 `id` 无共享 SE 注册表、
  §9 ❓1（状态 3 的复位点）仍开放——本批证明 `jump` 能把流搬走，未定位原生写回 0 的手。

## 15. 落地记录（batch 13，2026-12-08）

### 15.1 本批要解决的问题

批次 12 的停点是 `glyph` Open（`game_start:101`，item 976）。把 `glyph` 按 handler
0x164000 收成容器记录后（batch 12 的另一半），停点移到 `anime`；而 `anime` 是
`glyph_set`（`system/extend/adv_mw.lua:179-196`）的第二步：

```
e:tag{"glyph"}                                   -- :187  清除
e:tag{"anime", id=(id), mode="init", …}          -- :188
e:tag{"anime", id=(id), mode="add",  …}          -- :190  （循环 max 次）
e:tag{"anime", id=(id), mode="end",  …}          -- :192
e:tag{"lyprop", id=(id), left=(g.x), top=(g.y)}  -- :193
e:tag{"glyph",  layer=(id), homing=(t[3])}       -- :194  置位
```

所以 `anime` 不落地，标题点击后的流连 `glyph` 记录都到不了置位那一句；本批落地
`anime` 后停点前移到 `save`。

### 15.2 原生契约：`anime`（RVA 0x16f560）与 `animedel`

构造函数在文件字面量 `anime`（`push 0x7d86dc` @0x14b050）旁以 `mov edx,
0x56f560`（@0x14b071）注册；`animedel`（字面量 0x3d86e4）注册在 `0x567e80`
（@0x14b0d7），即 `lydel`（0x167e80）的同一个函数体。

体内依次读取的字面量是 `mode`（0x7de2b0，与 `init` 0x7de518、`add` 0x7d8198、
`end` 0x7dec04 比较）、`file`（0x7d8a68）、`mask`（0x7dea5c）、`loop`
（0x7d8a60）、`id`（0x7de38c）、`time`（0x7de434）；`init` 先在共享文件块
（0x16f729）里查 `file` 并读 `mask`，再读 `loop`/`id` 建时间线；`add` 打开自己的
`file`，`add`/`end` 都先按 `id` 查表（`time` 在查表之后，0x17030b）。三处 miss 都是
原生 no-op：

| 条件 | 原文（Shift-JIS 字面量） | 文件偏移 |
| --- | --- | --- |
| `init`/`add` 无 `file` | 指定されたファイルは見つからないか、非対応形式です。 | 0x3dd624（0x7dea24 @0x16f7d6/0x16f927） |
| `add`/`end` 的 `id` 不在表里 | 指定されたアニメーションが見つかりません。 | 0x3dd808（0x7dec08 @0x170279） |
| 其它 `mode` | modeパラメータが不正です。 | 0x3dd834（0x7dec34 @0x170420） |

`clip` 不在六个字面量里：包装层按 `csv.mw.glyph` 算切片并传（`adv_mw.lua:188-190`），
handler 从不读它，故它是传输值。handler 会打开图像、建纹理，但**不画**；采样/绘制
路径未定位，时间线即是本批的契约（`SATD-artemis-animation-timeline`）。

`savess`（0x173370）另有一条：`system/adv/fsave.lua:120` 传
`file`/`width`/`height`，体内三个字面量（0x7d8014/0x7d801c/0x7d8a68）都在同一函数体
（唯一尾声 `ret 8` @0x173b8a），闭表不能把 `file` 排除在外。

### 15.3 `tags.<name>` 是表路径，不是全局键

`scriptMainloop`（`system/adv/mainloop.lua:170-191`）把 `tags[v[1]]` 命中的命令改写成
`p["function"] = "tags."..p[1]`、`p[1] = "calllua"`（`:188-189`）再派发。`tags` 是普通
Lua 表（`system/extend/script.lua:80` `function tags.ex`），所以 `tags.ex` 只能走表路径。
原生正是这样：共享派发助手（RVA 0x1bc7a0）先造单字符串 `.`（字面量 0x3d1f90，`push 1`
/`push 0x7d1f90` @0x1bc80e/0x1bc810），把名字交给 0x1bc84d 的切分；`calllua`
（0x1580f1）与事件触发器（0x14698f）调用同一个助手。

命令自身参数表随调用一起传下去（`script/dayjump.ast:4` 的 `func`、
`script/mapmove.ast:17` 的四个键），因此闭表只约束框架自己的派发名；`tags.*` 的名字
带的是脚本词表，属传输。

### 15.4 代码位置

- `crates/crysirror-artemis/src/vm.rs`：`Machine::lua_function`（表路径 walk）、
  `calllua` 分支（`host_map::AST_DISPATCH_PREFIX` 豁免闭表）、`fire_event_with`
  （同一助手）、`Animation`/`AnimationFrame`/`record_animation`/`delete_animation`、
  `savess` 的 `SAVESS_ATTRIBUTES`。
- `crates/crysirror-artemis/src/host_map.rs`：`ANIME_HANDLER`、`ANIME_ATTRIBUTES`、
  `SAVESS_ATTRIBUTES`、`AST_DISPATCH_PREFIX`，`anime` 行改 `Control`、`animedel` 行改
  `Layer`。
- `crates/crysirror-artemis/SATD.md`：新增 `SATD-artemis-animation-timeline`。

### 15.5 测试钉住（`tests/vm.rs`）

- `artemis_calllua_resolves_a_dotted_table_path`：`tags = {}` + `tags.ex` 合成脚本，
  断言 `function` 到体、`func` 随表到 `p.func`。
- `artemis_event_handler_resolves_a_dotted_table_path`：`onEnterFrame = "tags.tick"`
  在下一 tick 跑一次。
- `artemis_anime_builds_the_frame_timeline`：`init`→`add`→`end`，断言 frames/时间/长度
  （`loop=-1`、0 ms 首帧、40 ms、`finish=80`）。
- `artemis_anime_misses_are_native_noops_and_animedel_erases`：三种 miss 都不改表、
  不停流；`animedel` 抹掉同名时间线。
- `test_real_boot_title_button_answers_a_pointer`（gated）：`glyph` 断言按 `:194` 改成
  置位记录 + 同名时间线（原断言按 `anime` 停点写的是清除态）。

### 15.6 实测停点（gated，同一命令）

```
ARTEMIS_CENSUS_GAME=<game dir> \
  cargo test -p crysirror-artemis --release --test vm \
  test_real_boot_title_button_answers_a_pointer -- --nocapture
```

`1 passed; 0 failed`（93 项中 1 项过滤运行），探针原文：

```
title_parked=title1_next2:90:halted
title_press_outside=title1_next2:90:Halted
title_hovered_layer=Some("500.bt.2.0")
title_hover=Some("0,66,136,66"):Halted
title_click=game_start:99:WaitUntil(14217)
title_click_stop=save:108:error:queued tag (label `save`, item 1166): tag `var`: `system="unixtime"` is Open: only `os`, `screen_width`, `screen_height` and `fullscreen` are established system queries (handler 0x178380)
title_click_image_misses={"image/bg/white"}
```

读法：点击把流从 `title1_next2` 的 `[stop]` 搬进 `game_start`（`title_start(1)` 的
`jump`），`game_start:98` 的白色遮罩 miss 被记为 `image_misses` 而不停流，接着
`glyph_set` 的 `glyph`/`anime` 全部落地，流一路走到 `save`；`tags.ex` 已能解析
（`script/dayjump.ast:4` 的 autosave 跑过），停点是 `save:108` 的
`var system="unixtime"`——`system=` 查询表里的下一条，属
`SATD-artemis-var-unset-default` 的剩余工作，非本批范围。

### 15.7 遗留

- `anime` 仍不画：采样/绘制路径未定位，纹理也未上传（`SATD-artemis-animation-timeline`）。
- `var system="unixtime"` 需要宿主时钟（共享 `begin_civil_time`），未落地。
- 自动化之外的判据不变：真实窗口/渲染/人工点击仍未证（§10.4、§14.5）。

### 15.8 Ω 批的实测停点（2026-12-08，含 `96bde600` 与本批两个提交）

命令（末尾一次 gated，`ARTEMIS_CENSUS_GAME` 指向安装目录）：

```
ARTEMIS_CENSUS_GAME="<game dir>" \
  cargo test -p crysirror-artemis --test vm test_real_boot_title_button_answers_a_pointer -- --nocapture
```

实测输出（节选）：

```
title_parked=title1_next2:90:halted
title_click=game_start:99:WaitUntil(14217)
title_click_stop=click2:141:input
title_click_image_misses={"image/bg/white"}
```

读法：§15.6 记录的 `save:108`（`var system="unixtime"` 的 Open 拒绝）已由
`96bde600` 落地，停点随之推进到 `click2:141` 的输入等待——`game_start` 内的
`save`、`glyph`、`anime` 均通过，白色遮罩仍是 `image_misses` 而不停流。本批
（`e3438ab5`、`a7d0fb80`）没有新增派发臂，停点与 `96bde600` 相同；它改的是
census 侧：十三个被读成 tag 的框架 Lua 函数有了带闭包的具名行，五条 Open 行
按 handler 定为拒绝、四条仍 Open 的行改成带偏移的理由。

gated 全量：`cargo test -p crysirror-artemis` 合计 `156 passed / 0 failed`
（`tests/vm.rs` `101 passed`，其余六个测试文件 `3+3+20+12+2+2+13`）。设与不设
`ARTEMIS_CENSUS_GAME` 计数相同，差别在于 gated 的那些用例无环境变量时只打印
跳过说明、有变量时真跑 census 与真实启动。

## 16. 落地记录（game 批，2026-12-10）

本节记 `click2` 的 `input` 停点定性、四条 Open 行的处置与新停点。基线
`fork-main-integration` `88ec4aa4`。

### 16.1 `click2:141:input` 不是标签

gated 探针里的 `input` 是 `VmYield::WaitForInput` 的类别名（`tests/vm.rs` 的
`Ok(VmYield::WaitForInput) => next = "input"`），不是标签名：

- 脚本侧是 `system/script.asb` 项 41 的 `label click2`（源行 58）：`[@]` →
  `calllua clickEnd` → `jump main`。它由 `system/ui.asb` 的 `load_next*` 系列
  `jump file="system/script.asb" label="click2"` 进入，`main`（项 11）是
  `scriptMainloop`/`scriptMainAdd` 十对之后 `jump main` 的主循环。
- 原生侧 `@` 处理器 RVA 0x15c320：先按 `[engine+0x24..0x26]`/`[engine+0x33d0]`
  选窗口层集合（与 `stop` 同一套），再把 `[engine+0xb64]` 记前值、`[engine+0xb60]`
  写 1（0x15c3ba），然后触发出 `onClickWaitIn` 槽（0x15c3d8..0x15c42d 取
  `[ebx+0x3998]` 长度、`0x546940` 判定、`0x556790` 记录并清槽），过调试跳读闸门
  `0x5434f0`（RVA 0x1434f0）后按 `[engine+0xbb4] == 2` 以 `autosave.dat`
  （窄串 0x3d8c9c）否则空串（0x32ecea）调 `[engine+0x74]` 的 `0x1cd3c0(0, 0, name)`。
- **`input` 不是原生标签**：`NATIVE_TAGS` 无此行，`input` 只是 `wait`
  （`WAIT_ATTRIBUTES`）与 `trans`（`TRANS_ATTRIBUTES`）的属性名。`ime` 是另一件事
  （`Route::Open("IME session binding not established")`，语料零调用），与
  `@` 不同物——判否。
- 适配器的 `@` 臂（`vm.rs` `"@"`）已按上述写状态 1、发 `onClickWaitIn`、
  `buttons_pressed == 0` 时返回 `WaitForInput`；自动存档那一支不落地（`save` 族
  是既定 `Unsupported`，`SATD-artemis-native-save`），已在代码注释里具名。

### 16.2 四条 Open 行的处置

| 行 | 处置 | 依据 |
| --- | --- | --- |
| `tweenset` / `/tweenset` | **Dispatched**（`Machine::open_tween_set`/`close_tween_set`） | 0x16f140 惰性建 `[engine+0x3608]`（0x18 字节，vtable 0x7d734c，`+4` 自链哨兵）；`lytween` 两处按该格分支（0x16de96/0x16e629 跳过节点自身 vtable `+0x50` 的起播、改为入集，0x16e6e5 把 id 记进 `[engine+0x360c]`）；`/tweenset` 0x16f200 销毁记录（`0x1356c0`）、清格（0x16f243）、走 id 表 |
| `rt` | **Dispatched**（`Machine::break_text_line`） | 改行；`system/adv/message.lua:166-168` 的 `rt2()` 带 `omitblankline="1"`，`system/adv/adv.lua:487-489` 打印一行后断行。体只读 `omitblankline`（0x7de4c4），与 `"0"`（0x7d7f1c）比较后取反（0x15d457）送 `[engine+0x10]+0x5c` vtable `+0xd4`；立即派发路径（第二实参为零，0x15d4fb）另把自己的 0x40 字节标签（vtable 0x7d7148）复制进当前容器的命令向量 `[[engine+0x74]+4][[engine+0x3450]]` |
| `lyrename` | 仍 **Open**，理由换成已证事实 | 0x168000 读 `id`/`to`，walk（vtable `+0xa0`）取节点，miss 走 0x3dea68（`「指定されたレイヤーが見つかりません。」`，紧接 `to` 字面量之后）；随后经 vtable `+0xb4`（0x1681fc，与 `lyc` 同一插入）把**同一个节点**插到 `to`，故树里一节点两键，节点自身 id 不被改写。适配器的层表按值存节点，第二键会复制节点、首个 `lyprop` 后两键分叉——落地前置是共享节点所有权，不是原生契约缺口 |
| `reset` | 仍 **Open**，理由换成已证事实 | 0x15afe0 三调：`[engine+0x74]`（存档管理器）`0x1cd3c0(0, 1, "")` 走 0x1cd5df 分支重建 `[engine+0xaa0]` 的存档槽表且**不**触 `onSave` 槽（`[engine+0x88]+0x39c8`）——是丢弃不是写入；`0x14dcb0(1)` 重建 `ini.Boot` 键（0x14dd01）；`[engine+0x64]` vtable `+0x1c`（0x15b026）的类未定 |

`artemis_decided_refusals_name_their_handler` 随之把断言面改成：`tweenset`/
`/tweenset`/`rt` 断言 `Handled`（`rt` 另断言能力名含 `TextRun`），`lyrename`/
`reset` 仍断言 `Open` 且理由带 `handler 0x1`。这是实现面移动后的对齐，不是验收面缩水。

### 16.3 测试钉住（`tests/vm.rs`）

- `artemis_tweenset_defers_the_batch_until_it_closes`：开集时两条 `lytween` 都不起播
  （`tween_count()==0`，属性停在 `lyprop` 值）；同一条流带 `/tweenset` 时两条一起
  起播（`tween_count()==2`），同一属性上的采样取后一条的中点 `133`（10..255 的
  50% = 132.5，按单条同一条发布路径四舍五入）。
- `artemis_tweenset_without_an_open_set_is_a_no_op`：无开集时 `/tweenset` 是
  0x16f238 的空转；`tweenset` 带属性按名出词汇表。
- `artemis_rt_breaks_the_message_line`：`print あ` / `rt` / `print い` /
  `rt omitblankline="1"` / `print う` 的容器文本是 `あ\nい\nう`。
- `artemis_rt_refuses_a_foreign_attribute`：`rt data="x"` 按名出词汇表。
- `artemis_lyrename_names_the_alias_contract`：`lyrename` 的拒绝文案带
  `0x168000`、`0x1681fc` 与 `SATD-artemis-layer-path`。

### 16.4 实测停点

命令：

```
ARTEMIS_CENSUS_GAME=<game dir> \
  cargo test -p crysirror-artemis --release --test vm \
  test_real_boot_title_button_answers_a_pointer -- --nocapture
```

探针原文（节选）：

```
title_click=game_start:99:WaitUntil(14217)
title_click_stop=click2:141:input
title_click_image_misses={"image/bg/white"}
title_click_past_stop=1:click2:161:input
title_click_past_stop=2:click2:181:input
title_click_past_stop=3:click2:201:input
title_click_past_stop=4:main:205:error:queued tag (label `main`, item 1297): `[calllua function="tags.fg"]` failed: [string "system/adv/image.lua"]:49: CLua include `:fg/t07/m/t07ac.ipt`: the pack holds no such Lua source
```

读法：`click2` 是每行一次的点击循环，一次按下走
`clickEnd` → `jump main` → 十对 `scriptMainloop`/`scriptMainAdd` → 下一个
`click2` 与 `@`，所以前四次都还是 `input`（项号 141→161→181→201）。第五次进入
正篇：`tags.fg`（`system/adv/image.lua:35-60` `readImage`）按
`e:isFileExists(px..'.ipt')` 命中后 `e:include(px..'.ipt')`，`px = ":fg/t07/m/t07ac"`。

### 16.5 新停点：`e:include` 不解析魔法路径

停点是**新的一家**，不是本批引入的失败：

- 包内有该条目：`image/fg/t07/m/t07ac.ipt`（四个 `pf8` 卷的目录共 13,003 条，
  424 个 `.ipt`），且 `.ipt` 是 Lua 5.1 源码（`docs/native-api/artemis.md`
  「Corrections」节：424/424 解析）。
- 失败在 `include` 的名字解析：参数是魔法路径 `:fg/...`，`lyc` 侧的
  `resolve_magic_path` 会把它换成 `image/fg/...`，`include` 侧没有走同一张
  `e:setMagicPath` 表，于是按原文名查包未命中。语料这一处是**证据**：
  `readImage` 的 `px` 由 `path..file` 构造，`path` 缺省就是 `":bg/"`，原生
  `include` 必然解析魔法前缀。
- 本轮不落地：这是 `.ipt` 立绘/前景的一家（424 个部件脚本，`ipt.base` 等语义），
  与 `click2` 的输入等待不是同一语义单元。

### 16.6 标题交互的实际状态

- **已证**：点击把流从 `title1_next2` 的 `[stop]` 搬进 `game_start`，一路走过
  `save`、`glyph`、`anime` 与十次 `click2` 循环，进到正篇的第一张前景
  （`tags.fg` → `:fg/t07/m/t07ac.ipt`）。即「点开始进正篇」在真实数据上成立到
  正篇内容的加载调用。
- **未证**：人工用鼠标/触屏玩通（探针注入 `InputFrame`，不经窗口事件循环、坐标
  变换与渲染），也没有截图。
- 遗留：`e:include` 的魔法路径解析（新停点）、`.ipt` 部件模型、
  `lyrename` 的共享节点所有权、`reset` 的 `[engine+0x64]` 类、
  `rt` 的 `omitblankline` 消费者（视图 fit/draw 路径仍 Open）、§9 ❓1（状态 3 的
  复位点）——本批证明 `jump` 与 `@` 都能把流搬走，未定位原生写回 0 的手。

## 17. 落地记录（tail 批，2026-12-10）

本节收掉 §16 留下的最后两行 Open（`reset`、`lyrename`）、对 `click2:141` 的
`input` 停点给出定论，并把 `main:205` 的 `e:include` 停点推到可绘内容。基线
`fork-main-integration` `4a02d473`（vm 106 绿）。

### 17.1 `click2:141` 的 `input` 停点：不是输入框，判否

§16.1 已证 `input` 是 `VmYield::WaitForInput` 的类别名（`tests/vm.rs` 的探针
字符串），不是标签名；本轮补两点：

- 原生 `input` 只作为属性存在：`wait` 的五个字面量之首个（0x7de428）与
  `trans` 的尾段（0x173124 读取），没有名为 `input` 的标签行。
- `ime` 是另一件事，且**语料零调用**：`system/` 全量脚本里只有 `ime` 作为
  `tags["タイトル"]` 之外的普通词出现，没有 `e:tag{"ime"}`、也没有
  `tag{"ime"}`；`host_map` 的 `ime` 行（`IME session binding not established`）
  因此保持 Open，理由写在 `SATD-artemis-message-text`/`SATD-artemis-input-keys`。

**定论**：`@`（0x15c320）写状态 1、发 `onClickWaitIn`、`buttons_pressed == 0`
时返回 `WaitForInput`，这就是 `click2:141` 的停点语义；没有零售输入框需要
接到 `TextRun`，故不实现“输入框/键事件→TextRun”，在
`SATD-artemis-input-keys` 具名。

### 17.2 `reset`（4 处调用，已 dispatch）

0x15afe0 三调全部定案，第三调的对象是**变量存储**：

| 调用 | 对象 | 证据 |
| --- | --- | --- |
| `0x1cd3c0(0,1,"")` @0x15b013 | 存档管理器 `[engine+0x74]` | 0x1cd5df 分支重建 `[engine+0xaa0]` 槽表、不经 `onSave` 槽（0x1cd42a）：丢弃而非写入 |
| `0x14dcb0(1)` @0x15b01c | 引擎 | 键 `"ini.Boot"`（0x14dd01/0x14dd03）经 0x527a80 重读 |
| `[engine+0x64]` vtable `+0x1c` @0x15b026 | 变量存储 | ctor 0x148c72 建 0x50 字节对象、0x13eca0 装 vtable 0x7d6b74；`var` 处理器同格（0x17845e/0x17846a）；槽 0x13f880 只留 `g.`(0x7d8304)/`s.`(0x7d8308) 前缀，其余（`t.` 与无前缀）erase |

两个前缀与 `write_save` 的三前缀表（`g.`/`s.`/`t.`，文件 0x3d6f04）一致，故第三调
就是**清临时变量类**。适配器实现这一调（`Bindings::clear_transient_variables`）；
前两调无 substrate（存档族是既定拒绝、`Boot` 只在 `Machine::boot` 读一次），在
arm 注释与 `SATD-artemis-reset-scope` 里具名，不造空转。

四处调用：`system/adv/func.lua:95`（`reset()` 包装，经 `system/adv/system.lua:156`
的 quick 回标题）、`system/extend/script.lua:111`（在 `--[[ ]]` 注释块内，不执行）、
`system/first.iet:66`（Android 恢复例程）。

### 17.3 `lyrename`（1 处，已 dispatch）

0x168000 读 `id`(0x7de38c)/`to`(0x7dea64)：walk（vtable `+0xa0`）取节点，miss 走
0x3dea68 日志后**不插入**；否则经 vtable `+0xb4`（0x1681fc，与 `lyc` 同一插入）把
**同一个节点**插到 `to`，节点自身 id 不改写。适配器用 `Machine::layer_aliases`
记第二键、`node_key` 在所有查找处解析，故两键共用一张 sheet、一个 handle；
按值复制会在首个 `lyprop` 后分叉。immediate path 另改写
`[[engine+0x74]+0x34]` 注册表（0x168226 起），其消费者未定位，未建模。
唯一调用点在注释里（`system/extend/image_sys.lua:63`）。

### 17.4 `e:include` 的魔法路径：`main:205` 停点消失

`system/adv/image.lua:41` 把 `px` 拼成 `path..file`（`path` 缺省 `":bg/"`），`:48`
用 `e:isFileExists(px..'.ipt')` 命中，`:49` 用同一字符串 `e:include`。适配器的
`isFileExists` 已走 `resolve_magic_path`（0x1aac10），`include` 没有，于是按字面名
`:fg/...` 查包——这是 §16.5 的停点。本轮让 `include` 先解析魔法表：`Plain` 走原
候选表，`Resolved` 直接读该条目，`Unknown` 是原生 resolver 的失败并按名报出
（`artemis_include_resolves_the_magic_table`）。真实数据上停点消失，链条走进
正篇内容。

### 17.5 实测停点（tail 批）

命令：

```
ARTEMIS_CENSUS_GAME=<game dir> \
  cargo test -p crysirror-artemis --release --test vm \
  test_real_boot_title_button_answers_a_pointer -- --nocapture
```

探针原文（节选）：

```
title_click=game_start:99:WaitUntil(14217)
title_click_stop=click2:141:input
title_click_past_stop=1:click2:161:input
title_click_past_stop=4:click2:223:input
title_click_past_stop=12:click2:391:input
title_click_uploads=[..., "image/bg/bg18a.png", "image/fg/t07/m/t07ac.png",
  "image/fg/t07/m/ca.png", "image/fg/t07/m/cb.png", ...]
title_click_text_runs=63
title_click_sprites=86
```

读法：`click2` 是逐行一次的点击循环；第 4 次按下时本批先撞到
`poptag03:211` 的 `setonsoundfinish head="yos"`（`system/media/voice.lua:86`，
`head` 是 dispatcher 的字段、注册的 `voice_end` 在 `:95` 读回，原生 body 无此
字面），补进 `seton*` 的随行集合后继续。继续按下 12 次仍是 `input`——说明停点已经
不是契约缺口，而是游戏自己的逐行推进循环。

`main:205` 之后的内容链现在真的画东西：`tags.fg` → `e:include`(`.ipt`) →
`lyc2` 上传 `image/fg/t07/m/t07ac.png` 与 `ca.png`/`cb.png`，背景
`image/bg/bg18a.png`，消息行发布 63 条 `TextRun`（含「已自动保存。」这类 framework
行）。**可绘内容达成**：精灵上传 86 次、文本 63 条，停点是点击循环本身。

### 17.6 测试与剩余

- 新测：`artemis_reset_drops_temporary_variables_and_keeps_the_persistent_classes`、
  `artemis_lyrename_aliases_one_node_under_both_keys`、
  `artemis_include_resolves_the_magic_table`（含未绑定魔法名的具名失败）；三条各跑
  10 次全绿。vm 106→108，整 crate 163。
- 冻结面调整：`reset` 由 `open_tags` 移入 `handled_tags`；
  `artemis_decided_refusals_name_their_handler` 末尾改为断言 `reset`/`lyrename`
  均 `Handled` 且有共享能力名。
- 遗留：`click2` 循环之后的剧情分支未走到（探针 12 次按下仍 `input`，需要按键/
  选项驱动）；`seton*` 的随行字段可能还有别家（本轮只补 `head`）；
  `[[engine+0x74]+0x34]` 注册表改写未建模；`ime` 零调用不实现；
  `reset` 的存档丢弃与 `ini.Boot` 重读仍无 substrate。

### 17.7 收尾核验（2026-12-10，artemis 代码基线 `422b5382`，复跑树 `52646dc5`）

17.1–17.6 由 `422b5382`（实现）与 `945460a2`（记录）落地；本轮只补文档尾与
复跑证据，代码零改。

- **native-api 行**（上一代理未及）：`docs/native-api/artemis.md` 的 `ime` 行记下
  census 0 次调用与「`input` 是 `wait`/`trans` 的属性（0x7de428/0x173124）、不是
  标签行」；tail erratum 同步一句指向 §17.1。census 复跑
  （`artemis_tag_classify.py ime input`）原文：`ime: route=Open uses=0`、
  `input: route=ABSENT uses=0`。
- **整 crate gated**（`ARTEMIS_CENSUS_GAME` 指向安装目录）：
  `cargo test -p crysirror-artemis --release` → `163 passed / 0 failed`
  （lib 3、adapter 3、bindings 20、pfs 12、pluto 2、readme 2、script 13、vm 108）。
- **新测 10×**：`artemis_lyrename_aliases_one_node_under_both_keys`、
  `artemis_reset_drops_temporary_variables_and_keeps_the_persistent_classes`、
  `artemis_include_resolves_the_magic_table` 每轮 3 passed，10 轮 30/30。
- **gated 探针复跑**（同 §17.5 命令）原文节选：`title_click_stop=click2:141:input`、
  `title_click_past_stop=12:click2:391:input`、`title_click_text_runs=63`、
  `title_click_sprites=86`，上传含 `image/bg/bg18a.png` 与
  `image/fg/t07/m/t07ac.png`、`ca.png`、`cb.png`。停点未变，内容链仍可绘。

## 18. 落地记录（click-wait 批，2026-12-09）

**行为改动：`@` 点击等待只认真实 push。** 此前端口在任一后随 step 就释放
`click_wait`（把 `@` 当普通 hold），advance 会以每帧一行自行前进；本批按原生
语义收紧：等待只在「本帧有 push」时释放。

证据（只读脚本 + 反汇编）：

- `e:overrideKey{status=…}` 的写入体（`0x143680`）为 `(status & 0x3e) | 1`；
  `isDown`/`isDownEdge`/`isUpEdge` 读的是位 4/8/16。框架另一状态值 `32`
  （`system/adv/vsync.lua:42,48,54,74,100,112,129,147`）写 `0x21`——即
  「引擎代为产生一次按键 push」。
- `adv_click` 把等待中的推进折算成 `flg.exclick = 124`
  （`system/adv/adv.lua:188`）；`vsync` 恰把 `flg.exclick` 变成
  `overrideKey{key=124, status=32}`（`system/adv/vsync.lua:111-113`）。
- 原生输入 poll 把该帧的 override 字作为该键的 push 事件发布，`@`（handler
  `0x15c320`）由此释放；状态写入器 `0x1558a0` 在离开等待的转变上触发
  `onClickWaitOut`。
- 零售形态（`system/script.asb`：`click2` = `[@]` + `calllua clickEnd`；
  `system/adv/mainloop.lua:237-244` 在等待跨度内置 `flg.click`）只留这一种
  解释：若等待不依赖按压即自行恢复，整个 ADV 会逐帧自动跑完、进度与玩家
  无关。

**实现**：`Bindings::override_push`（本帧 override 字含 `0x20` 位）与
`Machine::frame_push`（宿主按压边沿 `buttons_pressed != 0` ∨ 框架合成 push）；
`step` 在 pump 后、状态分派前检查并记录 `P2AClick resumed`；`@` 行的等待分支
只在无 push 时泊 `WaitForInput`。原先「下一次 step 即释放」的注释与由此写绿
的三个 vm 测试按新语义改写（恢复帧携带 push，且用探针不监视的键以免污染
`isUpEdge` 观测）。

**剩余**：`overrideKey` 的其它 status 值（`0x21` 之外的位组合）与
`flg.exclick` 的完整生命周期未逐一钉；`SATD-artemis-input-keys` 仍为该面的
登记项。

## 19. 落地记录（config 批，2026-12-10）

**行为：标题的 config 按钮打开 conf 面。** `bt_config` 行
`706,628 160x67`（`system/csv_android.tbl:589`，层 `500.bt.4.0`），
(786,661) 在其内且不在其它已注册按钮内。这条链是本批在零售数据上测得的：

| 步 | 观测 |
| --- | --- |
| 悬停 (786,661) | `hovered_layer = 500.bt.4.0` |
| 按下 | `titlepage = "bt_config"`；`scr.uifunc = "conf"`；`flg.ui` 为表；位置离开 `title1_next2` 进入 `script.asb` 的 `popfunc02` |
| 下一 tick | `conf_init` 跑完：`conf.dummy = 100`、`gscr.conf.page = 1`，`csv.ui_config1` 第 1 页行建成（`500.sy.1.0`、`500.sy.2`、`500.sy.9.0`），`click/rollover/rollout` 事件注册；`sysvo("open_config")` 的 SE 挂起 |
| 同一 tick 末 | 位置 `popfunc01:94`，`VmYield::Halted`（空帧栈的 `[return]`，见下） |

数据是否在本 copy：是。`system/ui/config.lua` 在包内（27 KB），
`csv.ui_config1` 第 1 页 25 行齐全（`conf/bg01`、`conf/back`、`conf/sys`、
`conf/effect`、`conf/btn01`…），`pa/ui/title/config.png` 也在包内；第 1 页
九个 `500.sy.*` 层与各自的 `lyevent` 记录是本批的锚点。

脚本链：`title_click` 的 `bt_config` 分支 `se_ok() adv_config()`
（`system/ui/title.lua:136`）→ `adv_config` 是 `sysvo("open_config")
open_ui('conf')`（`system/adv/adv.lua:159`）→ `open_ui` 写
`scr.uifunc`、`setonpush_ui()`、`fn.push("ui", exec)`
（`system/adv/adv.lua:60-102`）→ `fn.push` 跳到
`system/script.asb` 的 `popfunc02`（`system/adv/system.lua:442-458`）→
`fn.pop` 依次跑 `msg_hide` 与 `conf_init`（`:460-476`）→
`conf_init` 置 `conf.dummy`、`config_page` 建 `csv.ui_config1`
（`system/ui/config.lua:15-32,150-163`）。

**跨文件 `jump` 之后 `[return]` 的恢复帧（§20 关闭）。** `fn.pop` 在栈空时
`tag{"return", eq=1}` 再 `stop2()`（`system/adv/system.lua:469-473`）；原生
`return` 处理器 `0x157df0` 先调弹栈助手 `0x155c40`，栈计数
`[engine+0xb78] == 0` 时回 al=1，处理器随即写状态 14（`0x157e3f`）并走
`exit` 的停机路径。当时本端口把 `fn.push` 的跨文件 `jump` 实现成"弹掉再压入"，
于是排队的 `return` 弹空栈，结果为 `VmYield::Halted`。`.text` 里对帧栈
`push_back`（`0x17eb20`）的调用点只有 `call` helper `0x144ba0`（`0x157d1f`）
与 `0x1cf561`——`jump` 不 push，所以这一帧来自 `0x1cf561` 的派发压栈（见 §20），
不是 jump。未改写标题脚本；该帧的关闭记录见 §20，
`SATD-artemis-script-stop-resume` 只余状态单元的 Open。

**实现**：`Machine::global_path`（点路径读 `scr`/`flg`/`gscr` 单元，供
gated 探针命名打开的面）。测试（均 gated）：
`artemis_title_config_button_opens_the_conf_screen`、
`artemis_title_config_press_outside_opens_no_conf`。

## 20. 落地记录（frame 批，2026-12-10）

**行为：config 面开合一个来回后回到标题，会话不终止。** 本批把 §19 命名 Open
的帧语义按零售脚本的用法补上：派发器（Lua 侧 `e:tag`/`e:enqueueTag` 入队，
`0x1c0691` 立即派发）在目标容器与当前帧不同的时候压一个保留帧，跳转在该帧里
执行，发起的流保持为基帧。

证据（均为零售原文与本 crate 记录）：

| 事实 | 来源 |
| --- | --- |
| `fn.push(name,p)` 以 `e:tag{"jump", file="system/script.asb", label=("popfunc%02d")}` 打开面 | `system/adv/system.lua:442-458` |
| `fn.pop` 组空时排队 `tag{"return", eq=1}` 再 `stop2()` | `system/adv/system.lua:460-476` |
| `popfunc10`…`popfunc01` 各一条 `[calllua fn.pop]`，`popfunc01` 之后是 `[return]` | `system/script.asb`（条目段实测） |
| `title_init` 以 `e:tag{"jump", file="system/ui.asb", label="title1_next"}` 进标题流 | `system/ui/title.lua:53-56` |
| 框架要求基帧是 `first.iet`：`tags.reset2` 的注释说明清空的栈要能 `[return]` 回到 `first.iet` 的 `*top`，并 `for i=2,#ss do e:tag{"return"} end` | `system/ui/title.lua:313-357` |
| `releaseStack` 读 `ss[#ss-1].reservedCommands[#].parameter.handler`，命中就 `e:tag{"return"}` 释放上层帧 | `system/adv/func.lua:412-422` |
| 帧栈 `push_back`（`0x17eb20`）调用点只有 `call` helper `0x144ba0`（`0x157d1f`）与 `0x1cf561`；`jump` 走 `0x144a30` 不 push；空栈 = 状态 14（`0x157e3f`） | `docs/native-api/artemis.md`、§19 |

读法：`jump` 不压帧，`fn.push` 的跳转却必须让发起的流活下来，所以那一帧只能来自
`0x1cf561` 的派发压栈；`reset2` 的「弹 `#ss-1` 帧回到 first.iet」与
`releaseStack` 的 `reservedCommands.parameter.handler` 正是该帧的消费者。

**实现**：`src/vm.rs` `run_native` 的 `jump` 臂。流内 `[jump]`（`Origin::Stream`）
与同容器跳转把目标容器就地写回运行帧（`0x144a30`）；队列派发（`Origin::Queue`）
且目标容器不同于运行帧时压入保留帧。`Machine::script_stack` 按 `getScriptStack`
的形状（自底向上 `(source, cursor)`）对外报告帧栈，供探针区分基帧与保留帧。
`return` 的空栈臂保持原生的状态 14（`VmYield::Halted`）。

**测试**（fixture，无数据依赖）：`artemis_lua_jump_keeps_the_issuing_frame_as_the_base`
—— 队列 `jump` 后 `getScriptStack` 深度 2、上层 `system/sub.iet`、下层
`system/first.iet`，`[return]` 回到发起流并把它推到 `[stop]`；同一容器语义的
反例（流内 `[jump]`）深度 1，`[return]` 走 `VmYield::Halted`。

**测试**（gated，`ARTEMIS_CENSUS_GAME`）：`artemis_conf_round_trip_returns_to_the_title`
—— 按下 (786,661) 后继续推进：`gscr.conf.page = 1`、`500.sy.1.0/2/9.0` 建成，
任何一帧都不出现 `VmYield::Halted`，机器停在停靠态，且帧栈与按下前逐项相同
（`system/first.iet` 基帧 + `system/ui.asb` 标题帧，游标未变）。

