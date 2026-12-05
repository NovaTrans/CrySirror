# Artemis 适配器验证

2026-12-05。真实游戏目录与四卷归档均在仓外，只读访问；解出的脚本字节只落在
`/tmp`，不入库。本轮记录 07.3 脚本层；`pfs` 挂载（07.2）、绑定面（07.4）、VM
契约（07.5）、注册与文档（07.6）各自另有验证记录。

## 编译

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
  适配器不越界改写源码。
- 字节码头路由由合成用例钉住：`\x1bLua\x53…` / `\x1bLua\x51…` / `\x1bLJ…` 首字节
  经共享 `load_any`，报格式加载器错误（`LUAC_DATA`、`not a Lua 5.1 binary
  chunk`、`truncated LuaJIT dump`），不落入源码编译器。真样本零字节码（0 个
  `\x1b` 首字节），与 07.1 探针一致。

## 行为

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
07.6 的勘误方向，本叶未改这两处，报 Ω。
