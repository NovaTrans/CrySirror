# Artemis 适配器验证

2026-12-05。真实游戏目录与四卷归档均在仓外，只读访问；解出的脚本字节只落在
`/tmp`，不入库。本记录按证据类别分列：实现（写了什么、边界在哪）、编译（构建与
测试跑出什么）、行为（观察到什么）。`pfs` 挂载（07.2）、脚本层（07.3）、绑定与
VM 契约（07.4/07.5）、注册与文档（07.6）、使用面与重名裁决（07.8）各自的命令与
结果均在对应节内。

## 实现

2026-12-05（07.6）。

- `src/adapter.rs`：`Config { profile, boot, canvas, fps, save_path, volumes }` +
  `Config::validate`（只接受 `artemis-pf8-v1`；`BOOT`/`SAVEPATH` 经
  `VfsPath::new` 规范化，拒绝对路径与 `..`；`volumes` 必须以 `root.pfs` 起头、
  `root.pfs.NNN` 严格升序——挂载顺序决定覆盖关系，乱序会静默读到另一份内容）；
  `ArtemisVm`（`engine_id` = `"artemis"`、`snapshot_schema` = 1、
  `preparation_pending`、`step`、`snapshot`/`restore` 可见拒绝、`diagnostics`）；
  `Factory`（`impl VmFactory`）；`register` 向 `AdapterRegistry` 注册 `artemis`。
- **挂载时点**：`VmFactory::create` 不持有 host，只能拿 ambient 路径，故四个卷在
  首次 `step` 经 `HostServices::storage(client)` 的 `open_read` 打开——每卷保持为
  分段的 capability 流（样本包 3 GB，不复制进内存），远端目录与本地目录同路；
  `preparation_pending` 覆盖这段 dormant boot，`Machine::boot_with` 之后的下一次
  tick 才开始执行流。设计文中「create 时 mount + Machine::boot」据此改为延迟挂载，
  理由与代价见偏离记录。
- `src/pfs.rs` 新增 `mount_readers(Vec<(String, Arc<dyn AssetReader>)>)`：
  `mount(dir)` 改为发现卷后转调它，行为不变；运行时路径必须从 capability 流挂载，
  而不是 ambient 文件。
- 宿主注册（自含）：`crysirror-launch` 的 `core.rs`（`register` 调用 +
  `Config::validate` 分支）、`detect.rs`（`mod artemis;` + 分派）、
  `detect/artemis.rs`（`root.pfs` 魔数 `pf8` + pack 内 `system.ini` 读
  `WIDTH`/`HEIGHT`/`FPS`/`BOOT`/`SAVEPATH`，卷序按数值升序）、
  `crysirror-launch/Cargo.toml` 依赖行。
- 文档：`docs/NATIVE_ADAPTERS.md` Artemis 段、`docs/native-api/README.md` 索引行
  （手工同步，Ω 裁决 2026-12-05 晚）、`docs/native-api/artemis.md` API 表补齐、
  crate `README.md`、`SOURCE_NOTES.md`。
- 共享 crate 零改动（`crysirror-core/-runtime/-text/-lua/-resource/-image/-audio/`
  `-video/-formats-arc`），`crysirror-lua` 唯一的差异是 ADR 0105 的 Lua 5.1 转义
  修复（本分支一次具名提交）。

## 编译

2026-12-05（07.3 脚本层；07.6 追加注册与文档用例）。

命令（`/tmp/wt-art-073` 为本域 worktree）：

```
cargo test -p crysirror-artemis --release --test script
ARTEMIS_SAMPLE_DIR=/tmp/artemis-scripts \
  cargo test -p crysirror-artemis --release --test script test_script_real_samples -- --nocapture
```

- `13 passed; 0 failed`，含冻结锚
  `test_script_lua_sources_compile_on_shared_lua51`、
  `test_script_parses_iet_labels_tags_and_lua_blocks`、
  `test_script_parses_asb_commands_and_labels`、
  `test_script_rejects_lua51_foreign_syntax`、
  `test_script_unknown_container_fails_with_name`、
  `test_script_reload_is_deterministic`。
- 真样本 749 条目 = 745 Lua 源码（`.ast` 277 / `.ipt` 424 / `.lua` 44）+ 1
  `.iet` + 3 `.asb`，与 07.1 探针计数一致。
- `Lua::with_dialect(Dialect::Lua51)` 编译 744/745。每条源码在编译前断言与容器
  字节逐字相等：适配器不改写、不归一。
- 1 条被共享编译器拒绝：`system/adv/system.lua:84`，报 `invalid escape
  sequence '\!'`。该行把一个含 `\!`、`\&`、`\|` 三个转义的字符集模式传给
  `gsub`（脚本原文不复述）。Lua 5.1 的 `read_string` 对非数字转义走 default 分支、
  按字面字符接受（`\!` → `!`），5.3 才报错。共享
  `crysirror-lua` 的词法 `string()` 无方言分支，`\x`/`\z`/`\u{}` 与拒绝行为均按
  5.3，故这是共享 crate 的 Lua 5.1 profile 缺口（在本域 T 之外，未改），已报 Ω；
  适配器不越界改写源码。该缺口由 ADR 0105 修复随本支提交
  （`lua: keep unknown string escapes in the 5.1 and LuaJIT dialects`）；
  修复后的真样本复跑不在本叶命令内，故这里只记修复随支，不记新的样本通过数。
- 字节码头路由由合成用例钉住：`\x1bLua\x53…` / `\x1bLua\x51…` / `\x1bLJ…` 首字节
  经共享 `load_any`，报格式加载器错误（`LUAC_DATA`、`not a Lua 5.1 binary
  chunk`、`truncated LuaJIT dump`），不落入源码编译器。真样本零字节码（0 个
  `\x1b` 首字节），与 07.1 探针一致。
- 07.6：`cargo test -p crysirror-artemis --release --test adapter` 3 passed
  （注册、非法配置拒绝、工厂重复构造一致）；`--test readme` 2 passed
  （README 契约、验证记录三类证据分段）；`cargo check --release -p
  crysirror-launch` Finished（含 Artemis 注册行与探测分支）。

## 行为

2026-12-05（07.3 脚本层；07.6 注册与配置语义，非整局行为）。

- `.asb` 3/3 解析至末字节（尾部剩余字节检查生效）：`system/save.asb` 12 项
  （2 label / 10 tag）、`system/script.asb` 185 项（42 / 143）、`system/ui.asb`
  304 项（50 / 254）；条目数与 07.1 探针一致。
- `.iet` 1/1：`system/first.iet` 38 项 = 5 label + 31 tag + 2 个 `[lua]` 块；
  5 个 label 按源顺序排列，行号取源行（首 label 位于第 4 行），`[lua]` 块内字节
  逐字保留（CRLF 不归一），`//` 注释行（含被注释掉的标签行）不产项。
- 失败路径（合成 fixture，均断言错误串带容器名与行号/项序号）：未知扩展名、无
  扩展名、`ASB` 魔数或长度不足、未知条目 type、声明长度未达首 NUL、长度内含内
  嵌 NUL、`.iet` 非 UTF-8。
- 幂等：同输入重复解析逐项相同，失败输入不产出部分标签流。
- 只读：两次目录清单 `cmp` 相同，且无文件新于时间戳
  （`READONLY_TREE_IDENTICAL=yes`、`READONLY_NO_NEW_FILES=yes`）。
- 07.6：`register` 后注册表含 `artemis`，重复注册被拒；`Factory::create` 两次
  产出的 `engine_id`/`snapshot_schema`/`diagnostics` 逐字节相同（未挂载时为
  `booted=false` 的 boot 契约，不继承前一次状态）；`snapshot` 返回
  `Unsupported` 而非空成功。整局行为（真实目录 boot 至首个 `[wt]`）由 07.7 的
  消费者证据承担，本记录不代其声明。

### 输入路径

样本字节由 `/tmp` 一次性脚本按 proposal 已记录的 `pf8` 记录布局与
`pad = SHA-1(file[7, 7 + u32@3))` 规则解出 749 个脚本条目，仅用于本叶证据；
crate 内的 `pfs::mount` 属 07.2，本叶未依赖。`.iet` 按本作实测的 UTF-8 解析，
非 UTF-8 具名失败（未采用 VNTranslationTools 对 `.art` 的 SJIS 默认读法；差异
与理由见 `crates/crysirror-artemis/src/script.LICENSE`）。

### 跨叶证据：条目名分隔符

四卷共 13,295 条记录，其中 13,294 条 name 字段含 `0x5C`（反斜杠），0 条含
`0x2F`（正斜杠），唯一无分隔符者是不带目录的 `system.ini`。这与 proposal「更正
07.1 探针一处」（称含 `/`、0 个含 `\`）相反，以字节为准；影响 07.2 的路径解析与
07.6 的勘误方向。07.2 发布 id 时已归一化为 `/`；07.6 在
`docs/native-api/artemis.md` 的勘误节保留该字节证据。

### 07.7 真实目录消费者证据（2026-12-05）

命令（本叶 worktree `/tmp/wt-art-077`；游戏根由 `ARTEMIS_CENSUS_GAME` 指定，未设
即具名报错退出，路径不入库）。整条命令退出 0：

```
touch /tmp/p2a-art-ro.stamp
find "$ARTEMIS_CENSUS_GAME" | LC_ALL=C sort > /tmp/p2a-art-ro.before
ARTEMIS_CENSUS_GAME=<游戏根> \
  cargo run --release -p crysirror-artemis --example artemis_census
```

- 挂载：`volumes=4`、`unique_names=13003`、`overridden=292`（13,295 条目录记录 −
  13,003 个发布名），与 `docs/native-api/artemis.md` 的「4 archives，13,003 unique
  names，292 patch overrides」逐字吻合。`pads_sha1_verified=4`：每卷按发布序最多
  取 8 个已知格式扩展名的条目，首个解密后命中自身签名的即计证（`\x89PNG` /
  `OggS` / `8BPS` / `RIFF` / JPEG SOI 之一），四卷全中，故
  `pad = SHA-1(index)` 由明文而非任何常量确认；存为明文的 `.mp4` 例外不参与该
  证明。
- 脚本：`scripts=746`、`asb_parsed=3`（3/3 解析至末字节）。`extension=` 行给分类
  计数：`.ast` 277 / `.ipt` 424 / `.lua` 44 / `.iet` 1 / `.asb` 3。
- 使用面：`clua_used=28`（带 `(` 的 `clua_used_paren=24`，余 4 为
  `e:debugSkip{…}` 一类表字面量调用）、`clua_used_off_static_table=5`（`debug` /
  `file` / `random` / `tag` / `var`）、`tags_defined=112`（`function tags.<名>`）、
  `tags_called=7`（`WA` / `del_cache` / `gotitle` / `loading` / `menu_on` /
  `notify` / `title`）、`ast_commands=23`（`text` 28,240、`name` 15,518、`vo`
  9,997 居首）、`native_tags_used=20`（`@`、`call`、`calllua`、`dialog`、`exit`、
  `flip`、`if`、`jump`、`load`、`lyc`、`lydel`、`lyprop`、`lytweendel`、`reset`、
  `return`、`seplay`、`sestop`、`stop`、`tag`、`wait`）；静态下界
  `static_tables=clua:44 tags:146`，离线名即 146/44 表的 Open 项，调用可见失败。
- boot：`canvas=1280x720 fps=60 boot=system/first.iet savepath=savedata`。
  `Machine::boot` 依 pack 自身 `system.ini` 载入 `system/first.iet`，经
  `[calllua system_initlua]`、`[calllua system_loadinglua]`（其中
  `e:include("system/init.lua")`）跑到首个 `[wt]`，示例本身打印
  `boot_first_wait=top:5`：label `top`、已执行 5 项，与 gated
  `test_real_boot_reaches_first_wait` 的断言（`top` / 5）逐字相同。示例的
  `now_ms` 取零时钟，故另一行报 `wait=0ms`。
- 只读两段式：运行前后两次 `find` 清单（9 条路径，含四卷、`savedata/` 与 exe）
  `cmp` 相同；`find -type f -newer /tmp/p2a-art-ro.stamp` 为空。探针的
  `FileSystem::write_atomic` 恒返回 `ReadOnly`，首个 `[wt]` 前的 5 项只有 `[lua]`
  与两个 `[calllua]`，未触达任何 host capability（`NoServices` 的拒绝均未命中）。
- 边界：同一命令核对 `crysirror-artemis/Cargo.toml` 只引 `crysirror-lua`、无
  `mlua` / `rlua` / `hlua` / `piccolo` 等第二套解释器；`upstream/main..HEAD` 对
  共享 crate 零文件差异，`crysirror-lua` 恰一条
  `lua: keep unknown string escapes in the 5.1 and LuaJIT dialects` 提交。

### 07.8 使用面契约与重名裁决（2026-12-05）

命令（本叶 worktree `/tmp/wt-art-078`；游戏根以 `ARTEMIS_CENSUS_GAME` 指定，路径不入库）：

```
cargo test -p crysirror-artemis --release --test vm
ARTEMIS_CENSUS_GAME=<游戏根> \
  cargo test -p crysirror-artemis --release --test vm \
    -- --exact test_real_boot_passes_first_wait --nocapture
```

- **使用面**：`artemis_used_surface_contract_complete` 冻结 07.7 清点的 20 个原生
  tag 与 28 个 `e:` 方法，逐名核对库存行、状态、证据（tag 引构造器注册的 handler
  RVA；方法引 `CLua` 名表偏移）与非实现项的原因；5 个表外方法恰为
  `var`/`tag`/`file`/`random`/`debug`。设置 `ARTEMIS_CENSUS_GAME` 时同一用例用
  `Census::run` 复算并逐名比对，未设置时只做静态面（冻结命令即此路径）。
- **原生 tag 分母更正**：构造器 RVA 0x148a70 注册 **152** 个名字 = 连续的 146 名
  表 + 6 个字面量（`var` 0x178380、`skip` 0x165a20、`lua` 0xb7ee0、`print`
  0x15ccb0、`rp` 0x15d5a0、`font` 0x15dca0）。`var`/`skip` 在框架内被实际发出
  （`system/init.lua:79-85,498`），故入表；余四名在语料中无脚本以 tag 形态发出，
  只入文档。
- **重名裁决**：`artemis_duplicate_tag_precedence_has_evidence` 对六个双属名逐条
  核对原生 handler RVA、框架 handler 的 `file:line` 与返回约定，并**驱动行为**：
  合成 boot 中 `tags.stop` 返回 1 时 `[stop]` 被消费（流继续到下一项），返回 0 时
  原生 `[stop]` 生效；`e:tag{"stop"}` 入队后**不经**过滤器而直接原生停止。
- **`var` 实现**：`name`/`data`/`system` 三属性（handler 0x178380 的字面量
  0x1784be/0x178514/0x178599）；`system=os|screen_width|screen_height` 为已立查询，
  其余 `system=` 具名失败。`e:var` 读同一张表，未设名返回 `"0"`
  （`system/adv/fileio.lua:262-267` 的 `p ~= "0"` 与 `image_sys.lua:31` 的
  `s.clickskip = "0"` 为据；属推断，登记 SATD）。
- **`flip` 实现**：handler 0x172810 只测停止标志并调用呈现，不读任何属性；宿主
  每 tick 呈现一帧，故其契约即该帧边界。
- **越过首个 `[wt]`**（gated，真目录只读双证同 07.7）：输出

  ```
  boot_passed_first_wait=top:6:error:system/first.iet:19 (label `top`, item 6): `[calllua function="system_dataloading"]` failed: [string "system/adv/fileio.lua"]:271: attempt to index a nil value (field 'persist')
  ```

  即：首个 `[wt]`（`top:5`）之后执行第 6 项 `[calllua system_dataloading]`，随后停在
  `pluto.persist` —— 引擎自带的 Pluto 序列化库在共享 Lua 宿主中不存在。这是下一位
  点，**未**伪造通过；用例只断言「已越过首等待」且「下一停点是具名脚本位置或具名
  契约」。`pluto` 缺口登记 `SATD-artemis-lua-pluto`，超出本叶（tag 面）写面。
- 编译：`cargo test -p crysirror-artemis --release` 全量 **47 passed / 0 failed**
  （adapter 3 / bindings 5 / pfs 12 / readme 2 / script 13 / vm 12）。

### 07.10 Pluto 值序列化（2026-12-06）

worktree `/tmp/wt-art-0710`，分支 `art-0710`，基线 `fork-main-integration@87d6e268`；
`ARTEMIS_CENSUS_GAME` 指向游戏根（只读双证，路径不入库）。命令与输出：

```
cargo test -p crysirror-artemis --release --test pluto
  test artemis_pluto_roundtrip_covers_recovered_tags ... ok
ARTEMIS_CENSUS_GAME=<游戏根> cargo test -p crysirror-artemis --release --test pluto \
  -- --exact artemis_pluto_reads_real_savedata --nocapture
  pluto_sample_detail=tag=BOWG version=1003 records=3 pluto_bytes=64744
  pluto_sample_detail=tag=BOWX version=1003 records=0 pluto_bytes=0
  pluto_sample_bytes=64744 files=saveg.dat:g.config,g.system,g.script:64744;system.dat::0
ARTEMIS_CENSUS_GAME=<游戏根> cargo test -p crysirror-artemis --release --test vm \
  -- --exact test_real_boot_passes_persist_gate --nocapture
  boot_passed_persist=top:7:error:queued tag (label `top`, item 4): tag `var`: \
  `system="fullscreen"` is Open: only `os`, `screen_width` and `screen_height` are \
  established system queries (handler 0x178380)
```

- **格式（静态）**：`pluto` 为 `启动程序.exe` 静态 C 模块（模块表 VA `0x89411c`，
  `persist` `0x641110` / `unpersist` `0x642ac0`）。线格式为 u32 头（`0,n` 空/整数或
  `1,index,kind` 新对象）+ kind 1 布尔 / 2 整数 / 3 f64 / 4 长度+字节 / 5 表
  （`marker=0`、元表值先于键值对、空值收尾）；索引按序列化顺序从 1 递增。语法与每条
  规则的地址见 `src/pluto.rs` 头注释与 `docs/native-api/artemis.md` 的 Pluto 节。
- **样本往返**：`saveg.dat` 解出 3 个 Pluto 值（`g.config` 2,266 B、`g.system`
  2,113 B、`g.script` 60,365 B，计 64,744 B），unpersist→persist **逐字节相等**；
  `system.dat` 由 `s.*` 字符串变量组成，不含 Pluto 值（0 字节，如实打印）。两原件的
  副本在临时目录内往返，原件前后字节相同、目录快照（名/长/mtime）不变。
- **boot 停点演进**：07.9 记 `top:6` 停于 `system/adv/fileio.lua:271`
  `pluto.persist` nil；本叶越过第 6 项 `[calllua system_dataloading]`，下一停点
  `top:7` 为 `var` 的 `system="fullscreen"` Open 契约（handler 0x178380），不再是
  persist 失败。
- **未恢复类型（具名失败，登记 `SATD-artemis-pluto`）**：重复/引用形式（非零表
  marker、重复或逆序对象索引）、函数、userdata、线程、kind 6–10/101。样本未出现：
  `saveg.dat` 三值共 1,903 个对象，索引严格递增，kind 仅 1/3/4/5。整数 0 按原生写法
  编成 `0,0` 并读回 nil（格式无法承载整数零）。
- **勘误**：07.8 节内「`pluto` 缺口登记 `SATD-artemis-lua-pluto`」——该条目已随
  07.9 前提证伪与本叶实现关闭（见 `SATD.md` 的 Closed 段），遗留分支转入
  `SATD-artemis-pluto`。

- **2026-12-06（07.11 `var` 系统查询门）**：`ARTEMIS_CENSUS_GAME=… cargo test
  --release --test vm -- --exact test_real_boot_passes_var_gate --nocapture` →
  `boot_passed_var_gate=top:7:error:queued tag (label `top`, item 41): native tag
  `chgmsg` is Open: message-container layout policy not established`。第 4 项
  `system="fullscreen"` 不再失败：`var` 处理器 `0x178380` 的四条比较链已逐键落契约
  （`os` 0x17a8d6→字面 `windows`；`screen_width` 0x17a94b / `screen_height`
  0x17a9be → 舞台尺寸 `[ecx+0x90]/[ecx+0x94]`；`fullscreen` 0x17aa31 → 窗口对象
  虚槽 `+0x54` → `0x126b90`，同一 vtable `+0x50` 以 `WS_POPUP`/`SetWindowPos`
  翻转该位）。`fullscreen` 的取值来自宿主真实窗口状态
  (`HostServices::window_fullscreen`)，未发布观察即按名 Open（不自设窗口模式）。
  合成锚 `artemis_var_system_queries_follow_the_native_handler` 覆盖四键回答、
  true/false 两态、无观察具名失败与未证键具名失败。下一停点为原生 tag `chgmsg`
  （消息容器布局策略未立，`Open`）。

### 07.13 `scetween` 场景过渡门（2026-12-06）

- **静态（`启动程序.exe` 只读，capstone 5.0.7）**：名字字面量在文件 `0x3d7190`
  （VA `0x7d8590`，位于连续名字表 `/font` 与 `prohibit` 之间）；构造函数在 RVA
  `0x14a1f8` `push 0x7d8590`、`0x14a219` `mov edx, 0x55e2c0`，随后 `0x5882f0`
  组对、`0x588300` 插入 → handler RVA **0x15e2c0**（与 07.12 的 `chgmsg`
  同址注册模式，`0x14a67b`/`0x562590` 可对照）。
- **语义（反汇编）**：`mode`（0x7de2b0）只认 `init`（0x7de518，比较于 0x15e348）
  与 `add`（0x7d8198，0x15e902），其余落 `0x16053d` 收尾（无操作）。`init` 按
  `type`（0x7de37c）清空列表：`in`/`out`/`show`/`hide`（比较 0x15e3dc/0x15e488/
  0x15e534/0x15e5e0）选 `[this+0x3550]`/`+0x3558`/`+0x3560`/`+0x3568` 的 map
  （键为当前容器 id `[this+0x3450]`，`0x57e8c0` 取 `operator[]`，begin=end 清空）；
  `backlog_down_in`/`backlog_down_out`/`backlog_up_in`/`backlog_up_out`
  （0x7de530/0x7de540/0x7de554/0x7de564）清空渲染器 `[[this+0x6c]+0x2bc]`/`+0x2c8`/
  `+0x2d4`/`+0x2e0` 三条指针向量。`add` 解析一条轨道并追加到同一列表：`param`
  （0x7de290）`left`/`top`/`alpha`/`xscale`/`yscale`/`rotate`（0x7d8008/0x7d8010/
  0x7d8060/0x7d8110/0x7d8118/0x7d8068）及 `entire*` 前缀（0x7de574/0x7de580/
  0x7d8024/0x7d80f0/0x7d8100/0x7d8050）；`ease`（0x7de594）按 0x15f030..0x15fd74
  顺序比较 31 个名字（`none`、`ease{in,out,inout}_{quad,cubic,quart,quint,expo,circ,
  sine,back,elastic,bounce}`，`none` 在 0x7de58c）；`diff`（0x7de770）以 `atof`
  0x6c879f 解析，`alpha` 除 255.0（0x85be00）、`xscale`/`yscale` 除 100.0
  （0x85bde4）；`time`（0x7de434）缺省回退 `msec`（0x7de780），与 `delay`
  （0x7de778）一起走 `atoi` 0x6cbcef；`randomdelay`（0x7de788）缺省或 `"0"`
  （0x7d7f1c）为假、其余为真。未列出的 `param` 保留默认槽 6 并被追加；未列出的
  `type` 在追加前再次比较（0x1600ce..0x1604f9），落收尾无操作。
- **契约实现**：`host_map` 行由 Open 改为 `Route::Control`，新增
  `SCETWEEN_HANDLER`/`SCETWEEN_ATTRIBUTES`/`SCETWEEN_EASES`；`vm.rs` 以
  `MessageTransitions`（容器四表）与 `BacklogTransitions`（渲染器四表）承接状态，
  `Machine::message_transitions`/`backlog_transitions` 暴露给证据测试。
- **合成锚**：`cargo test -p crysirror-artemis --release --test bindings -- --exact
  artemis_scetween_follows_the_native_handler` → `1 passed`。覆盖：`init` 建档并清空、
  `add` 追加两条（`alpha` -255→-1.0、`entireleft` 40、`msec` 回退 250、
  `randomdelay="1"`）、`xscale`/`yscale` 归一化（600→6.0、-100→-1.0）、
  `time="0.9"` 按 `atoi` 截为 0、第二次 `init` 清空、未知 `mode`/`type` 无操作、
  `backlog_*` 不入容器表、缺失/未知 `ease` 具名失败含 handler `0x15e2c0`。
- **gated boot（只读双证）**：`ARTEMIS_CENSUS_GAME=… cargo test --release --test vm --
  --exact test_real_boot_passes_scetween_gate --nocapture` →
  `boot_passed_scetween=top:7:error:queued tag (label `top`, item 50): native tag
  `save` is unsupported: no reason recorded`。第 42 项 `scetween` 不再阻断；下一停点
  如实为第 50 项 `save`（保存容器未接）。探针前后目录快照一致、文件 mtime 不晚于
  开始时刻。
- **未证分支**：`ease` 缺失或不在 31 个名字内时，处理器只在命中时写
  `[ebp-0xb0]`，未命中轨道携带未初始化序号——该分支按名失败（不自造 0）；播放这些
  轨道的绘制/补间路径未立，轨道仅作为解析后的状态保留。
