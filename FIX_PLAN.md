# rrm 修复计划（可执行 · 带进度跟踪）

> 版本：v1（2026-12-15）｜ 对应审查报告：`REVIEW_REPORT.md`（v2）
> 目标：按阶段修复审查报告中确认的问题；**任何人拿到本文件即可按任务卡推进，无需重新通读全部源码**。
> 说明：阶段 0–3 全部任务均已完成（`[x]`），完成日期/提交/验证摘要见 §3 看板与各任务卡“进度记录”。

---

## 0. 如何使用本计划

### 0.1 状态图例

| 标记 | 含义 |
|---|---|
| `[ ]` | 待办 |
| `[~]` | 进行中（在看板"负责人/开始日期"填上） |
| `[x]` | 完成（填"完成日期 / 提交 / 验证摘要"） |
| `[!]` | 阻塞（在"备注"写清阻塞原因与需要谁决策） |
| `[-]` | 取消 / 不适用（写明理由） |

### 0.2 推进规则

1. **一次只做一张任务卡**（或卡片内明确标注"可独立先做"的子项）。先读卡片"涉及位置 + 现状 + 改法"，再打开对应文件；卡片已给出所需上下文与行号，不需要通读仓库。
2. 依赖未完成的卡片不要开工（见 §3 看板的"依赖"列）；`T0.1/T0.2` 必须先完成（没有可编译环境与基准就无法验收）。
3. 每完成一张卡：
   - 把卡片标题行与卡片末尾"进度记录"改为 `[x]`，写日期、提交号、验证命令与关键数字；
   - 更新 §3 看板对应行（状态/完成日期/提交/备注）；
   - 若实现与卡片设计不同，在 §8"决策记录"新增一条 `D-n`，并回写卡片"改法"。
4. 每个阶段结束检查"里程碑门禁"（§3.2），全过才进入下一阶段。
5. 任何性能改动必须给出**同机、同语料、改前/改后**的 `scripts/bench.py` 结果（§9.A）；没有基准数字的性能任务不算完成。
6. 行为/安全改动必须补测试（卡片"新增测试"列）；测试不能依赖污染真实回收站或真实卷根删除。

### 0.3 任务卡字段说明

`优先级`（P0 最高）｜`预计`｜`依赖`｜`对应报告`｜`涉及位置`（文件:行号，基于 commit `9e3d23d`）｜`现状`（摘录/描述）｜`改法`（可直接照写的代码/步骤）｜`边界与坑`｜`验收标准`｜`新增测试`｜`进度记录`。

---

## 1. 环境与命令

### 1.1 当前环境异常（T0.1 要解决）

- `cargo --version` 正常（cargo 1.100.1），但 `rustc --version` 报：
  `error: the 'rustc.exe' binary, normally provided by the 'rustc' component, is not applicable to the 'stable-x86_64-pc-windows-msvc' toolchain`
- 原因：`~/.rustup/toolchains/stable-x86_64-pc-windows-msvc/bin/` 下只有 `cargo/cargo-clippy/clippy-driver/cargo-fmt/rustfmt`，**缺 `rustc.exe`**；`~/.rustup/tmp/` 有未完成的更新残留。
- 恢复命令（任选其一）：
  ```bash
  rustup component add rustc --toolchain stable-x86_64-pc-windows-msvc
  # 若上面失败：
  rustup toolchain uninstall stable-x86_64-pc-windows-msvc
  rustup toolchain install stable-x86_64-pc-windows-msvc --component rustc,cargo,clippy,rustfmt
  ```
- 恢复后确认 `rustc --version` ≥ 1.88（见 T1.12 MSRV）。

### 1.2 常用命令

```bash
cargo build                                   # debug
cargo build --release                         # 产物 target/release/rrm.exe
cargo test                                    # 97 个用例（preserve-root 默认跳过；Git 存在则跑差分）
cargo test --release                          # 注意 release panic=abort
cargo clippy --all-targets -- -D warnings
cargo fmt --check
RRM_TEST_ROOT=1 cargo test preserve_root      # 真删测试，谨慎
python scripts/bench.py --quick               # T0.2 落地后的快速基准
```

### 1.3 只读验证工具（无 rustc 时也能跑）

- `target/release/rrm.exe --version` / `--help` 可直接运行。
- 行为探针用 Python：`nt._getfullpathname`（路径归一化）、`ctypes` 调 `GetFinalPathNameByHandleW`、解析 PE 导入表（脚本见 §9.C）。
- 基准脚本 §9.A（约 120 行，无第三方依赖）。

---

## 2. 代码地图与不变量（速查）

### 2.1 模块职责

| 文件 | 行数 | 职责 | 关键函数（行号，commit `9e3d23d`） |
|---|---|---|---|
| `src/main.rs` | 420 | 入口、参数分发、询问/输出、护栏 | `run` 38、`remove_operand` 103、`remove_dir_tree` 217、`recycle_one` 252、`Reporter` 273、`allow` 306、`print_removed` 330、`report` 338、`reason` 347、`ask` 358、`absolute` 371、`operand_ends_with_dot` 376、`is_volume_root` 382 |
| `src/cli.rs` | 294 | GNU 风格参数解析 | `HELP` 7、`Interactive` 46、`Options` 53、`default_threads` 85、`parse` 96、`next_value` 190、`parse_threads` 196 |
| `src/paths.rs` | 326 | Windows/Git Bash/WSL 路径映射与回显 | `Flavor` 19、`Mapped` 33、`show` 43、`render` 66、`base` 83、`map` 102、`is_drive` 194、`from_slash_drive` 203、`wsl_bases` 227 |
| `src/purge.rs` | 778 | 并行/顺序删除引擎 + 自适应并发 | 常量 23-34、`ItemKind` 36、`Plan` 56、`Report` 66、`Sink` 75、`delete_file`/`delete_dir` 93-109、`remove_writable` 111、`Node` 155、`Task` 165、`Queue` 171、`Pace`/`Timing` 183-200、`Walk` 202、`remove_tree` 221、`work` 301、`next` 331、`empty` 370、`remove` 426、`done` 468、`leave` 505、`paced` 513、`Frame` 547、`remove_tree_seq` 556、`pace_of` 664、`grow` 703 |
| `src/recycle.rs` | 298 | 回收站快路径（改名 + `$I`） | `VERSION` 25、`PROBE_RECORDS` 27、`NOTIFY_ITEMS` 29、`Drive` 32、`Batch` 45、`new` 58、`recycle` 72、`finish` 129、`check_volume` 153、`layout_ok` 176、`place` 213、`extension` 244、`free_names` 253、`encode` 283 |
| `src/win.rs` | 971 | 手写 Win32/NT 声明与封装 | 常量 18-58、`FindData` 70、`UnicodeString` 92、`ObjectAttributes` 100、`IoStatusBlock` 112、`Child` 244、`Kind` 251、`wide` 262、`verbatim` 275、`plain` 293、`drive_root` 311、`list` 324、`open_dir` 395、`Dir` 414、`Dir::remove_file` 423、`attributes` 491、`tree_size` 503、`move_no_replace` 529、`fixed_ntfs` 548、`is_solid` 583、`user_sid` 640、`own_bin` 737、`hold_folder` 750、`bin_settings` 784、`policy_allows` 861、`notify_removed` 879、`update_bin_icon` 888、`Background` 909、`process_cpu_time` 934、`install_cancel_handler` 964 |

### 2.2 关键常量（改动前先看）

| 常量 | 值 | 位置 |
|---|---|---|
| `PARALLEL_MIN` | 64 | `purge.rs:23`（少于 64 个文件不切分片） |
| `CHUNK` | 16 | `purge.rs:25` |
| `WINDOW` | 128 | `purge.rs:27` |
| `MAX_CPU_GROWTH` | 2.0 | `purge.rs:31` |
| `MISSES_BEFORE_SETTLE` | 2 | `purge.rs:34` |
| 线程上限 | CLI 1..=64，引擎 `clamp(1, 32)`，默认 `min(核数, 4)` | `cli.rs:198`、`purge.rs:264`、`cli.rs:85-87` |
| `PROBE_RECORDS` | 8 | `recycle.rs:27` |
| `NOTIFY_ITEMS` | 64 | `recycle.rs:29` |

### 2.3 数据结构与不变量

- `Child { name: OsString, attrs: u32, size: u64, kind: Kind }`（`win.rs:244`）；`Kind::{Dir, File, DirLink}`。`DirLink` = 任何带 `ATTR_REPARSE` 的目录（**过宽，见 F-4**）。
- `Node { path: PathBuf, parent: Option<usize>, left: usize, failed: bool }`（`purge.rs:155`）：`left` = 未完成子项（子目录 + 文件分片 + 1 个自身）；归零者负责删目录并向上 `done(parent)`。
- `Task::{Folder(usize), Files(usize, PathBuf, Vec<Child>)}`（`purge.rs:165`）。
- `Queue { nodes, folders, files, active, allowed, failed, cancelled }`（`purge.rs:171`）；`active` = 正在执行的任务数，`allowed` = 自适应并发上限。
- `Walk { queue: Mutex<Queue>, changed: Condvar, progress, across, one_file_system, pace, most }`（`purge.rs:202`）；`across = win::is_solid(path)`（SSD 才让 helper 取子目录）。
- `Pace(Mutex<Timing>)`，`Timing { base_cpu, best_rate, best_allowed, misses, count, window_start, cpu_last, settled }`（`purge.rs:183-200`）。
- `Dir(isize)`（`win.rs:414`）是打开的目录句柄，`Drop` 调 `CloseHandle`；`Dir::remove_file` 用 `NtOpenFile(RootDirectory=handle)` + `FILE_DISPOSITION_INFORMATION(13)`。
- `Mapped { path: PathBuf, flavor: Flavor, original: String }`（`paths.rs:33`）；`show()` 每次调 `base()` → `std::path::absolute`。
- `Batch`（`recycle.rs:45`）：`sid`、`policy`、`volumes: HashMap<root, Volume>`、`layouts`、`moved: Vec<(PathBuf,bool)>`。
- **不变量**：
  - 并行引擎只在 `force && !verbose && interactive == Never` 时进入（P-3 将放宽）。
  - `done()` 里 `nodes[node].left` 归零才删目录；`nodes[node].path` 用 `mem::take` 取走。
  - `remove_operand` 里 `path = absolute(&map.path)`，`native = verbatim(&path)`；所有 FS 操作用 `\\?\`。
  - `ask()` 只在 `-i` 或（`!force && 只读 && stdin 是终端`）时发生。

### 2.4 删除调用链

```
main::run ─► 映射操作数 ─► preserve-root 过滤 ─► -I 询问 ─► for entry { remove_operand }
remove_operand ─┬─ 非目录 ─► allow ─► (batch ? recycle_one : delete_file / fs::remove_dir)
                ├─ 目录 & !recursive & !dir ─► "Is a directory"
                ├─ 目录 & -d ─► allow ─► (batch ? recycle_one : fs::remove_dir)   ← F-1/F-3 所在
                └─ 目录 & recursive ─► (batch ? allow+recycle_one : -i descend 询问 + remove_dir_tree)
remove_dir_tree ─┬─ fast ─► purge::remove_tree（并行引擎，含监控线程/自适应）
                 └─ 其余 ─► purge::remove_tree_seq（顺序，Reporter 询问/输出）
```

### 2.5 现有测试与基线

- 测试：97 个 `#[test]`（单测 25：cli 8、main 3、paths 8、purge 6；集成 72：basic 17、diff 17、engine 6、guards 7、interactive 8、links 6、paths 11）。`rm_diff_gitbash.rs` 依赖 `C:\Program Files\Git\usr\bin\rm.exe`，找不到自动跳过；`preserve_root_refuses_a_volume_root` 需 `RRM_TEST_ROOT=1`。
- 基线（i7-10875H / Win11 / Defender RTP 关；20 目录 × 200 文件 = 4,000 文件；详见报告 §1.2）：
  `-rf` 默认 **3.08 s** ｜ `-j 1` 6.05 s ｜ `-j 8` 2.99 s ｜ `-j 16` 2.86 s ｜ `-r`（stdin=null）**7.01 s** ｜ `-r -v` 6.98 s ｜ `cmd rd` 5.88 s ｜ 2,000 只读文件 3.55 s vs 普通 1.46 s ｜ 300 操作数 `-f` 724 ms。

---

## 3. 进度总览

### 3.1 看板（完成一项改一项）

| 任务 | 阶段 | 优先级 | 依赖 | 状态 | 预计 | 实际 | 负责人 | 完成日期 | 提交 | 备注 |
|---|---|---|---|---|---|---|---|---|---|---|
| T0.1 恢复 Rust 工具链并跑通基线测试 | 0 | P0 | — | `[x]` | 0.5h | 1.5h | | 2026-12-15 | chore(scripts): 基准/探针脚本与工具链基线 | 工具链损坏，重装 stable（rustc 1.100.1）；97 测试全绿 |
| T0.2 基准脚本 `scripts/bench.py` | 0 | P0 | — | `[x]` | 2h | 0.5h | | 2026-12-15 | chore(scripts): 基准/探针脚本与工具链基线 | `--quick` 基线已存 bench-results/ |
| T0.3 行为探针脚本 `scripts/probe.py` | 0 | P1 | — | `[x]` | 1h | 0.5h | | 2026-12-15 | chore(scripts): 基准/探针脚本与工具链基线 | 支持观察/`--check` 两种模式 |
| T1.1 重写 `. / ..` 护栏（S-1） | 1 | P0 | T0.1 | `[x]` | 2h | 1h | | 2026-12-15 | fix(guard): 按 Win32 归一化规则拒绝 . / .. 的全部等价写法 | 7 种写法 + 纵深防御 |
| T1.2 S-2 止血：限定回退条件 | 1 | P0 | T0.1 | `[x]` | 1h | 0.5h | | 2026-12-15 | fix(purge): 仅在相对删除走不通时回退全路径（S-2 止血） | 新增 may_fallback_to_path 单测 |
| T1.3 卷根判断改用最终路径（S-3） | 1 | P0 | T0.1 | `[x]` | 1.5h | 1h | | 2026-12-15 | fix(guard): 卷根判断改用 GetFinalPathNameByHandleW（S-3） | GLOBALROOT 实测被拒 |
| T1.4 Ctrl+C 全路径生效 + 退出码 130 + help（F-2） | 1 | P0 | T0.1 | `[x]` | 1.5h | 0.5h | | 2026-12-15 | fix(cli): Ctrl+C 取消覆盖操作数循环与回收站，退出码 130 优先（F-2） | 未做控制台信号集成测试 |
| T1.5 `-d --recycle` 空目录检查（F-3） | 1 | P1 | T0.1 | `[x]` | 0.5h | 0.3h | | 2026-12-15 | fix(main): -d --recycle 先检查目录为空（F-3） | 不触碰真实回收站 |
| T1.6 `-f` 映射失败静默 + 错误文案去重（F-5） | 1 | P1 | T0.1 | `[x]` | 0.5h | 0.3h | | 2026-12-15 | fix(cli): -f 忽略映射失败的操作数，映射错误不再重复操作数（F-5） | 2 个新集成用例 |
| T1.7 只读目录：顺序路径与 `-d` 用 `delete_dir`（F-1） | 1 | P0 | T0.1 | `[x]` | 1h | 0.4h | | 2026-12-15 | fix(purge): 顺序路径与 -d 删除只读目录时清理只读属性（F-1） | Git rm 差分通过 |
| T1.8 `-I` 计数用全部操作数（F-6） | 1 | P1 | T0.1 | `[x]` | 0.5h | 0.2h | | 2026-12-15 | fix(cli): -I 按全部操作数计数（F-6） | 3 有效 + 1 不可映射用例 |
| T1.9 文案/杂项：`--permanent`、`-j` 统一、`SHCNE_UPDATEDIR`、`list` 边界（F-15/R-2/R-5） | 1 | P1 | T0.1 | `[x]` | 1h | 0.5h | | 2026-12-15 | fix: 回收站文案/通知、-j 上限统一 32、list 边界（F-15） | 4 项小修 |
| T1.10 默认关闭后台 I/O 模式 + `--nice`（P-7） | 1 | P1 | T0.2 | `[x]` | 2h | 0.4h | | 2026-12-15 | perf(purge): 默认不再进入后台 I/O 模式，新增 --nice（P-7） | 基准无退化（噪声内） |
| T1.11 shell32/advapi32 按需加载 + `crt-static`（P-11） | 1 | P1 | T0.1 | `[x]` | 3h | 1h | | 2026-12-15 | perf(win): shell32/advapi32 按需从 System32 加载，启用 crt-static（P-11） | 导入表只剩 4 个 DLL |
| T1.12 MSRV 1.88 + 补 LICENSE（E-1/E-2） | 1 | P1 | T0.1 | `[x]` | 0.5h | 0.2h | | 2026-12-15 | chore: 修正 MSRV 为 1.88 并补 AGPL-3.0 LICENSE（E-1/E-2） | LICENSE 来自 SPDX 文本 |
| T2.1 脚本 `-r` 走并行 + 顺序路径开销（P-3） | 2 | P0 | T0.2, T1.7 | `[x]` | 3h | 0.6h | | 2026-12-15 | perf(main): 脚本 -r 走并行引擎，缓存 base 并缓冲 -v 输出（P-3） | 2.29×（6455→2820 ms） |
| T2.2 共享父目录句柄 + 自适应 CHUNK（P-4） | 2 | P1 | T0.2 | `[x]` | 2h | 0.4h | | 2026-12-15 | perf(purge): 同一目录文件分片共用父目录句柄，分片自适应（P-4） | 基准噪声内 |
| T2.3 锁热点与惊群（P-5） | 2 | P1 | T0.2 | `[x]` | 2h | 0.4h | | 2026-12-15 | perf(purge): 删除计数无锁快路径、进度批量提交、按需唤醒（P-5） | 噪声内（复核 2780 ms） |
| T2.4 删除语义 Ex：POSIX + IGNORE_READONLY（P-2/F-10） | 2 | P0 | T0.2 | `[x]` | 3h | 0.5h | | 2026-12-15 | perf(win): 删除改用 FileDispositionInformationEx（POSIX + 忽略只读）（P-2/F-10） | 只读 4037→1386 ms（2.9×） |
| T2.5 文件名 `Box<[u16]>`（P-6） | 2 | P1 | T0.2 | `[x]` | 3h | 0.4h | | 2026-12-15 | perf(win): 目录条目名改为 Box<[u16]>，删除不再二次转码（P-6） | 单目录基准噪声内 |
| T2.6 监控线程 Condvar + 懒 spawn（P-8） | 2 | P1 | T0.2 | `[x]` | 1.5h | 0.2h | | 2026-12-15 | perf(purge): 监控线程改用 Condvar 即时退出（P-8） | 基准噪声内 |
| T2.7 单句柄目录引擎（P-1 + S-2 根治 + F-4 基础） | 2 | P0 | T2.2, T2.4, T2.5, T0.2 | `[x]` | 3–5d | 1.2h | | 2026-12-15 | perf(win,purge): 单句柄目录引擎（NtQueryDirectoryFile + 句柄删目录）（P-1/S-2/F-4） | 基准噪声内，S-2 回退不再覆盖目录 |
| T2.8 多操作数并行 / 多根 Walk（P-9） | 2 | P2 | T2.7 | `[x]` | 1d | 0.5h | | 2026-12-15 | perf(purge,main): 多根遍历合并连续递归目录操作数（P-9 方案 1+3） | 行为一致，基准噪声内 |
| T2.9 自适应调速改进（P-10） | 2 | P2 | T0.2, T2.3 | `[x]` | 4h | 0.8h | | 2026-12-15 | perf(purge): 自适应调速按时间窗评估、记录有效并发并周期试探，默认上限 8（P-10） | 默认 3026 ms，-j4 对比噪声内 |
| T2.10 回收站 `tree_size` 限值/取消/头部读（P-12） | 2 | P2 | T0.1 | `[x]` | 2h | 0.3h | | 2026-12-15 | perf(recycle): tree_size 支持上限提前返回，$I 头部按 8 字节读（P-12） | 单测覆盖 |
| T3.1 重解析点按 tag 判定（F-4/R-6） | 3 | P1 | T2.7 | `[x]` | 2h | 0.4h | | 2026-12-15 | fix(win,main,recycle): 重解析点按 tag 判定链接/云占位符（F-4） | 单测覆盖 |
| T3.2 `--one-file-system` 语义与提示（F-7） | 3 | P1 | T3.1 | `[x]` | 3h | 0.5h | | 2026-12-15 | fix(purge,win): --one-file-system 只跳过跨卷挂载点，同卷链接照常删（F-7） | junction 用例 + 单测 |
| T3.3 询问措辞（F-8） | 3 | P2 | T0.1 | `[x]` | 1.5h | 0.3h | | 2026-12-15 | fix(main): 空文件/只读写保护询问措辞对齐 GNU rm（F-8） | 差分用例通过 |
| T3.4 输出分隔符 + quotearg 转义（F-9/S-6） | 3 | P1 | T0.1 | `[x]` | 3h | 0.6h | | 2026-12-15 | fix(main,paths): -v 分隔符随操作数风格，输出名按 shell 转义（F-9/S-6） | 单测+路径用例 |
| T3.5 argv[0] 程序名 + `OsString` 操作数（F-11/F-12） | 3 | P2 | T0.1 | `[x]` | 4h | 0.7h | | 2026-12-15 | fix(main,cli,paths): 程序名取 argv[0]，操作数保留 OsString（F-11/F-12） | 改名 rm.exe 用例通过 |
| T3.6 长选项严格解析 + 前缀缩写 + `=all`（F-13） | 3 | P2 | T0.1 | `[x]` | 2h | 0.6h | | 2026-12-15 | fix(cli,main): 长选项严格拒绝带值、支持前缀缩写与 --preserve-root=all（F-13） | 单测+护栏用例 |
| T3.7 `//server/share` 支持、拒绝 `\\.\`（F-14） | 3 | P2 | T0.1 | `[x]` | 1h | 0.2h | | 2026-12-15 | fix(paths): 支持 //server/share 正斜杠 UNC，明确拒绝设备路径（F-14） | 单测覆盖 |
| T3.8 WSL 映射显式化/歧义消除（S-5） | 3 | P1 | T0.1 | `[x]` | 2h | 0.3h | | 2026-12-15 | fix(paths): WSL 前缀缓存与发行版名校验，Git Bash 下不探测 WSL（S-5） | 单测覆盖 |
| T3.9 回收站完善与测试（R-1..R-8/E-3） | 3 | P0 | T0.1 | `[x]` | 1d | 0.8h | | 2026-12-15 | fix(recycle): 放置重试/错误区分、抽查 64 条、单测与门控集成测试（R-1..R-8/E-3） | 单测 51 + 门控用例 |
| T3.10 测试补齐 + CI + 基准冒烟（E-3..E-8） | 3 | P1 | 各对应任务 | `[x]` | 1d | 0.6h | | 2026-12-15 | test: 补齐差分/尾点断言、CI 工作流与基准归档（E-3..E-8） | 152 用例全绿 + CI yml |

### 3.2 里程碑门禁

- **M1（阶段 1 完成）**：`cargo test` 全绿（新增用例含 S-1 全部写法）；`rrm -f ""` 退出 0；`rrm -r` 删只读目录成功；`\\?\GLOBALROOT\...` 被拒绝；`--help` 含 130；PE 导入表无 `SHELL32.dll`/`VCRUNTIME140.dll`；`rust-version=1.88`；仓库有 `LICENSE`。
- **M2（阶段 2 完成）**：同机基准：`-r` ≈3.1 s、只读负载 ≈1.5 s、`-rf` 默认 ≤3.08 s、TTY 短任务尾延迟 <50 ms；持有 `FILE_SHARE_DELETE` 句柄时 `-rf` 成功；`open_dir` 调用次数 = 目录数；全部测试通过。
- **M3（阶段 3 完成）**：用例 ≥120；OneDrive/ProjFS 目录 `-rf` 成功（或按 tag 判定单测覆盖）；`-rv build/` 输出与 GNU 同形；`-i` 空文件措辞一致；回收站单测 + 门控集成测试通过；CI 绿灯。

---

## 4. 阶段 0 任务卡（准备）

### T0.1 恢复 Rust 工具链并跑通基线测试 `[x]`

- **优先级/预计/依赖**：P0 / 0.5h / —
- **步骤**：
  1. 按 §1.1 恢复 `rustc`（`rustup component add rustc --toolchain stable-x86_64-pc-windows-msvc`，失败则重装工具链）。
  2. `rustc --version` 确认 ≥ 1.88；`cargo test` 记录通过数（预期 97 个中约 96 执行：`preserve_root_refuses_a_volume_root` 默认跳过；Git 在则 17 个差分执行）；`cargo clippy --all-targets -- -D warnings` 记录现状（可能有既存告警，记录下来作为基线，不在本任务修）。
- **验收**：三条命令可跑；把输出摘要写入下方进度记录。
- **进度记录**：2026-12-15 完成。原工具链 `rustc.exe` 与 `rust-std` 均损坏（`component rustc is up to date` 但文件缺失），执行 `rustup toolchain uninstall stable-x86_64-pc-windows-msvc` 后重新 `rustup toolchain install ... --component rustc,cargo,rust-std,clippy,rustfmt` 恢复（rustc 1.100.1 / cargo 1.100.1）。
  - `cargo test`：25 单测 + 72 集成 = **97 passed, 0 failed**。
  - `cargo clippy --all-targets -- -D warnings`：基线有 1 个新 lint（`tests/common/mod.rs:59` `useless_borrows_in_formatting`），已在本提交修复，现 clippy 干净。
  - `cargo build --release`：331,776 字节。

### T0.2 基准脚本 `scripts/bench.py` `[x]`

- **优先级/预计/依赖**：P0 / 2h / —
- **目的**：让报告 §1.2 的语料可一键重建与计时，所有性能任务验收都用它。
- **脚本要求**（完整参考实现见 §9.A）：
  - 语料：`flat`（1 目录 × N）、`many`（D 目录 × N）、`readonly`（`many` 全只读）、`deep`（200 层）；
  - 命令：`rrm -rf`、`-rf -j 1`、`-rf -j 8`、`-r`（stdin=null）、`-r -v`（stdout=null）、`-d`/只读、`cmd rd`（可选）；
  - 每组重建后计时，默认 2–3 次取中位数；输出 Markdown 表 + JSON 到 `bench-results/<utc>.json`；`--quick` 用 4,000 文件快速冒烟；`--baseline <json>` 对比输出变化百分比。
- **验收**：在 commit `9e3d23d` 上跑 `python scripts/bench.py --quick`，数字与报告 §1.2 同量级（±20% 内）；脚本只删 `%TEMP%\rrm-bench-work` 下自建目录。
- **进度记录**：2026-12-15 完成。基线（`bench-results/20261215-092923.json`，4,000 文件/20 目录，2 次中位）：`-rf` 2718 ms ｜ `-j 1` 5593 ms ｜ `-j 8` 2698 ms ｜ `-r`（stdin=null）**6622 ms** ｜ `-rv` 6903 ms ｜ flat `-rf` 2698 ms ｜ 只读普通 1467 ms ｜ **全只读 3968 ms**。

### T0.3 行为探针脚本 `scripts/probe.py` `[x]`

- **优先级/预计/依赖**：P1 / 1h / —
- **目的**：把报告 §5.A 的只读/标记文件探针固化，回归护栏与 GNU 对齐。
- **内容**（参考 §9.B）：`GetFullPathNameW` 表、`rrm -d <怪操作数>` 是否试图删 cwd（期望拒绝）、`rrm -f ""`/`rrm -f /definitely/not/here` 退出码、`-i` 空文件措辞 vs Git rm、`-rv build/` 输出 vs Git rm、`--force=yes`/`--preserve-root=all`/`--rec` 解析、PE 导入表。全部在临时目录、无破坏性删除。
- **进度记录**：2026-12-15 完成。修复前观察结果与报告 §5.A 一致（全部 FAIL）：`-f ""`/`-f /definitely/not/here` 退出 1；7 种 dot 写法未被拒绝；只读目录 `-r`/`-d -f` 失败；`-I` 不询问；空文件措辞 `regular file`；`-rv build/` 输出 `build\obj\x.o`；`--force=yes` 接受；`-d --recycle` 把非空目录移入回收站（**注意**：观察模式已加门控，仅 `--check` 时运行该项）；静态导入 SHELL32/ADVAPI32/VCRUNTIME140。

---

## 5. 阶段 1 任务卡（止血）

### T1.1 重写 `. / ..` 护栏（S-1） `[x]`

- **优先级/预计/依赖**：P0 / 2h / T0.1 ｜ **对应报告**：S-1
- **涉及位置**：`src/main.rs:110`（调用点）、`src/main.rs:376-380`（`operand_ends_with_dot` 及单测 391-402）
- **现状**：
  ```rust
  fn operand_ends_with_dot(text: &str) -> bool {
      let trimmed = text.trim_end_matches(['\\', '/']);
      let last = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
      last == "." || last == ".."
  }
  ```
  `...`、`....`、`. `、`.. `、`C:`、`C:.`、`C:..` 都返回 false；随后 `absolute()`（`GetFullPathNameW`）把它们归一化成 cwd / 父目录，`-rf` 会清空它们。
- **改法**：
  1. 用下面的 `refuses_dot` 替换 `operand_ends_with_dot`，调用点 `if operand_ends_with_dot(&map.original)` 改为 `if refuses_dot(&map.original)`：
     ```rust
     fn refuses_dot(original: &str) -> bool {
         if original.starts_with(r"\\?\") {
             // verbatim 路径不归一化：只拒绝严格以 . / .. 结尾的路径段
             let last = original.trim_end_matches('\\').rsplit('\\').next().unwrap_or("");
             return last == "." || last == "..";
         }
         let trimmed = original.trim_end_matches(['\\', '/']);
         if trimmed.is_empty() {
             return false; // 裸 "/" 由 paths::map 报错
         }
         let bytes = trimmed.as_bytes();
         // X:\ 是卷根（交给 preserve-root）；单独的 X: 是盘符相对路径（= 该盘当前目录），拒绝
         if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
             return trimmed.len() == original.len();
         }
         let last = trimmed.rsplit(['\\', '/', ':']).next().unwrap_or("");
         // Win32 会剥掉每段末尾的 '.' 和 ' '：剥完为空 ⇒ 实际就是 '.' 或 '..'
         last.trim_end_matches(['.', ' ']).is_empty()
     }
     ```
  2. 纵深防御（可选但建议）：在 `remove_operand` 里 `let path = absolute(&map.path);` 之后，若操作数是相对写法（不以 `/`、`\`、`X:` 开头）且 `path` 等于 `current_dir` 或是其祖先，按同样文案拒绝并返回 1。比较时把路径转小写字符串比较（Windows 大小写不敏感）。
  3. 更新单测：`assert!(!operand_ends_with_dot("..."))` 改为断言 `refuses_dot("...")` 为 true；补齐下表。
- **边界与坑**：
  - `C:\` / `C:/` 必须仍返回 false（由 preserve-root 报 `it is dangerous...`），不能变成 "refusing to remove '.' or '..'"。
  - `\\?\C:\dir\...` 是合法真实名字（verbatim 不归一化），必须允许。
  - `foo.`、`foo ` 不是护栏目标（Win32 归一化为 `foo`），允许。
  - `C:dir`（盘符相对目录）是普通相对路径，允许；`C:..\foo` 归一到父目录下的 foo，允许（等价 `../foo`）。
  - `rrm -rf ...` 实测会清空 cwd 后因 cwd 被占用报 32；修复后必须在解析/绝对化之前拒绝。
- **验收标准**：`rrm -r -- ...`、`....`、`. `、`.. `、`C:`、`C:.`、`C:..` 均退出 1、stderr 含 `refusing to remove '.' or '..' directory`、同目录标记文件不被删；`C:\` 仍报 preserve-root；`\\?\…\...` 真实文件可删。
- **新增测试**：
  - `main.rs` 单测：上述 7 种为 true；`C:\`、`C:/`、`a`、`foo.`、`foo `、`C:dir`、`C:..\foo`、`\\?\C:\dir\...` 为 false；`\\?\C:\dir\.` 为 true。
  - `tests/rm_guards.rs`：对 7 种写法在沙盒 cwd 下跑 `rrm -r -- <op>`，断言退出 1、文案、`keep.txt` 仍在；新增 verbatim `...` 文件删除用例。
- **进度记录**：2026-12-15 完成。`operand_ends_with_dot` 替换为 `refuses_dot`（含 verbatim 分支、盘符根放行、盘符相对拒绝），并加第二层 `is_relative_operand` + `is_cwd_or_ancestor` 纵深防御；单测 10 个断言、集成测试 `win32_normalized_dot_forms_are_refused` / `a_drive_root_is_still_handled_by_preserve_root` / `a_verbatim_triple_dot_name_is_a_real_name` 通过。`cargo test` 101 passed（26 单测 + 75 集成），`cargo clippy` 干净。

### T1.2 S-2 止血：限定全路径回退条件 `[x]`

- **优先级/预计/依赖**：P0 / 1h / T0.1 ｜ **对应报告**：S-2（止血部分）
- **涉及位置**：`src/purge.rs:439-449`（并行 `remove`）、`src/purge.rs:632-642`（顺序 `remove_tree_seq`）
- **现状**：
  ```rust
  Some(handle) => handle.remove_file(&child.name)
      .or_else(|_| remove_writable(&dir.join(&child.name), unlink_file)),
  // 顺序：
  let result = quick.or_else(|_| delete_file(&path));
  ```
  任何错误（NotFound / 共享冲突 / 目录被换成 junction 导致的找不到）都会回退到全路径删除，而全路径删除会跟随重解析点。
- **改法**：新增
  ```rust
  /// 只有"相对删除这条路本身走不通"才回退全路径；NotFound/共享冲突等直接上报。
  fn may_fallback_to_path(e: &io::Error) -> bool {
      matches!(e.kind(), io::ErrorKind::PermissionDenied)
          || matches!(e.raw_os_error(), Some(50 | 87)) // ERROR_NOT_SUPPORTED / ERROR_INVALID_PARAMETER
  }
  ```
  并行：`handle.remove_file(&child.name).or_else(|e| if may_fallback_to_path(&e) { remove_writable(&dir.join(&child.name), unlink_file) } else { Err(e) })`；
  顺序：`quick.or_else(|e| if may_fallback_to_path(&e) { delete_file(&path) } else { Err(e) })`。
  注意 `frame.handle == None` 时 `quick` 本身就是全路径 `fs::remove_file`，保持原样（此时没有"相对"路径可跟随）。
- **边界与坑**：只读文件在 T2.4 之前仍会得到 `PermissionDenied` → 正常回退；T2.4 之后只剩 ACL 拒绝/旧文件系统回退。`NotFound` 现在返回 Err，并行 `match` 的 `NotFound => {}` 分支照旧忽略；顺序路径按 F-10 的约定处理（见 T2.1）。
- **验收标准**：现有 97 测试全绿；`tests/rm_engine.rs` 锁定文件用例仍通过。
- **新增测试**：单测 `may_fallback_to_path`（PermissionDenied→true，raw 50/87→true，NotFound/32→false）。
- **进度记录**：2026-12-15 完成。新增 `may_fallback_to_path`（PermissionDenied / raw 50 / raw 87），并行 `remove()` 与顺序 `remove_tree_seq` 的 `.or_else` 均改为仅在满足条件时回退全路径；新增单测 `only_relative_path_failures_fall_back_to_full_path_delete`。`cargo test` 102 passed，clippy 干净。

### T1.3 卷根判断改用最终路径（S-3） `[x]`

- **优先级/预计/依赖**：P0 / 1.5h / T0.1 ｜ **对应报告**：S-3
- **涉及位置**：`src/main.rs:382-384`、`src/win.rs`（新增函数 + `#[link(name="kernel32")]` 已有 `CreateFileW`/`GetFinalPathNameByHandleW`/`CloseHandle`）
- **现状**：`is_volume_root(path) = absolute(path).parent().is_none()`；`\\?\GLOBALROOT\Device\HarddiskVolume8\` 的 `parent()` 为 Some → 放行。
- **改法**：
  1. `win.rs` 新增：
     ```rust
     /// 打开 path（不跟随重解析点）并返回 GetFinalPathNameByHandleW(VOLUME_NAME_NONE)。
     /// 卷根的返回值为 "\"；失败返回 None。
     pub fn final_path_no_volume(path: &Path) -> Option<PathBuf> {
         let name = wide(path);
         let handle = unsafe {
             CreateFileW(name.as_ptr(), 0,
                 FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                 ptr::null(), OPEN_EXISTING,
                 FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, 0)
         };
         if handle == INVALID { return None; }
         let mut buf = vec![0u16; 1024];
         let len = unsafe {
             GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, VOLUME_NAME_NONE)
         } as usize;
         unsafe { CloseHandle(handle) };
         if len == 0 || len >= buf.len() { return None; }
         Some(PathBuf::from(OsString::from_wide(&buf[..len])))
     }
     ```
  2. `main.rs`：
     ```rust
     fn is_volume_root(path: &Path) -> bool {
         let abs = absolute(path);
         if abs.parent().is_none() { return true; }
         win::final_path_no_volume(&abs).is_some_and(|p| p.as_os_str() == "\\")
     }
     ```
  3. （可选）`--preserve-root=all` 与 `%SystemRoot%` 保护留到 T3.6，不在本卡做。
- **边界与坑**：`final_path_no_volume` 对不存在路径返回 None → 不影响后续 `attributes` 报 NotFound；对文件返回盘内完整路径（非 `"\"`）→ false；UNC 共享根 `parent().is_none()` 已覆盖；实测 `C:\` 与 `\\?\GLOBALROOT\Device\HarddiskVolume8\` 均返回 `"\"`。
- **验收标准**：`rrm -r --preserve-root "\\?\GLOBALROOT\Device\<HarddiskVolumeN>\"` 退出 1 并打印 `it is dangerous to operate recursively`；`C:\`、`\\?\C:\`、UNC 共享根仍被拒；`C:\dir` 不误判。
- **新增测试**：
  - 单测 `is_volume_root`：`C:\`、`\\?\C:\` 为 true；`C:\dir` 为 false（纯内存，不删）。
  - 集成（`rm_guards.rs`）：用 `QueryDosDeviceW("C:")`（在 win.rs 加 `pub fn volume_device_path(root: &Path) -> Option<String>`）拼出 `\\?\GLOBALROOT{dev}\`，跑 `rrm -r --preserve-root <该路径>`，断言拒绝且未删除（拒绝路径天然无害）。
- **进度记录**：2026-12-15 完成。`win.rs` 新增 `final_path_no_volume`（`CreateFileW(0, BACKUP_SEMANTICS|OPEN_REPARSE_POINT)` + `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)`）与测试用 `volume_device_path`（`QueryDosDeviceW`，`#[cfg(test)]`）；`is_volume_root` 在 `parent().is_none()` 之后用最终路径 == `"\\"` 判定。新增单测 `a_globalroot_device_volume_is_recognized_as_a_volume_root` 与集成测试 `preserve_root_refuses_a_globalroot_device_volume`（`-ri` + 回答 n，安全）。`cargo test` 104 passed，clippy 干净。

### T1.4 Ctrl+C 全路径生效 + 退出码 130 + help（F-2） `[x]`

- **优先级/预计/依赖**：P0 / 1.5h / T0.1 ｜ **对应报告**：F-2
- **涉及位置**：`src/main.rs:94-100`（操作数循环）、`src/main.rs:252-270`（`recycle_one`）、`src/win.rs:503-522`（`tree_size`）、`src/cli.rs:39-42`（HELP 退出状态）
- **现状**：`for entry in &mapped { status |= remove_operand(...); }` 不检查 `win::cancel_flag()`；`status |= 130` 与 1 混成 131；`tree_size` 不检查取消；HELP 只列 0/1。
- **改法**：
  1. `run()` 循环：
     ```rust
     let mut cancelled = false;
     for entry in &mapped {
         if win::cancel_flag().load(Ordering::Relaxed) { cancelled = true; break; }
         let code = remove_operand(entry, options, batch.as_mut());
         if code == 130 { cancelled = true; break; }
         status |= code;
     }
     if let Some(batch) = &batch { batch.finish(); }
     if cancelled { return 130; }
     status
     ```
  2. `recycle_one` 的 `Err` 分支：若 `win::cancel_flag()` 为真则静默 `return 130;`（不打印误导性的"列不出来"）。
  3. `tree_size` 循环开头：`if crate::win::cancel_flag().load(Ordering::Relaxed) { return None; }`（T2.10 会加 `limit` 参数，届时一并保留）。
  4. `cli.rs` HELP 退出状态补一行：`  130  被 Ctrl+C 中断（已删的保留，后续不再处理）`。
  5. （可选）`ask()` 前检查取消标志；`read_line` 本身被 handler 抑制时无法打断，记录为已知限制。
- **边界与坑**：`batch.finish()` 在取消时仍要调用（已回收的要通知外壳）；`remove_operand` 返回 130 只来自 `remove_dir_tree`。
- **验收标准**：`rrm -f <大量文件>` 期间 Ctrl+C 立即停止，剩余文件保留，退出码 130；混合失败+取消返回 130；`--help` 含 130。
- **新增测试**：`tests/rm_interactive.rs` 或新文件：用 `GenerateConsoleCtrlEvent`（或跳过，需控制台进程组）测大列表取消——若环境不稳定可改为单测 `run` 的退出码合成逻辑（把循环抽成可测函数）；`cli` 单测断言 HELP 含 `130`。
- **进度记录**：2026-12-15 完成。`run()` 操作数循环检查 `cancel_flag()` 并在任一操作数返回 130 时停止，最后优先返回 130（不再 `|=` 混成 131）；`recycle_one` 在已取消时静默返回 130；`win::tree_size` 循环检查取消；`--help` 退出状态补 130（`rm_basic` 增加断言）。`cargo test` 104 passed，clippy 干净。真实控制台 Ctrl+C 集成测试因需要 `GenerateConsoleCtrlEvent` + 进程组控制，未纳入自动测试（已在看板备注）。

### T1.5 `-d --recycle` 空目录检查（F-3） `[x]`

- **优先级/预计/依赖**：P1 / 0.5h / T0.1 ｜ **对应报告**：F-3
- **涉及位置**：`src/main.rs:179-198`
- **现状**：`-d` 分支在 `batch` 存在时直接 `return recycle_one(...)`，不检查目录是否为空。
- **改法**：
  ```rust
  fn dir_is_empty(native: &Path) -> io::Result<bool> {
      Ok(fs::read_dir(native)?.next().is_none())
  }
  // -d 分支，在 allow 之后：
  if let Some(batch) = batch {
      match dir_is_empty(&native) {
          Ok(true) => return recycle_one(map, &path, batch, options),
          Ok(false) => {
              eprintln!("rrm: cannot remove '{}': Directory not empty", map.show(&path));
              return 1;
          }
          Err(e) => { report(map, &path, &e); return 1; }
      }
  }
  ```
- **边界与坑**：`fs::read_dir` 对 `\\?\` 路径可用；该检查发生在 `Batch::recycle` 之前，不会触碰真实回收站（集成测试安全）。
- **验收标准**：`rrm -d --recycle 非空目录` 退出 1、`Directory not empty`、目录保留；`-d --recycle 空目录` 仍走回收站。
- **新增测试**：`tests/rm_basic.rs`（或新 `rm_recycle.rs`）：非空目录 + `-d --recycle` 断言失败且未移动（不污染回收站）。
- **进度记录**：2026-12-15 完成。新增 `dir_is_empty`（`fs::read_dir(&native)?.next().is_none()`），`-d` 分支在 `recycle_one` 前判空，非空报 `Directory not empty` 并返回 1；新增集成测试 `dir_flag_with_recycle_refuses_a_non_empty_directory`（检查发生在进回收站之前，不污染回收站）。`cargo test` 105 passed，clippy 干净。

### T1.6 `-f` 映射失败静默 + 错误文案去重（F-5） `[x]`

- **优先级/预计/依赖**：P1 / 0.5h / T0.1 ｜ **对应报告**：F-5、F-15
- **涉及位置**：`src/main.rs:51-59`、`src/paths.rs:102-192`（`map` 的 `fail` 闭包及所有 `Err(format!("{text}: …"))`）
- **现状**：`map("")` 返回 `": 空路径"`，`map("/x")` 返回 `"/x: 无法映射…"`，`main` 再包 `cannot remove '{text}': {why}` → 重复；且不看 `-f`。
- **改法**：
  1. `paths::map`：`let fail = |why: &str| Err(why.to_owned());`，其余 `Err(format!(...))` 同改（只返回原因，不带 `{text}: `）。
  2. `run()` 映射循环：
     ```rust
     Err(why) => {
         if options.force { continue; }
         eprintln!("rrm: cannot remove '{text}': {why}");
         status = 1;
     }
     ```
- **边界与坑**：`-f` 下静默跳过与 GNU `rm -f` 一致；不带 `-f` 时 `rrm ""` 输出 `rrm: cannot remove '': 空路径`。
- **验收标准**：`rrm -f ""` 与 `rrm -f /definitely/not/here` 退出 0 无输出；无 `-f` 退出 1 且错误里操作数只出现一次。
- **新增测试**：`tests/rm_basic.rs` 增加 4 个断言；`paths.rs` 单测若断言了旧错误串需同步更新。
- **进度记录**：2026-12-15 完成。`paths::map` 的 `fail` 只返回原因（不再拼 `{text}: `）；`run()` 映射失败在 `options.force` 时静默跳过。新增集成测试 `force_ignores_empty_and_unmappable_operands`、`mapping_errors_mention_the_operand_once`。`cargo test` 107 passed，clippy 干净。

### T1.7 只读目录：顺序路径与 `-d` 用 `delete_dir`（F-1） `[x]`

- **优先级/预计/依赖**：P0 / 1h / T0.1 ｜ **对应报告**：F-1
- **涉及位置**：`src/purge.rs:592`、`src/main.rs:187`（`-d` 分支）
- **现状**：两处都直接 `fs::remove_dir`，不清只读属性 → 只读目录 `Permission denied`（实测；Git rm 成功）。
- **改法**：`purge.rs:592` `fs::remove_dir(&frame.path)` → `delete_dir(&frame.path)`；`main.rs:187` `fs::remove_dir(&native)` → `purge::delete_dir(&native)`。`main.rs:150` 的链接删除保持 `fs::remove_dir`（链接不应清属性）。
- **验收标准**：非终端 `rrm -r` 删含只读子目录的树成功；`rrm -d -f` 删只读空目录成功；与 Git rm 差分一致。
- **新增测试**：
  - `tests/rm_basic.rs`：`rrm -r`（stdin null）删含只读子目录的树 → 0；`rrm -d -f` 只读空目录 → 0；`rrm -d` 只读空目录 → 0。
  - `tests/rm_diff_gitbash.rs`：新增 `read_only_dir_r`、`read_only_dir_d` 两个场景。
- **进度记录**：2026-12-15 完成。`remove_tree_seq` 目录收尾改调 `delete_dir(&frame.path)`；`main.rs` `-d` 非回收站分支改调 `purge::delete_dir(&native)`。新增 `rm_basic` 用例 `recursive_removes_a_read_only_directory_in_script_mode`、`dir_flag_removes_a_read_only_empty_directory`，`rm_diff_gitbash` 增加 `read-only-dir-r`、`read-only-dir-d` 两个差分场景。`cargo test` 111 passed（含 19 个 Git rm 差分），clippy 干净。

### T1.8 `-I` 计数用全部操作数（F-6） `[x]`

- **优先级/预计/依赖**：P1 / 0.5h / T0.1 ｜ **对应报告**：F-6
- **涉及位置**：`src/main.rs:80-91`
- **现状**：`if options.interactive == Interactive::Once && (options.recursive || mapped.len() > 3)`，`count = mapped.len()`（已过滤掉映射失败/preserve-root 拒绝的）。
- **改法**：条件与 `count` 均改用 `operands.len()`（`operands` 是 `run` 的参数 `&[String]`）。
- **验收标准**：`rrm -I a b c /` 出现 `remove 4 arguments?`，答 `n` 一个不删；`rrm -I a b c` 不询问。
- **新增测试**：`tests/rm_interactive.rs` 增加 3 有效 + `/` 的用例（答 `n` 与 `y`）。
- **进度记录**：2026-12-15 完成。`run()` 的 `-I` 条件与 `count` 改用 `operands.len()`；新增 `interactive_once_counts_unmappable_operands_too`（3 有效 + `/` → 询问 `remove 4 arguments`，答 `n` 后文件保留、退出码 1）。`cargo test` 112 passed，clippy 干净。

### T1.9 文案与杂项（F-15 / R-2 / R-5） `[x]`

- **优先级/预计/依赖**：P1 / 1h / T0.1
- **改动清单**：
  1. `recycle.rs:111`：`"…需要的话用 --permanent"` → `"…需要的话去掉 --recycle 直接永久删除"`。
  2. `cli.rs:198` `parse_threads` 范围 `1..=64` → `1..=32`；`cli.rs` HELP 第 30 行 "默认 4" 保持，范围写 `1–32`；README 第 70 行同步 `1–32`。`purge.rs:264` `clamp(1, 32)` 不变。
  3. `win.rs`：`const SHCNE_UPDATEDIR: i32 = 0x0000_1000;`，新增
     ```rust
     pub fn notify_updated(path: &Path) {
         let path = wide(&plain(path));
         unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, path.as_ptr().cast(), ptr::null()) };
     }
     ```
     `recycle.rs:142` 的 `win::notify_removed(folder, true)` → `win::notify_updated(folder)`。
  4. `win.rs:348` `unwrap_or(0)` → `unwrap_or(data.name.len())`。
  5. `main.rs:30-34` 进度清行 `" ".repeat(48)` 保留（仅计数极大时不够宽），在代码加注释说明。
- **验收标准**：上述点各自可验证；现有测试通过。
- **进度记录**：2026-12-15 完成。① `recycle.rs` 超限文案改为"去掉 --recycle 直接永久删除"；② `cli.rs` `parse_threads` 收紧到 `1..=32`，HELP 与 README 同步（引擎 `clamp(1, 32)` 不变），单测加 `-j 33` / `--threads=64` 拒绝；③ `win.rs` 新增 `SHCNE_UPDATEDIR` + `notify_updated`，`Batch::finish` 对父目录改发该事件；④ `list()` 的 NUL 扫描 `unwrap_or(0)` → `unwrap_or(data.name.len())`。`cargo test` 112 passed，clippy 干净。

### T1.10 默认关闭后台 I/O 模式 + `--nice`（P-7） `[x]`

- **优先级/预计/依赖**：P1 / 2h / T0.2 ｜ **对应报告**：P-7
- **涉及位置**：`src/purge.rs:267-280`、`src/purge.rs:56-64`（`Plan`）、`src/cli.rs`（`Options`/HELP）、`src/main.rs:221-225`（构造 `Plan`）
- **现状**：`let caller = win::Background::begin();` 与 helper 的 `let _helper = win::Background::begin();` 无条件执行。
- **改法**：
  1. `Options` 加 `pub nice: bool`（默认 false），CLI 加 `--nice`（长选项），HELP/README 说明"让出 CPU/IO 优先级（THREAD_MODE_BACKGROUND_BEGIN），默认关闭"。
  2. `Plan` 加 `pub nice: bool`；`remove_dir_tree` 里 `nice: options.nice`。
  3. `remove_tree`：
     ```rust
     let caller = plan.nice.then(win::Background::begin);
     ...
     scope.spawn(|| {
         let _helper = plan.nice.then(win::Background::begin);
         walk.work(Who::Helper)
     });
     ```
- **验收标准**：基准 `-rf` 不慢于 3.08 s（默认）；`--nice` 时行为与旧版一致；帮助/README 更新。
- **新增测试**：`cli` 单测 `--nice` 解析；基准记录开/关对比（可在并行编译负载下各跑一次，写入进度记录）。
- **进度记录**：2026-12-15 完成。`Options.nice` / `Plan.nice` 默认 false，`remove_tree` 改为 `plan.nice.then(win::Background::begin)`（调用线程与 helper 均按需）；CLI 新增 `--nice`，HELP/README 说明。基准（`bench-results/20261215-094337.json` vs 基线）：`many -rf` 2765 ms（+1.7%，噪声内）、`-j 1` +0.6%、`-j 8` −2.0%；空载机器上开关后台模式无可测差异，但避免了繁忙磁盘上的 I/O 降级风险。`cargo test` 112 passed，clippy 干净。

### T1.11 shell32/advapi32 按需加载 + `crt-static`（P-11） `[x]`

- **优先级/预计/依赖**：P1 / 3h / T0.1 ｜ **对应报告**：P-11、S-8
- **涉及位置**：`src/win.rs:117-240`（`#[link]` 声明）、`win.rs:677-693`（`sid_text`）、`709-733`（`owner_of`）、`800-857`（`dword`/`string_value`）、`640-671`（`user_sid`）、`879-904`（`notify_removed`/`update_bin_icon`）
- **现状**：静态导入 `SHELL32.dll`（仅 `SHChangeNotify`）与 `ADVAPI32.dll`（5 个函数）；`VCRUNTIME140.dll` 8 个 + UCRT 24 个。
- **改法**：
  1. 删除 `#[link(name = "shell32")]` 块与 `#[link(name = "advapi32")]` 块及其中声明。
  2. kernel32 extern 增加：`fn LoadLibraryExW(name: *const u16, file: isize, flags: u32) -> isize;`（`LoadLibraryW` 可删）。常量 `const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;`
  3. 加载助手：
     ```rust
     fn load_system_proc(module: &str, symbol: &[u8]) -> *const core::ffi::c_void {
         let name = wide_str(module);
         unsafe {
             let module = LoadLibraryExW(name.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
             if module == 0 { return ptr::null(); }
             GetProcAddress(module, symbol.as_ptr()) // 模块保留到进程结束（一次性加载）
         }
     }
     ```
  4. `notify_removed` 用 `OnceLock<usize>` 缓存 `load_system_proc("shell32.dll", b"SHChangeNotify\0")`，非 0 时 `transmute` 为 `extern "system" fn(i32, u32, *const c_void, *const c_void)` 调用；`notify_updated` 同。
  5. `advapi32` 5 个函数同样用 `OnceLock` 缓存各自地址，调用点判空（返回 `None`/`false`/0 的保守值）。`update_bin_icon` 改用 `LoadLibraryExW(..., SYSTEM32)`。
  6. 新增 `.cargo/config.toml`：
     ```toml
     [target.x86_64-pc-windows-msvc]
     rustflags = ["-C", "target-feature=+crt-static"]
     ```
- **边界与坑**：`crt-static` 会增大体积（预计 +100–300 KB），需确认 `cargo test` 正常；`GetProcAddress` 的符号名必须以 NUL 结尾（`b"SHChangeNotify\0"`）。`OnceLock<usize>` 中 0 表示失败并缓存，避免重复 LoadLibrary。
- **验收标准**：重新解析导入表，不再出现 `SHELL32.dll`、`ADVAPI32.dll`、`VCRUNTIME140.dll`；`rrm --version` 正常；`--recycle` 路径手工验证通知/回收站图标仍工作（或代码审阅 + 单测）。
- **新增测试**：无（FFI）；在 `scripts/probe.py` 的导入表检查中加入期望 DLL 白名单断言。
- **进度记录**：2026-12-15 完成。删除 `#[link(advapi32)]`/`#[link(shell32)]` 声明；新增 `load_system_proc`（`LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress`，模块保留到进程结束）+ `lazy_proc!` 宏 + `OnceLock` 缓存，按需解析 `SHChangeNotify`、`ConvertSidToStringSidW`、`GetSecurityInfo`、`RegGetValueW`、`OpenProcessToken`、`GetTokenInformation`、`SHUpdateRecycleBinIcon`；`.cargo/config.toml` 加 `+crt-static`。
  - 导入表（release 437,248 字节）：仅 `KERNEL32.dll`、`ntdll.dll`、`api-ms-win-core-synch-l1-2-0.dll`、`bcryptprimitives.dll`；无 SHELL32/ADVAPI32/VCRUNTIME140/UCRT。
  - 体积 331,776 → 437,248（+105 KB，静态 CRT 代价）；`rrm --version` 20 次均值 41.8 → 32.1 ms（含环境进程创建开销，趋势向好）。
  - `cargo test` 112 passed，clippy 干净；`scripts/probe.py` 导入表检查 OK。

### T1.12 MSRV 1.88 + 补 LICENSE（E-1 / E-2） `[x]`

- **优先级/预计/依赖**：P1 / 0.5h / T0.1
- **改法**：
  1. `Cargo.toml:5` `rust-version = "1.85"` → `"1.88"`（代码使用 let-chains，1.88 才在 edition 2024 稳定）。
  2. 仓库根新增 `LICENSE`：AGPL-3.0-only 全文（从 https://www.gnu.org/licenses/agpl-3.0.txt 获取，或复用 Arke 仓库的 LICENSE；文件头保留标准 AGPL 文本，不改动）。
- **验收标准**：`cargo metadata` 通过；`LICENSE` 存在且为完整 AGPL-3.0 文本；README 许可节与之一致。
- **进度记录**：2026-12-15 完成。`Cargo.toml` `rust-version = "1.88"`；仓库根新增 `LICENSE`（AGPL-3.0-only 全文 235 行，取自 SPDX license-list-data）。`cargo test` 112 passed，clippy 干净。

---

## 6. 阶段 2 任务卡（性能引擎升级）

> 先决条件：T0.2 基准已建立并在 `bench-results/` 留下阶段 1 结束时的基线 JSON。

### T2.1 脚本 `-r` 走并行 + 顺序路径开销（P-3） `[x]`

- **优先级/预计/依赖**：P0 / 3h / T0.2、T1.7 ｜ **对应报告**：P-3
- **涉及位置**：`src/main.rs:218-220`、`src/main.rs:288-290`、`src/main.rs:330-336`、`src/paths.rs:33-39,43-63,83-85`、`src/purge.rs:632-642`
- **现状**：`let fast = options.force && !options.verbose && options.interactive == Interactive::Never;`；`Reporter::allow` 每项 `win::plain(path)`；`Mapped::base()` 每次 `std::path::absolute`。
- **改法**：
  1. 快路径：
     ```rust
     let needs_prompt = options.interactive == Interactive::Always
         || (!options.force && stdin_is_terminal());
     let fast = !needs_prompt && !options.verbose;
     ```
  2. `Mapped` 增加 `base: PathBuf` 字段（`map()` 每个构造点用 `std::path::absolute(&path).unwrap_or_else(|_| path.clone())` 计算一次）；`fn base(&self) -> &Path { &self.base }`；`show()` 的 `self.base()` 照用。
  3. `Reporter::allow`：
     ```rust
     fn allow(&mut self, kind: ItemKind, path: &Path, attrs: u32) -> bool {
         let needs_prompt = self.options.interactive == Interactive::Always
             || (!self.options.force && attrs & win::ATTR_READONLY != 0 && stdin_is_terminal());
         if !needs_prompt { return true; }
         allow(self.map, kind, &win::plain(path), attrs, self.options)
     }
     ```
  4. 输出缓冲：`Reporter` 增加 `out: io::BufWriter<io::StdoutLock<'static>>`；新增
     ```rust
     fn write_removed<W: io::Write>(out: &mut W, map: &Mapped, kind: ItemKind, path: &Path) {
         let _ = if kind == ItemKind::Dir {
             writeln!(out, "removed directory '{}'", map.show(path))
         } else {
             writeln!(out, "removed '{}'", map.show(path))
         };
     }
     ```
     `Reporter::removed` 调 `write_removed(&mut self.out, ...)`；`remove_dir_tree` 在 `remove_tree_seq` 返回后 `reporter.out.flush()`。`main.rs` 非递归路径的 `print_removed` 可保留 `println!`（少量行）。
  5. 统一树内 `NotFound`：`remove_tree_seq` 的 `Kind::File` 结果与目录删除结果加 `Err(e) if e.kind() == io::ErrorKind::NotFound => {}`（与并行 `purge.rs:456` 一致）；在 README 说明。
- **验收标准**：`python scripts/bench.py --quick`：`-r`（stdin=null）从 7.0 s 降到 ≈3.1 s；`-rv` 10k 文件明显变快；现有测试（尤其 `-i`/`-v` 顺序语义测试）全过。
- **新增测试**：`tests/rm_basic.rs`：非终端 `-r` 带只读文件/只读目录成功；`tests/rm_paths.rs`：`-v` 相对路径输出仍为原文（`Mapped.base` 缓存不改变行为）。
- **进度记录**：2026-12-15 完成。`remove_dir_tree` 的 `fast` 改为 `!needs_prompt && !verbose`（`needs_prompt = interactive == Always || (!force && stdin_is_terminal())`）；`Mapped` 构造时缓存 `base: PathBuf`，`show()` 不再调 `absolute()`；`Reporter::allow` 仅在需要询问时才 `win::plain(path)`；`Reporter.out` 改为 `BufWriter<StdoutLock>` 并在 `remove_tree_seq` 后 `flush()`；顺序路径树内目录/文件 `NotFound` 静默忽略（与并行一致，README 已说明）。
  - 基准（`bench-results/20261215-121345.json`，quick 2 次中位）：`-r (stdin=null)` **6455 → 2820 ms（−56.3%，2.29×）**；`-rv` 6399 → 5800 ms（−9.4%）；其余项受机器噪声影响 ±3–6%。
  - 新增 `scripted_recursive_delete_handles_read_only_entries_without_a_terminal`；`cargo test` 全过（114），clippy 干净。

### T2.2 共享父目录句柄 + 自适应 CHUNK（P-4） `[x]`

- **优先级/预计/依赖**：P1 / 2h / T0.2 ｜ **对应报告**：P-4
- **涉及位置**：`src/purge.rs:25,165-180,370-465`
- **现状**：`Task::Files(usize, PathBuf, Vec<Child>)`；`remove()` 开头 `let handle = win::open_dir(dir);` 每分片一次。
- **改法**：
  1. 定义 `struct Folder { path: PathBuf, dir: Option<Arc<win::Dir>> }`；`Task::Files(usize, Arc<Folder>, Vec<Child>)`；`Queue.files: Vec<(usize, Arc<Folder>, Vec<Child>)>`。
  2. `empty()`：
     ```rust
     let handle = if files.len() >= PARALLEL_MIN { win::open_dir(&path).map(Arc::new) } else { None };
     if files.len() < PARALLEL_MIN {
         failed = self.remove(&path, handle.as_deref(), &files);
     } else {
         let per = (files.len() / (self.most * 8).max(1)).clamp(16, 256);
         let folder = Arc::new(Folder { path: path.clone(), dir: handle.clone() });
         let mut iter = files.into_iter();
         loop {
             let chunk: Vec<Child> = iter.by_ref().take(per).collect();
             if chunk.is_empty() { break; }
             shares.push((node, Arc::clone(&folder), chunk));
         }
         shares.reverse();
     }
     // ...入队后...
     drop(handle); // 必须在 done(node) 之前释放
     self.done(node, failed);
     ```
  3. `remove()` 签名改 `fn remove(&self, dir: &Path, handle: Option<&win::Dir>, files: &[Child]) -> bool`，删除内部 `open_dir`。
  4. `work()` 的 `Task::Files` 分支：
     ```rust
     Task::Files(node, folder, files) => {
         let failed = self.remove(&folder.path, folder.dir.as_deref(), &files);
         drop(folder);
         self.done(node, failed);
         files.len()
     }
     ```
- **边界与坑**：`Folder` 需 `Send + Sync`（`Arc<Dir>` 满足：`Dir(isize)` 自动 Send+Sync）；`empty()` 小目录分支的 `handle` 必须在 `done()` 前 `drop`；`CHUNK` 常量改为默认值/删掉。
- **验收标准**：大目录（1 目录 × 4,000 文件）基准不退化；`open_dir` 调用次数 = 目录数（可临时打日志或用 `--quick` 对比）。
- **进度记录**：2026-12-15 完成。新增 `Folder { path, dir: Option<Arc<win::Dir>> }`；`Task::Files` / `queue.files` 携带 `Arc<Folder>`；`empty()` 每目录只在有文件时 `open_dir` 一次，大目录按 `files.len() / (most*8)` 切成 16..=256 的分片共用同一句柄，小目录直接 `remove(&path, handle.as_deref(), …)`；`drop(handle)` 提到 `done()` 之前避免句柄挡住目录删除；删除 `CHUNK` 常量。
  - 基准（`bench-results/20261215-123046.json`，quick 2 次中位，vs `122543`）：`flat -rf` 2748 vs 2801 ms（−1.9%）、`many -rf` +2.2%/-j 8 +7.5%（噪声）；同轮 `ro` −3.2~3.4%。
  - `cargo test` 115 passed，clippy 干净。

### T2.3 锁热点与惊群（P-5） `[x]`

- **优先级/预计/依赖**：P1 / 2h / T0.2 ｜ **对应报告**：P-5
- **涉及位置**：`src/purge.rs:132-148`（`Progress`）、`183-200`（`Pace/Timing`）、`315-322`（`work` 唤醒）、`406-423`（`empty` 入队与 `notify_all`）、`426-465`（`remove`）、`513-540`（`paced`）、`win.rs:583-595`（`is_solid`）
- **改法**：
  1. `Pace` 改 `struct Pace { ops: AtomicU32, timing: Mutex<Timing> }`；`paced()`：
     ```rust
     fn paced(&self) {
         let n = self.pace.ops.fetch_add(1, Ordering::Relaxed) + 1;
         if n % WINDOW != 0 { return; }
         self.evaluate_window();
     }
     ```
     `evaluate_window` 里取 `timing` 锁、`Instant::now()`、`GetProcessTimes`，逻辑沿用原 `paced()` 后半段（`window_start` 在 `Pace::new()`/`remove_tree` 初始化，不再用 `get_or_insert`；`Timing.count` 可删，窗口计数固定 `WINDOW`）。单测 `pace_of` 不动。
  2. `Progress` 增 `fn add(&self, removed: u64, bytes: u64)`；`remove()` 在分片内本地累计 `removed/bytes`，循环结束后一次提交；`done()` 保留单次提交或 `add(1, 0)`。
  3. `empty()` 的 `self.changed.notify_all()` 改为按需唤醒：在持锁期间算
     `let wake_n = if queue.allowed > queue.active && (!queue.files.is_empty() || (self.across && !queue.folders.is_empty())) { added.min(queue.allowed - queue.active) } else { 0 };`
     drop 后 `for _ in 0..wake_n { self.changed.notify_one(); }`（`added = folders.len() + shares.len()`）。
  4. `is_solid` 合并为一次加锁（查不到就 `seek_penalty` 后 push 再返回）。
- **验收标准**：4,000 文件 `-rf` ≤ 3.08 s（同机 3 次中位）；现有测试全过。
- **进度记录**：2026-12-15 完成。`Pace { ops: AtomicU32, timing: Mutex<Timing> }` + `Pace::new()` 初始化 `window_start/cpu_last`，`paced()` 每 128 次 `fetch_add` 才进 `evaluate_window()`；`Progress::add(removed, bytes)` 取代逐条 `note_removal`，`remove()` 分片内累积一次提交；`empty()` 按 `min(added, allowed-active)` 逐个 `notify_one()`；`is_solid` 合并为一次加锁并在未命中时就地探测写缓存；`Timing.count` 删除，单测 `pace_of` 不动。
  - 基准（`bench-results/20261215-130727.json`，quick 3 次中位，vs `125200`）：`many -rf` 2780 ms（−12.0%）、`-j 1` 5968 ms（−3.7%）、`-r` 2822 ms（+4.8%）、`flat` 2765 ms（+3.2%）、`ro` ±4%；本轮机器有波动（同配置首轮 -j1 +51.8% 为瞬时负载，复测恢复），均 ≤3.08 s 验收线。`cargo test` 120 passed，clippy 干净。

### T2.4 删除语义升级：`FileDispositionInformationEx`（P-2 / F-10） `[x]`

- **优先级/预计/依赖**：P0 / 3h / T0.2 ｜ **对应报告**：P-2、F-10
- **涉及位置**：`src/win.rs:423-473`（`Dir::remove_file`）、`win.rs:41-43`（常量区）、`src/purge.rs:111-126`
- **现状**：`NtSetInformationFile(..., 1, FILE_DISPOSITION_INFORMATION=13)`；只读文件失败后走 `remove_writable` 的 5 次调用回退；传统语义下被其他进程 `FILE_SHARE_DELETE` 打开的文件保持 delete-pending，父目录 `RemoveDirectory` 报 145 且无重试。
- **改法**：
  ```rust
  const FILE_DISPOSITION_INFORMATION_EX: u32 = 64;
  const FILE_DISPOSITION_DELETE: u32 = 0x0000_0001;
  const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x0000_0002;
  const FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE: u32 = 0x0000_0010;
  const STATUS_INVALID_INFO_CLASS: u32 = 0xC000_0003;
  const STATUS_INVALID_PARAMETER: u32 = 0xC000_000D;
  const STATUS_NOT_SUPPORTED: u32 = 0xC000_00BB;

  #[repr(C)]
  struct DispositionEx { flags: u32 }

  fn mark_delete(handle: isize, status: &mut IoStatusBlock) -> io::Result<()> {
      let mut ex = DispositionEx {
          flags: FILE_DISPOSITION_DELETE | FILE_DISPOSITION_POSIX_SEMANTICS
              | FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
      };
      let st = unsafe {
          NtSetInformationFile(handle, status, (&mut ex as *mut DispositionEx).cast(),
              std::mem::size_of::<DispositionEx>() as u32, FILE_DISPOSITION_INFORMATION_EX)
      };
      if st >= 0 { return Ok(()); }
      if matches!(st as u32, STATUS_INVALID_INFO_CLASS | STATUS_INVALID_PARAMETER | STATUS_NOT_SUPPORTED) {
          // 老系统 / FAT/exFAT：退回 class 13 传统语义（只读回退保留）
          let mut delete = 1u8;
          let st2 = unsafe {
              NtSetInformationFile(handle, status, (&mut delete as *mut u8).cast(), 1,
                  FILE_DISPOSITION_INFORMATION)
          };
          if st2 >= 0 { return Ok(()); }
          return Err(nt_error(st2));
      }
      Err(nt_error(st))
  }
  ```
  `Dir::remove_file` 里用 `mark_delete(handle, &mut status)?` 替换原 `NtSetInformationFile` 段。可选按卷缓存"不支持 Ex"的结论（用 `GetVolumeInformationW` 的卷序列号做 key）。
- **边界与坑**：`FILE_DISPOSITION_POSIX_SEMANTICS` 让名字立即消失（与 POSIX rm 语义一致，Rust std `remove_dir_all` 同款）；若希望严格保持 `DeleteFileW` 的 delete-pending 可观测行为，可去掉该位——但 F-10 会回来，**建议保留**。`IGNORE_READONLY_ATTRIBUTE` 要求句柄以 `DELETE` 打开（现有 `NtOpenFile` 已满足）。`NtSetInformationFile` 的 `IoStatusBlock` 可复用现有 `status` 变量。
- **验收标准**：只读语料基准 3.55 s → ≈1.5 s；`rrm -rf` 在测试进程持有 `FILE_SHARE_DELETE` 句柄时成功；现有测试全过。
- **新增测试**：`tests/rm_engine.rs`：
  ```rust
  #[test]
  fn a_file_open_with_share_delete_does_not_block_recursive_remove() {
      use std::os::windows::fs::OpenOptionsExt as _;
      let sb = Sandbox::new("engine-share-delete");
      let f = sb.file("d/a.txt", "x");
      let handle = std::fs::OpenOptions::new().read(true)
          .share_mode(0x1 | 0x2 | 0x4) // READ | WRITE | DELETE
          .open(&f).unwrap();
      let out = run_with_timeout(&["-rf", sb.path("d").to_string_lossy().as_ref()], 60);
      assert_eq!(out.status, 0, "{}", out.stderr);
      assert!(!sb.exists("d"));
      drop(handle);
  }
  ```
- **进度记录**：2026-12-15 完成。`win.rs` 新增 `DispositionEx` + `mark_delete`：优先 `NtSetInformationFile(FILE_DISPOSITION_INFORMATION_EX=64, DELETE|POSIX_SEMANTICS|IGNORE_READONLY_ATTRIBUTE)`，遇 `STATUS_INVALID_INFO_CLASS/INVALID_PARAMETER/NOT_SUPPORTED` 退回 class 13 单字节；`Dir::remove_file` 改用 `mark_delete`。新增 `a_file_open_with_share_delete_does_not_block_recursive_remove`。
  - 基准（`bench-results/20261215-122030.json`，quick 3 次中位，vs `20261215-121345`）：**`ro-all -rf` 4037 → 1386 ms（−65.7%，2.9×）**，与普通负载（1381 ms）持平；其余项噪声内（many -rf −1.2%、flat −6.1%）。
  - `cargo test` 115 passed，clippy 干净。

### T2.5 文件名 `Box<[u16]>`（P-6） `[x]`

- **优先级/预计/依赖**：P1 / 3h / T0.2 ｜ **对应报告**：P-6
- **涉及位置**：`src/win.rs:244-249`（`Child`）、`win.rs:360-365`（构造）、`win.rs:423-424`（`Dir::remove_file`）、`win.rs:508-518`（`tree_size`）、`src/purge.rs:409-418,435-449,599-627`
- **现状**：`Child.name: OsString`；`list()` `OsString::from_wide`（分配 1）；`Dir::remove_file(&OsStr)` 里 `encode_wide().collect::<Vec<u16>>()`（分配 2）。
- **改法**：
  ```rust
  pub struct Child {
      pub name: Box<[u16]>, // 不含结尾 0
      pub attrs: u32,
      pub size: u64,
      pub kind: Kind,
  }
  impl Child {
      pub fn os_name(&self) -> OsString { OsString::from_wide(&self.name) }
  }
  ```
  `list()`：`name: units.to_vec().into_boxed_slice()`；`Dir::remove_file(&self, name: &[u16])`：`UnicodeString { length: (name.len()*2) as u16, maximum_length: …, buffer: name.as_ptr() as *mut u16 }`（`NtOpenFile` 不写该缓冲）；所有 `dir.join(&child.name)` 改 `dir.join(child.os_name())`（仅 DirLink/错误/子目录入队时发生，每目录少量）。
- **边界与坑**：`name.len() ≤ 255`，`len*2 ≤ 510` 适配 `u16`；`Dir::remove_file` 的调用点（并行 `remove`、顺序 `remove_tree_seq`）同步改为传 `&child.name`；`is_dot` 不变。
- **验收标准**：单目录 4,000 文件基准不退化；`tests/rm_paths.rs` 怪名字用例全过。
- **进度记录**：2026-12-15 完成。`Child { name: Box<[u16]> }` + `Child::os_name()`；`list()` 改用 `units.to_vec().into_boxed_slice()`；`Dir::remove_file(&self, name: &[u16])` 直接把名字切片填进 `UNICODE_STRING`（不再 `encode_wide().collect()`）；`purge.rs` / `tree_size` 中拼路径改调 `os_name()`。
  - 基准（`bench-results/20261215-122543.json`，quick 2 次中位，vs `122030`）：`flat -rf` 2801 vs 2570 ms（+9.0%），同轮 `many -rf` +0.7%、`ro` +6.4~6.8%，为机器噪声整体漂移，无结构性退化；后续 T2.2/T2.3 再复核。
  - `cargo test` 115 passed，clippy 干净。

### T2.6 监控线程 Condvar + 懒 spawn（P-8） `[x]`

- **优先级/预计/依赖**：P1 / 1.5h / T0.2 ｜ **对应报告**：P-8
- **涉及位置**：`src/purge.rs:226-243,282-288`、`267-280`
- **改法**（监控线程，必做）：
  ```rust
  let stop = Arc::new((Mutex::new(false), Condvar::new()));
  let monitor = (!plan.quiet && std::io::IsTerminal::is_terminal(&std::io::stderr())).then(|| {
      let progress = Arc::clone(&progress);
      let stop = Arc::clone(&stop);
      std::thread::spawn(move || {
          use std::io::Write as _;
          let (lock, cv) = &*stop;
          let mut done = lock.lock().unwrap();
          let mut last = 0u64;
          loop {
              let (guard, _) = cv.wait_timeout(done, Duration::from_millis(200)).unwrap();
              done = guard;
              if *done { break; }
              let now = progress.removed.load(Ordering::Relaxed);
              let rate = now.saturating_sub(last) * 5;
              last = now;
              let _ = write!(std::io::stderr(), "\r删除中 {now} 项  {rate}/s      ");
              let _ = std::io::stderr().flush();
          }
      })
  });
  // 收尾：
  { let (lock, cv) = &*stop; *lock.lock().unwrap() = true; cv.notify_all(); }
  if let Some(monitor) = monitor {
      let _ = monitor.join();
      let _ = write!(std::io::stderr(), "\r{}\r", " ".repeat(48));
      let _ = std::io::stderr().flush();
  }
  ```
  懒 spawn（可选，低优先）：把 `Walk` 包成 `Arc` 用 `std::thread::spawn` 替代 `thread::scope`，`paced()` 提升 `allowed` 时补建线程；若嫌改动大，可先只做"当 `most > 1` 且 `sharing` 为真时按 `min(most, 4)` 启动"的折中，并在代码注释说明。
- **验收标准**：TTY 下 200 文件短任务尾延迟 < 50 ms（人工/计时）；现有测试全过。
- **进度记录**：2026-12-15 完成。监控线程改用 `Arc<(Mutex<bool>, Condvar)>` + `wait_timeout(200ms)`，收尾置位并 `notify_all()`，`join()` 不再固定等满 200 ms（短任务尾延迟从 ≤200 ms 降到线程调度级）。懒 spawn：现有 `thread::scope` 只在 `Walk::work(Alone)` 返回 `sharing`（已删满 64 项且有可分片/目录）后才 spawn helper，短任务本来就不开线程，保留该结构并在注释记录。基准（`bench-results/20261215-131301.json`，quick 2 次中位，vs `130727`）：非 TTY 下监控线程不启动，`many -rf` 2777 vs 2780 ms（−0.1%），其余项受机器波动 +2~31%；无代码路径差异。`cargo test` 120 passed，clippy 干净。

### T2.7 单句柄目录引擎（P-1 + S-2 根治 + F-4 基础） `[x]`

- **优先级/预计/依赖**：P0 / 3–5d / T2.2、T2.4、T2.5、T0.2 ｜ **对应报告**：P-1、S-2、F-4、F-7
- **涉及位置**：`src/win.rs:324-481`（`list`/`open_dir`/`Dir`）、`src/purge.rs:155-210`（`Node/Task/Walk`）、`370-503`（`empty/remove/done`）、`547-646`（`Frame/remove_tree_seq`）
- **设计要点（按顺序实现）**：

  **第 1 步：win.rs 增加原语**（常量见报告 §1.3 P-1）：
  ```rust
  const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
  const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
  const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x0000_4000;
  const SYNCHRONIZE: u32 = 0x0010_0000;
  const FILE_ATTRIBUTE_TAG_INFO_CLASS: u32 = 9;
  const STATUS_NO_MORE_FILES: i32 = 0x8000_0006u32 as i32;
  const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
  const IO_REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;

  // ntdll extern 增加：
  fn NtQueryDirectoryFile(
      handle: isize, event: isize, apc: *const core::ffi::c_void, ctx: *const core::ffi::c_void,
      iosb: *mut IoStatusBlock, info: *mut core::ffi::c_void, len: u32,
      class: u32, single: u8, name: *mut UnicodeString, restart: u8,
  ) -> i32;
  // kernel32 extern 增加：
  fn GetFileInformationByHandleEx(handle: isize, class: u32, buf: *mut core::ffi::c_void, len: u32) -> i32;

  #[repr(C)]
  struct FullDirInfo {
      next_entry_offset: u32, file_index: u32,
      creation_time: i64, last_access_time: i64, last_write_time: i64, change_time: i64,
      end_of_file: i64, allocation_size: i64,
      file_attributes: u32, file_name_length: u32, ea_size: u32,
      // 名字紧跟其后，偏移 68（u16 对齐）；整体按 8 字节对齐
  }
  ```
  `Dir` 新方法：
  - `raw(&self) -> isize`；
  - `nt_open_relative(root: isize, name: &[u16], access: u32, options: u32) -> io::Result<isize>`（从现有 `remove_file` 抽出 `ObjectAttributes`/`UnicodeString` 构造）；
  - `open_child_dir(&self, name: &[u16]) -> io::Result<Dir>`：access = `DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE`，options = `FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT`；成功后 `is_name_surrogate()` 复核（是则按链接处理并关闭句柄）；
  - `list(&self) -> io::Result<Vec<Child>>`：64 KB 缓冲循环 `NtQueryDirectoryFile(..., class=2 /*FileFullDirectoryInformation*/, single=0, restart=首轮)`，`STATUS_NO_MORE_FILES` 结束、`STATUS_BUFFER_OVERFLOW` 继续；条目名从偏移 68 取 `file_name_length/2` 个 u16；`kind` 用 `ea_size`（带 `ATTR_REPARSE` 时为 tag）与 `IO_REPARSE_TAG_NAME_SURROGATE` 判定；`Child.name` 用 T2.5 的 `Box<[u16]>`；
  - `is_name_surrogate(&self) -> io::Result<bool>`：`GetFileInformationByHandleEx(handle, 9, &mut [u32; 2], 8)`，`attrs & ATTR_REPARSE != 0 && tag & 0x2000_0000 != 0`；
  - `remove_dir_link(&self, name: &[u16]) -> io::Result<()>`：`nt_open_relative(DELETE, FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT | FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT)` → `mark_delete` → close；
  - `delete(self) -> io::Result<()>`：`mark_delete(self.0, &mut iosb)` 后 `drop(self)`（`Drop` 关闭句柄）；失败返回错误；
  - `open_dir_handle(path: &Path) -> io::Result<Dir>`：按完整路径 `CreateFileW` 打开（access 同上，`FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`），供顶层/顺序引擎使用；若 `ACCESS_DENIED` 则退回只带 `FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES` 的句柄（只读遍历，删目录时会失败并上报）。
  - 注意：`NtQueryDirectoryFile` 返回的 `iosb.status` 与返回值同义；`FullDirInfo` 读取用 `ptr::read_unaligned` 或保证偏移对齐（entries 8 字节对齐，安全）。

  **第 2 步：并行引擎改造**：
  ```rust
  struct Node {
      path: PathBuf,                 // 仅用于报错/显示
      name: Option<Box<[u16]>>,      // 相对 parent_dir 的名字（根节点 None）
      parent_dir: Option<Arc<Dir>>,  // 父目录句柄（父节点未删前一直有效）
      dir: Option<Arc<Dir>>,         // 本目录已打开的句柄（empty 时填充）
      parent: Option<usize>,
      left: usize,
      failed: bool,
  }
  ```
  - `remove_tree`：`let top_dir = win::open_dir_handle(path)` 成功则 `nodes[0].dir = Some(Arc::new(top_dir))`；失败则把错误写入 `failed` 返回（与现在 `list` 失败一致）。
  - `empty(node)`：
    1. 若 `nodes[node].dir` 为 None：取 `(parent_dir, name)` 调 `parent_dir.open_child_dir(name)`；`NotFound` → `done(node,false)` 返回；`is_name_surrogate` 为真（枚举后被换成链接）→ `parent_dir.remove_dir_link(name)` 并按结果 `done(node, failed)`；其他错误 → `report(path, e)` + `done(node,true)`。
    2. `let dir = nodes[node].dir.clone().unwrap(); let children = dir.list()?;`（失败同现在：`NotFound` 忽略、其余 report + `done`）。
    3. 文件 < `PARALLEL_MIN`：`self.remove(&dir, &files)`（直接用句柄，不传路径）；否则按 `per` 切片，`Task::Files(node, Arc<Folder{ dir: Arc::clone(&dir) }>, chunk)`（`Folder.path` 仅报错用）。
    4. 子目录 `Kind::Dir`：入队 `Node { path: path.join(name_os), name: Some(child.name), parent_dir: Some(Arc::clone(&dir)), dir: None, parent: Some(node), left: 0, failed: false }`（**不预先打开**，控制句柄数）。
    5. `Kind::DirLink`：`dir.remove_dir_link(&child.name)`（`--one-file-system` 逻辑在 T3.2 接入）。
  - `remove(&self, dir: &Dir, files: &[Child]) -> bool`：循环 `dir.remove_file(&child.name)`；失败时按 T1.2 的 `may_fallback_to_path` 决定是否全路径回退（保留）；`DirLink` 分支 `dir.remove_dir_link`。
  - `done(node)`：`left==0` 时取走 `nodes[node].dir`（`Option<Arc<Dir>>`），drop 锁后 `Arc::try_unwrap(dir)` → `d.delete()`；`try_unwrap` 失败（不应发生）或 `delete` 失败 → 报错（除非 `failed` 已为真）。随后 `node = parent` 继续。
  - 取消：`done` 里现有 `if queue.cancelled { return; }` 保留；句柄随 `Queue` 释放。
  - 句柄数上界：每个"正在被清空"的目录持有一个句柄 + 每个待处理子节点持父目录 `Arc`（共享同一句柄），即 O(活跃深度 × 线程数 + 1)，不会因某目录有 1 万个兄弟子目录而一次打开 1 万个句柄。

  **第 3 步：顺序引擎改造**：`Frame { path, attrs, dir: Option<Dir>, children }`；顶层 `open_dir_handle`；子目录 `frame.dir.open_child_dir`；文件 `dir.remove_file`；`DirLink` `dir.remove_dir_link`；目录收尾 `stack.pop()` 后 `dir.delete()`（`allow()` 之后）；`Frame` 不再持有可选 `handle` 的旧语义。`Sink` 回调签名不变。

- **边界与坑**：
  - `FILE_OPEN_REPARSE_POINT` 对**顶层**目录：若顶层是 name-surrogate 链接，`open_dir_handle` 打开的是链接本身，`list` 会失败（不是目录内容）——但顶层链接在 `remove_operand` 已按 `ItemKind` 分流，不会进 `remove_tree`；若被竞态替换，`is_name_surrogate()` 复核应拦截（`remove_tree` 入口对 top 做一次检查）。
  - `ea_size` 作为 reparse tag 的语义用 junction 测试验证；若实测不符，改用打开后的 `is_name_surrogate()` 复核（已有）即可。
  - 目录句柄以 `DELETE` 打开时，若目录被其他进程以不带 `FILE_SHARE_DELETE` 的方式打开，`CreateFileW` 会失败 → 报错（与删除失败语义一致）。
  - `NtQueryDirectoryFile` 的 `FileName` 参数传 `ptr::null_mut()`；`RestartScan` 首轮 1、之后 0。
  - 保留旧 `list()/open_dir()/Dir::remove_file` 直到所有调用点迁移完成再删，避免中途无法编译。
- **验收标准**：`cargo test` 全绿（含 junction/深树/只读/锁定文件）；`bench.py`：`node_modules` 语料（T0.2 若无法生成真实 node_modules，用 2,000 目录 × 10 文件替代）墙钟/CPU 不劣于改造前且 IRP 总数下降（WPA 或进程 CPU 时间代理指标）；200 层深树基准不退化；S-2 不再依赖回退（配合 T1.2）。
- **新增测试**：`rm_engine.rs` 增加 `a_tree_of_many_sibling_dirs_deletes`（2,000 目录 × 5 文件，60 s 超时）；`rm_links.rs` 增加"子目录在枚举后被替换为 junction"的确定性模拟（可选：用测试专用环境变量在 `empty` 前暂停并替换，验证不会删到目标；至少补 `is_name_surrogate` 单测）。
- **进度记录**：2026-12-15 完成。`win.rs`：删除 `FindFirstFileExW/FindNextFileW/FindClose` 与 `FindData`；新增 `FullDirInfo`（`#[repr(C, packed(4))]`，const 断言 68 字节）、`NtQueryDirectoryFile` 64 KB 循环（`STATUS_BUFFER_OVERFLOW/SUCCESS` 都继续，直到 `STATUS_NO_MORE_FILES`/`STATUS_NO_SUCH_FILE`）、`GetFileInformationByHandleEx(9)`；`Dir` 新增 `open_child_dir`/`is_name_surrogate`/`remove_dir_link`/`delete`/`list`，抽出 `nt_open_relative`；新增 `open_dir_handle`（`DELETE` 权，ACCESS_DENIED 回退只读句柄）、`open_top_dir`（入口复核非链接）、`is_link_tag`；`tree_size` 改用句柄遍历；`list` 判定用 `ea_size` 的 name-surrogate 位（`is_link_tag`）。`purge.rs`：`Node` 持 `name/parent_dir/dir`，子节点入队只带父句柄、`empty` 时打开并复核 `is_name_surrogate`（被换成链接则 `remove_dir_link`）；文件/链接/目录全走句柄；`done` 取节点句柄 `Arc::try_unwrap` 后 `delete()`，失败才回退完整路径；顺序引擎 `Frame.dir: Dir` 同样全走句柄。
  - 修复过程发现两处必须注意的 Windows 细节：`FILE_FULL_DIRECTORY_INFORMATION` 文件名字段在偏移 68（不是 8 字节对齐的 72）；`NtQueryDirectoryFile` 返回 `STATUS_SUCCESS` 不代表读完，必须继续到 `STATUS_NO_MORE_FILES`（否则 >64 KB 的大目录会截断，2000 兄弟目录用例首次捕获）。
  - 新增测试：`a_tree_of_many_sibling_dirs_deletes`（受本机逐文件创建 ~5 ms 影响，2,000 目录里每 10 个带 5 文件、其余空目录，保证测试可跑）、`a_large_directory_listing_returns_every_entry`（700 条 >64 KB）、`link_tags_are_recognized_by_the_name_surrogate_bit`、`a_plain_directory_is_not_a_name_surrogate`。
  - 基准（`bench-results/20261215-125200.json`，quick 2 次中位，vs `123046`）：`many -rf` +8.8%（噪声，两轮 3362/2953 ms）、`-j 8` −5.6%、`-r` −8.9%、`flat` −2.5%、`ro` ±1.4%；无结构性退化。`cargo test` 119 passed，clippy 干净。

### T2.8 多操作数并行 / 多根 Walk（P-9） `[x]`

- **优先级/预计/依赖**：P2 / 1d / T2.7 ｜ **对应报告**：P-9
- **改法（可按时间决定只做其一）**：
  1. `purge::remove_trees(roots: &[PathBuf], plan: &Plan) -> Report`：`remove_tree` 内部改为接受多根（`Queue.nodes` 初始为各根 `parent: None`，`folders = 0..n`），`main::run` 把 `fast` 条件下**连续的多个递归目录操作数**合并成一次调用；错误显示用"找到包含该失败路径的根 `Mapped`"（`maps.iter().find(|m| failed.starts_with(m.base()))`，否则 `failed.display()`）。
  2. 文件操作数：`run()` 里当 `mapped.len() > 64` 且都是 `ItemKind::File`（需先 `attributes`）时，按父目录 `HashMap<PathBuf, Vec<usize>>` 分组，每组 `open_dir_handle` 一次，`Task` 分片删除（可复用 `purge` 里的线程池或简化的 `scope` 分块）；错误逐项上报。
  3. `win::verbatim_absolute(abs: &Path) -> PathBuf`：`remove_operand` 已有 `path = absolute(...)`，直接传它避免 `verbatim()` 里二次 `absolute()`（注意：只有调用方保证已绝对且已归一化时才用）。
- **验收标准**：300 个文件操作数基准从 724 ms 降到 < 400 ms；`rrm -rf dir1 dir2 dir3` 行为与逐个一致（含失败退出码）。
- **新增测试**：`rm_basic.rs`：多目录操作数部分失败；`rm_paths.rs`：相对/绝对混合。
- **进度记录**：2026-12-15 完成（按"可只做其一"落地方案 1 + 3，方案 2 的文件操作数分组未做，见下）。`purge::remove_trees(roots: &[PathBuf], plan)` 支持多根：逐根 `open_top_dir` 入 `nodes/folders`，打不开记入 `report.failed`，其余共用一次 `Walk`；`remove_tree` 保留为单根包装。`main::run` 在 `fast`（`-r/-rf`、无 `-v`、无 `-i`、非终端只读询问、非 `--recycle`）时把连续满足护栏的目录操作数合并调用 `remove_trees`；错误按 `failed.starts_with(entry.base())` 找回所属操作数并用 `entry.show` 回显。`fast_dir_root` 复用原有 `.`/`..`/cwd/preserve-root 护栏，不满足就把操作数交还 `remove_operand`（行为与报错不变）。新增 `win::verbatim_absolute(&Path)`，`remove_operand`/`fast_dir_root` 不再二次 `absolute()`。
  - 未做方案 2（>64 个文件操作数按父目录分组）：属 P2 的可选优化，本轮优先完成阶段 3 安全/对齐；300 文件操作数路径行为未变（仍逐项 `remove_operand`）。
  - 新增测试：`multiple_directory_operands_are_removed_together`、`multiple_directory_operands_report_the_right_operand_on_failure`、`a_multi_root_batch_mixes_relative_and_absolute_operands`。
  - 基准（`bench-results/20261215-132903.json`，quick 2 次中位，vs `132123`）：`many -rf` 3071 ms（+1.5%）、`-r` 2854（+0.5%）、`-rv` −17.3%，其余 ±5~13% 属机器波动。`cargo test` 125 passed，clippy 干净。

### T2.9 自适应调速改进（P-10） `[x]`

- **优先级/预计/依赖**：P2 / 4h / T0.2、T2.3 ｜ **对应报告**：P-10
- **改法**：
  1. `Timing` 增 `next_eval: u32`、`window_start` 在 `remove_tree` 时初始化为 `Instant::now()`、`cpu_last` 首次评估时取 `process_cpu_time()`；`paced()` 每 32 次才做时间检查：`if n % 32 != 0 { return; }`，满足 `n >= next_eval && elapsed >= 250ms` 才进锁评估，`next_eval = n + WINDOW`。
  2. 评估时持 `queue` 锁读 `active`，用 `effective = queue.active.max(1).min(allowed)` 记 `best_allowed`（按实际并发记账），`grow` 仍从 `allowed` 起算。
  3. 首个窗口（`best_rate.is_none()`）只用于建立 `base_cpu` 与 `best_rate`，之后按原逻辑；`settled` 后每 8 个窗口允许 `allowed = (allowed + 1).min(most)` 试探一次。
  4. `default_threads()` 改为 `available_parallelism().map_or(4, |n| n.get().min(8))`；用基准验证默认 vs `-j 4`（3 轮）。
  5. 更新 `purge.rs` 单测（`pace_of` 签名不变则原用例保留，补 `effective` 记账相关用例若抽出纯函数）。
- **验收标准**：`bench.py` 3 轮：默认不慢于现版本（≤3.08 s 或至少 −2%），`-j 1` 不变；`-j 8` 仍快于默认或持平。
- **进度记录**：2026-12-15 完成。`Pace` 增 `next_eval: AtomicU32`，`paced()` 每 32 次检查 `n >= next_eval` 后进锁，`elapsed >= 250ms` 才评估并把 `next_eval = n + WINDOW`；`Timing` 增 `last_ops`/`settled_windows`，`window_start/cpu_last` 在 `Pace::new()` 初始化；评估持 queue 锁取 `active = queue.active.max(1).min(queue.allowed)` 传入 `pace_of(.., active, ..)`，`best_allowed` 记有效并发；首窗只建 `base_cpu/best_rate`；settled 后每 8 个窗口返回 `(allowed+1).min(most)` 试探；`default_threads()` 改为核数上限 `min(8)`，CLI HELP 与 README 同步。单测更新 `window` helper 并新增 `best_allowed_records_the_effective_concurrency`、`settled_mode_probes_one_more_thread_every_eight_windows`。
  - 基准（`bench-results/20261215-132123.json`，quick 3 次中位，vs `131301`）：默认 `many -rf` 3026 ms、`-j 8` 3003 ms（持平，默认已等于 -j 8）；`-j 1` 6998 ms（本轮机器波动，前轮 6115 ms）；`flat` 2919 ms、`-r` 2839 ms、`ro` 1607–1755 ms，均 ≤3.08 s 验收线（`flat` 本轮受机时波动偏高）。另做 3 轮交替对比（10 目录×100 文件）：默认中位 1131 ms vs `-j 4` 1098 ms（差 3%，噪声内）。`cargo test` 122 passed，clippy 干净。

### T2.10 回收站 `tree_size` 限值/取消/头部读（P-12） `[x]`

- **优先级/预计/依赖**：P2 / 2h / T0.1 ｜ **对应报告**：P-12、F-2
- **涉及位置**：`src/win.rs:503-522`、`src/recycle.rs:99-115,176-210`
- **改法**：
  1. `pub fn tree_size(dir: &Path, limit: Option<u64>) -> Option<(u64, u64)>`：循环开头检查 `cancel_flag()`（为真返回 None）；累加 bytes 后 `if limit.is_some_and(|m| bytes > m) { return Some((bytes, files)); }`。
  2. `recycle()` 里 `let limit = drive.max_mb.map(|mb| u64::from(mb) * 1024 * 1024); let (size, files) = win::tree_size(&verbatim, limit)?;`（若被取消，`recycle_one` 已按 T1.4 静默返回 130）。
  3. `layout_ok`：`fs::read(entry.path())` 改为 `File::open` + `read_exact(&mut [0u8; 8])`（读不到按 `None` 处理，与现状一致）。
- **验收标准**：现有回收站行为不变；构造一个 `MaxCapacity` 很小的场景（或单测 `tree_size` 的 limit 参数）验证超限提前返回。
- **新增测试**：`win.rs` 或 `recycle.rs` 单测：临时目录若干文件，`tree_size(dir, Some(1))` 返回的 bytes > 1 且不遍历完全部（可用大量文件粗略验证耗时）。
- **进度记录**：2026-12-15 完成。`win::tree_size(dir, limit: Option<u64>)` 累加后超限立即返回；`recycle::recycle` 由 `drive.max_mb` 算 `limit` 传入（取消时返回 None，`recycle_one` 静默 130 不变）；`layout_ok` 改为 `File::open + read_exact(&mut [0u8;8])`。单测 `tree_size_stops_once_the_limit_is_exceeded`（20×4 字节，limit 10 提前返回）。`cargo test` 120 passed，clippy 干净。

---

## 7. 阶段 3 任务卡（对齐细节、回收站与测试）

### T3.1 重解析点按 tag 判定（F-4 / R-6） `[x]`

- **优先级/预计/依赖**：P1 / 2h / T2.7 或独立（T2.7 前可先用 `FindData.reserved0`）｜ **对应报告**：F-4
- **涉及位置**：`src/win.rs:351-359`（`list`）、`win.rs:491-500`（`attributes` 旁新增 `attribute_tag`）、`src/purge.rs:44-52`（`ItemKind::of`）、`src/main.rs:121-138`、`src/recycle.rs:94-106`
- **改法**：
  1. `list()`：`let tag = data.reserved0; let is_link = attrs & ATTR_REPARSE != 0 && tag & IO_REPARSE_TAG_NAME_SURROGATE != 0;`（T2.7 后用 `ea_size`）；`Kind` 判定同步。
  2. 新增 `win::attribute_tag(path) -> io::Result<(u32, u32)>`（`CreateFileW(0, share all, OPEN_EXISTING, BACKUP_SEMANTICS|OPEN_REPARSE_POINT)` + `GetFileInformationByHandleEx(9)`，返回 `(attributes, reparse_tag)`；非 reparse 时 tag=0）。`main.rs` 的 `remove_operand` 改用它（替换 `win::attributes`），`ItemKind::of(attrs, tag)`：`Link` 仅当 `attrs & REPARSE != 0 && tag & NAME_SURROGATE != 0`；否则按 `ATTR_DIRECTORY` 分 Dir/File。
  3. `recycle.rs:94`：改为 `let tag = win::attribute_tag(&verbatim)?.1; if tag & NAME_SURROGATE != 0 || is_cloud_tag(tag) { return Err("链接或云占位符…") }`；`is_cloud_tag = (tag & 0xFFFF_0000) == 0x9000_0000`（`IO_REPARSE_TAG_CLOUD*` 家族）；WOF（0x80000017）放行。
- **边界与坑**：OneDrive 目录/文件、ProjFS 目录（`IO_REPARSE_TAG_PROJFS`）、WOF 文件都**不再**被当链接；真正 symlink/junction 仍按链接只删链接；`--recycle` 对云占位符保持拒绝。若 `NtQueryDirectoryFile` 的 `ea_size` 与预期不符，以 `is_name_surrogate()` 复核兜底。
- **验收标准**：单测 `is_link_tag` 对 0xA0000003/0xA000000C/0x9000001A/0x9000001C/0x80000017 判定正确；WOF 文件 `-i` 询问措辞为 regular file；junction 用例全过。
- **新增测试**：`win.rs`/`purge.rs` 纯函数单测；`rm_links.rs` 保持 junction 用例；若环境有 OneDrive 目录可手工验证（写入进度记录）。
- **进度记录**：2026-12-15 完成。`win` 新增 `is_cloud_tag`（高 16 位 0x9000）、`attribute_tag(path)`（`CreateFileW(0, 全共享, OPEN_EXISTING, BACKUP_SEMANTICS|OPEN_REPARSE_POINT)` + `GetFileInformationByHandleEx(9)`，非重解析 tag=0）；`purge::ItemKind::of(attrs, tag)` 仅在 `is_link_tag` 时为 Link，WOF/OneDrive/ProjFS 保持 File/Dir；`main::remove_operand`/`fast_dir_root` 改用 `attribute_tag`；`recycle` 拒绝 name-surrogate 链接与云占位符（WOF 放行）。`win::list` 在 T2.7 已用 `ea_size` 的 name-surrogate 位。
  - 单测：`link_tags_are_recognized_by_the_name_surrogate_bit` 补充 tag=0；新增 `cloud_tags_are_recognized`、`attribute_tag_of_a_plain_file_reports_no_reparse_tag`、`non_surrogate_reparse_points_keep_their_file_or_dir_kind`。本机无 OneDrive/ReFS 卷，云占位符/OneDrive 手工验证未做；junction 用例全过。`cargo test` 128 passed，clippy 干净。

### T3.2 `--one-file-system` 语义与提示（F-7） `[x]`

- **优先级/预计/依赖**：P1 / 3h / T3.1 ｜ **对应报告**：F-7
- **改法**：
  1. `Child` 记录 `reparse_tag: u32`（或 `kind` 细分 `DirLink` 时保存 tag）；`Walk`/`Plan` 记录起始卷 `root_volume: Option<String>`（`GetVolumeNameForVolumeMountPointW(drive_root)`）。
  2. 仅当 `tag == 0xA0000003`（`IO_REPARSE_TAG_MOUNT_POINT`）时视为可能的跨卷挂载点：对链接路径调 `GetVolumeNameForVolumeMountPointW(link + "\")` 取目标卷，与 `root_volume` 比较；不同 → 跳过并 `eprintln!("rrm: skipping '{}', since it's on a different device", shown)`；相同或取不到 → 按链接删除。
  3. 同卷 junction / 目录 symlink：无论是否 `--one-file-system` 都只删链接本身；文件符号链接本就不跨卷，不受影响。
  4. README 第 56、134 行与帮助文本同步修改（删除"连链接也不删"的过度声明）。
- **验收标准**：`--one-file-system` 下同卷 junction 树可完整删除；跨卷挂载点被跳过且提示；不开启时行为不变。
- **新增测试**：`rm_links.rs`：同卷 junction + `--one-file-system` 成功；跨卷挂载点测试若无法创建（需管理员 `mountvol`）则跳过并在注释说明。
- **进度记录**：2026-12-15 完成。`Child` 增 `reparse_tag`（非重解析点 0）；`win` 新增 `IO_REPARSE_TAG_MOUNT_POINT`、`volume_name_of_root`、`mount_target_volume`（`plain` 后补 `\` 调 `GetVolumeNameForVolumeMountPointW`）、`is_other_volume_mount(link, tag, root_volume)`（仅 `tag == MOUNT_POINT` 且能取到根卷/目标卷且不同才跳过）；`Walk` 增 `root_volume`（多根取第一个成功根），并行/顺序引擎的 `DirLink` 分支不再一律跳过，仅跨卷挂载点打印 `rrm: skipping '<path>', since it's on a different device` 并保留；同卷 junction/目录符号链接照常只删链接本身；竞态被替换为链接的目录也查 `attribute_tag` 复核。README/HELP 同步修正“连链接也不删”的过度声明。
  - 测试：`rm_links.rs` 原 `one_file_system_keeps_junctions_alone` 改为 `one_file_system_still_removes_same_volume_junctions`（同卷 junction 树完整删除且目标完好）；新增 `only_mount_point_tags_need_a_volume_check` 单测（symlink tag 不比较卷、目标卷取不到按链接删除）。本机无第二卷/管理员 `mountvol`，跨卷挂载点真实创建跳过并在测试注释说明。`cargo test --test rm_links --test rm_engine` 全过，clippy 干净。

### T3.3 询问措辞（F-8） `[x]`

- **优先级/预计/依赖**：P2 / 1.5h / T0.1 ｜ **对应报告**：F-8
- **涉及位置**：`src/main.rs:306-322`
- **改法**：
  ```rust
  fn allow(map: &Mapped, kind: ItemKind, path: &Path, attrs: u32, options: &Options) -> bool {
      let what = match kind {
          ItemKind::File => {
              let empty = fs::symlink_metadata(path).is_ok_and(|m| m.len() == 0);
              if empty { "regular empty file" } else { "regular file" }
          }
          ItemKind::Link => "symbolic link",
          ItemKind::Dir => "directory",
      };
      if options.interactive == Interactive::Always {
          return ask(&format!("remove {what} '{}'? ", map.show(path)));
      }
      // 目录的 R 属性是"自定义文件夹"标志，不代表写保护
      if !options.force && kind != ItemKind::Dir && attrs & win::ATTR_READONLY != 0 && stdin_is_terminal() {
          return ask(&format!("remove write-protected {what} '{}'? ", map.show(path)));
      }
      true
  }
  ```
  （可选）`-i` 的 descend 询问对只读目录加 `write-protected`：需给 `Sink::descend` 加 `attrs` 参数，改动小。
- **验收标准**：`rrm -i empty.txt` 文案 `remove regular empty file` 与 Git rm 一致；带 R 属性的目录在 TTY 下不再触发 `write-protected directory` 询问。
- **新增测试**：`rm_interactive.rs` 空文件/只读文件措辞断言；`rm_diff_gitbash.rs` 增加空文件 `-i` 场景（比较错误类别需扩展 `category()` 识别 `regular empty file`）。
- **进度记录**：2026-12-15 完成。`main::allow` 对 `ItemKind::File` 用 `fs::symlink_metadata(path).len()==0` 区分 `regular empty file`；`write_protected = !force && kind != Dir && attrs&READONLY`，`-i` 与只读询问统一输出 `remove [write-protected ]{what} '...'?`（与 Git rm 实测一致：`-i` 只读文件也是 write-protected 措辞，目录 R 属性不算）；`Reporter::allow` 的无锁预判同步加 `kind != Dir`。未做可选 descend 的只读目录措辞。
  - 差分探针实测 Git rm：空文件 `-i` → `remove regular empty file`；只读文件 `-i` → `remove write-protected regular file`，按此对齐。
  - 新增测试：`i_empty_file_says_regular_empty_file`、`i_read_only_file_is_called_write_protected`；`rm_diff_gitbash.rs` 新增 `an_empty_file_with_interactive` 并扩展 `category()` 的 `remove regular empty file`。`cargo test --test rm_interactive --test rm_diff_gitbash` 全过（20 + 11），clippy 干净。

### T3.4 输出分隔符 + quotearg 转义（F-9 / S-6） `[x]`

- **优先级/预计/依赖**：P1 / 3h / T0.1 ｜ **对应报告**：F-9、S-6
- **涉及位置**：`src/paths.rs:43-63`、`src/main.rs:313-319,330-344`、`src/recycle.rs:119-121`、`src/main.rs:260-263`
- **改法**：
  1. `Mapped::show`：`let sep = if self.original.contains('/') && !self.original.contains('\\') { '/' } else { match self.flavor { Windows | Unc => '\\', _ => '/' } };`
  2. 新增 `fn quote(name: &str) -> String`：普通字符（无控制符、无 `'`）返回 `format!("'{name}'")`；含控制字符（<0x20、0x7F、0x80-0x9F）或 `'` 时返回 `$'...'` 形式（`\n` `\r` `\t` `\\` `\'`，其余 `\xNN`）；所有 `removed '{}'`、`cannot remove '{}'`、询问 `'{}'`、`recycled '{}'` 改为对显示名调用 `quote()`。`map.show()` 仍返回未转义字符串（供内部判断），只在拼输出时转义。
  3. 删除 `recycle.rs:119-121` 的 `  {} → {}` stderr 行（或仅在环境变量 `RRM_DEBUG` 下输出）。
- **验收标准**：`rrm -rv build/` 输出 `removed 'build/obj/x.o'`（与 Git rm 同形）；含换行/ESC 的文件名输出为 `$'...'` 且终端无原始控制符；普通文件名输出不变（现有测试全过）。
- **新增测试**：`rm_paths.rs`：用 `\\?\` 创建含 `\n`/`\x1b` 的文件名，`rrm -v` 输出断言含 `$'` 且不含原始 ESC；`-rv build/` 分隔符断言。
- **进度记录**：2026-12-15 完成。`Mapped::show` 分隔符改为：原文含 `/` 不含 `\` 时用 `/`，否则按 flavor（Windows/Unc `\`，Msys/Wsl `/`）——`-rv build/` 输出 `removed 'build/obj/x.o'`；`main::quote(name)` 普通名 `'name'`，含控制字符（`char::is_control()`）/单引号时用 `$'...'`，转义 `\n \r \t \\ \'`，其余控制字符按 UTF-8 字节 `\xNN`；所有 `removed`/`cannot remove`/询问/`recycled`/`skipping`/拒绝 `.` 的输出统一走 `quote()`；`recycle.rs` 删除 verbose 的 `  {} → {}` 调试行。README 输出节补充说明。
  - 环境限制：本机 NTFS 与 `\\?\` 也不允许文件名含 0x00–0x1F（`fs::write` 返回 os error 123），因此控制字符转义改由 `main` 单测 `quote_escapes_control_characters_and_single_quotes` 覆盖；集成测试 `a_single_quote_in_a_name_uses_dollar_quoted_output` 用合法单引号名验证 `$'...'` 与 `\'`；另新增 `verbose_separator_follows_the_operand_style`。`cargo test --test rm_paths --test rm_basic --test rm_interactive` 全过（26+11+13），clippy 干净。

### T3.5 argv[0] 程序名 + `OsString` 操作数（F-11 / F-12） `[x]`

- **优先级/预计/依赖**：P2 / 4h / T0.1 ｜ **对应报告**：F-11、F-12
- **改法**：
  1. 程序名：`main.rs` 增加
     ```rust
     fn program_name() -> String {
         std::env::args_os().next().map(PathBuf::from)
             .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
             .filter(|s| !s.is_empty()).unwrap_or_else(|| "rrm".to_owned())
     }
     ```
     存 `static PROG: OnceLock<String>`；把 `main.rs`/`cli.rs` 里的 `"rrm: ..."`、`Try 'rrm --help'`、`map` 中的前缀改为 `prog()`（`HELP` 用法行保留 `rrm` 或动态生成均可）。注意 `cli::parse` 是纯函数，错误串里用 `crate::prog()` 或把 `prog` 作为参数传入（便于单测）。
  2. `OsString` 操作数：`Parsed::Run(Options, Vec<OsString>)`；`Mapped { path: PathBuf, flavor, original: OsString, display: String /* lossy 一次 */ }`；`paths::map(&OsStr)` 内部 `let text = operand.to_string_lossy();` 只用于判断/构造，返回 `original: operand.to_os_string()`；`refuses_dot(&map.display)`；`show()` 用 `display` 拼。`cli.rs` 解析时 `arg` 保持 `OsString`，选项判断对 `to_string_lossy` 做，操作数直接 push `arg`。
- **验收标准**：复制/改名为 `rm.exe` 后错误前缀为 `rm:`；用 Python 构造孤立代理参数（`subprocess` 传 `b'\xff'`? Windows 上需 `CreateProcessW` 直接传宽字符，测试可用 `\\?\` 或跳过，至少单测 `map` 接受 `OsString` 保留原样）。
- **新增测试**：`cli` 单测 `program_name` 不易测；`main` 单测 `display` 生成；`rm_paths.rs` 增加带 `'` 的路径输出（与 T3.4 一起）。
- **进度记录**：2026-12-15 完成。`main::prog()` 取 `argv[0]` 文件茎（`OnceLock`，空则回退 `rrm`），全部错误/提示/版本前缀改为 `prog()`；`cli::parse(prog, args)` 接收程序名用于错误串（单测仍传 `rrm`），`--help` 文本保留 `rrm` 用法行。操作数改为 `OsString`：`cli::Parsed::Run(Options, Vec<OsString>)`，`paths::map<S: AsRef<OsStr>>` 保留 `Mapped.original: OsString` 与一次性 lossy `display: String`（含未配对代理单测）；`refuses_dot`/`is_relative_operand` 及显示改读取 `display`，映射失败错误用 `text.to_string_lossy()`。README 输出节补充 argv[0] 说明。
  - 新增测试：`rm_basic.rs::error_prefix_follows_argv0`（复制二进制为 `rm.exe`，`--nope` 报 `rm: unrecognized option` + `Try 'rm --help'`）；`paths.rs::the_original_operand_is_kept_as_an_os_string`（`OsStringExt::from_wide` 含孤立代理）。`cargo test --bin rrm` 41 passed，`--test rm_basic/rm_paths/rm_guards` 27+11+13 全过，clippy 干净。

### T3.6 长选项严格解析 + 前缀缩写 + `--preserve-root=all`（F-13） `[x]`

- **优先级/预计/依赖**：P2 / 2h / T0.1 ｜ **对应报告**：F-13
- **改法**：
  1. 所有无值长选项：`if value.is_some() { return Err(format!("{prog}: option '--{name}' doesn't allow an argument")); }`。
  2. 前缀缩写：建立长选项名表 `["help","version","force","recursive","dir","verbose","one-file-system","no-preserve-root","preserve-root","recycle","quiet","interactive","threads","nice"]`；`--xxx` 先精确匹配，否则找前缀候选：1 个 → 采用；>1 → `option '--xxx' is ambiguous`；0 → 现有 `unrecognized option`。`--interactive=once` 等带值形式先按 `=` 拆再解析前缀。
  3. `--preserve-root=all`：`Options.preserve_root` 改枚举 `PreserveRoot { None, Root, All }`（默认 `Root`）；`All` 时在 `run()` 对每个操作数检查"操作数所在卷 != 父目录所在卷"→ 拒绝并提示；`--no-preserve-root` 置 `None`。帮助/README 更新。
- **验收标准**：`--force=yes` 报错；`--preserve-root=all` 被正确识别并生效（对跨卷操作数拒绝）；`--rec` 等价 `--recursive`；`--re` 报歧义。
- **新增测试**：`cli.rs` 单测一组；`rm_guards.rs` 解析用例。
- **进度记录**：2026-12-15 完成。`cli`：所有无值长选项带 `=值` 时报 `option '--x' doesn't allow an argument`；`LONG_OPTIONS` 名表 + `resolve_long` 精确优先、无歧义前缀唯一匹配、多个报 `is ambiguous`、无匹配报 `unrecognized`；`--interactive=once` 先拆 `=` 再解析缩写；`PreserveRoot { None, Root, All }`（默认 Root，`--no-preserve-root`→None，`--preserve-root=all`→All，其余值报 invalid argument）。`main`：`--preserve-root=all` 额外用 `win::volume_path_name`（`GetVolumePathNameW`）比较目录与父目录所在卷识别挂载点（`is_mount_point`），拒绝信息不变；`fast_dir_root` 同步排除。README/HELP 更新。
  - 计划验收写 `--rec` 等价 `--recursive` 且 `--re` 歧义，但 `--recycle` 也以 `rec` 开头按纯前缀会歧义；决策 D-7：将 `rec` 作为 `--recursive` 的兼容别名（精确命中），`--re` 仍在 recursive/recycle 间报歧义。
  - 测试：`cli` 新增 `long_options_reject_arguments_they_do_not_take`、`long_options_accept_unambiguous_prefixes` 并更新 `preserve_root_is_the_default`；`main` 新增 `mount_point_detection_matches_drive_root_and_not_plain_dirs`；`rm_guards.rs` 新增 `preserve_root_all_refuses_volume_root_and_allows_normal_dirs`。`cargo test --bin rrm --test rm_guards` 44+12 全过，clippy 干净。

### T3.7 `//server/share` 支持、拒绝 `\\.\`（F-14） `[x]`

- **优先级/预计/依赖**：P2 / 1h / T0.1 ｜ **对应报告**：F-14
- **改法**：
  1. `paths::map` 开头：`if text.starts_with("//") && !text.starts_with("//?/") && !text.starts_with("//./") { let unc = format!(r"\\{}", text[2..].replace('/', "\\")); … return Mapped { path: PathBuf::from(unc), flavor: Flavor::Unc, .. } }`；`//?/C:/x` 也归一化为 `\\?\C:\x`（verbatim 分支）。
  2. `text.starts_with(r"\\.\")` → `Err("不支持设备路径；请使用普通盘符路径或 \\\\?\\ 前缀")`。
- **验收标准**：`//server/share/x` 进入 UNC 分支（不可达共享时报系统错误而非"无法映射"）；`\\.\C:\x` 明确报错。
- **新增测试**：`paths.rs` 单测。
- **进度记录**：2026-12-15 完成。`paths::map`：`//server/share/x` → `\\server\share\x`（`Flavor::Unc`）；`//?/C:/x` → `\\?\C://x`；`//./...` 与 `\\.\...` 明确报 `不支持设备路径；请使用普通盘符路径或 \\?\ 前缀`。“纯斜杠” `/`、`//`、`///` 仍走原来的“不是 Windows 路径”报错（仅当 `//` 后含非 `/` 字符才按 UNC 解析）。
  - 新增单测：`forward_slash_unc_and_verbatim_are_normalized`、`device_paths_are_rejected_with_a_hint`。`cargo test --bin rrm` 46 passed，clippy 干净。

### T3.8 WSL 映射显式化/歧义消除（S-5） `[x]`

- **优先级/预计/依赖**：P1 / 2h / T0.1 ｜ **对应报告**：S-5
- **改法**：
  1. `paths.rs`：`wsl_bases()` 结果缓存 `OnceLock<Vec<String>>`；校验发行版名（非空、无 `\ / :`、非 `.`/`..`），`RRM_WSL_DISTRO` 非法时忽略并告警。
  2. 裸 POSIX 路径（非 `/x/...`、`/mnt/...`、`/cygdrive/...`）映射规则：若环境变量 `MSYSTEM` 存在（Git Bash）→ 直接报错并提示"Git Bash 下请写成 /c/... 或用 cygpath -w 转换"；否则保持现有"在默认 WSL 发行版里存在才映射"的行为（从 cmd/PowerShell 调用时语义明确），并在 README 说明。
  3. 可选新增 `--wsl` 强制按 WSL 映射（配合 `RRM_WSL_DISTRO`）。
- **验收标准**：Git Bash（`MSYSTEM` 设置）下 `rrm /tmp/x` 不再去探测 WSL，而是报错提示；cmd/PowerShell 下行为不变；`RRM_WSL_DISTRO=..\..` 被忽略。
- **新增测试**：`paths.rs` 单测（构造 `MSYSTEM` 不便，可把判定抽成 `fn should_probe_wsl(env_has_msystem: bool, distro: Option<&str>) -> bool` 单测）。
- **进度记录**：2026-12-15 完成。`wsl_bases()` 改为 `OnceLock` 缓存 `&'static [String]`；新增 `valid_wsl_distro`（非空、非 `.`/`..`、不含 `\ / :`），`RRM_WSL_DISTRO` 非法时忽略并告警（用 `prog()`），默认发行版名也经校验；新增 `should_probe_wsl(msystem, explicit_distro)`：`MSYSTEM` 存在且没有合法显式 `RRM_WSL_DISTRO` 时，裸 POSIX 路径直接报错并提示 `/c/...` 或 `cygpath -w`，cmd/PowerShell 下保持探测默认 WSL 发行版；显式指定合法发行版时 Git Bash 下也按 WSL 映射。未实现可选 `--wsl` 强制开关（现有 `RRM_WSL_DISTRO` 已覆盖该需求）。README 路径节同步说明。
  - 新增单测：`wsl_distro_validation_and_msystem_gate`（发行版名校验 + MSYSTEM/显式发行版判定）。`cargo test --bin rrm` 47 passed，clippy 干净。

### T3.9 回收站完善与测试（R-1..R-8 / E-3） `[x]`

- **优先级/预计/依赖**：P0 / 1d / T0.1 ｜ **对应报告**：§2.3
- **改动**：
  1. **单测**（`src/recycle.rs` `#[cfg(test)]`）：`encode` 字节布局（version/size/time/len/UTF-16LE+NUL、总长 28+2*(n+1)）；`extension`（`.gitignore`→`.gitignore`、`a.tar.gz`→`.gz`、`noext`→``、`foo.`→`.`）；`free_names`（100 次唯一、`$I`/`$R` 同 tag、扩展名保留、预置冲突名时换名）。
  2. `place()` 外层循环 8 次：`create_new` 遇 `AlreadyExists` 换名重试；`MoveFileExW` 失败清理 `$I`；错误信息区分"撞名"与"占用"。
  3. `layout_ok`：读 8 字节头（`File::open` + `read_exact`），抽查数 8 → 64 或全量；README 措辞同步。
  4. ReFS：实测 Dev Drive/ReFS 卷上回收站 `$I/$R` 行为（手工，记录到进度记录）；确认后 `fixed_ntfs` 改为 `fixed_recycle_fs` 允许 ReFS；未确认前保持 NTFS 并在 README 说明。
  5. 目录内云占位符：`tree_size` 遇到 CLOUD tag 文件返回特殊错误 → `recycle` 拒绝并提示（或文档说明不处理）。
  6. 门控集成测试：`RRM_TEST_RECYCLE=1` 时在 C: 临时文件上 `--recycle -v`，断言退出 0、文件消失、`$I` 记录含该路径（用 `win::user_sid()` 拼 `$Recycle.Bin\<SID>` 找 `$I`）；默认跳过避免污染回收站。
- **验收标准**：回收站单测全绿；`-d --recycle 非空` 拒绝；通知父目录用 `SHCNE_UPDATEDIR`（T1.9 已改）；门控测试在手动开启时通过。
- **进度记录**：2026-12-15 完成。`place()` 改为 `Result<PathBuf, String>` 并外层最多 8 次重试（`create_new` 遇 `AlreadyExists` 换名重试；“回收站里 $I 名字连续撞名”与“改名到回收站失败（文件可能正被占用）: {error}”区分）；`recycle()` 用 `?` 透传。`PROBE_RECORDS` 8→64；README 同步（NTFS 限定加“ReFS/Dev Drive 尚未验证”，抽查 64 条，顶层链接/云占位符检查、子树按整体改名的已知取舍，测试说明补 `RRM_TEST_RECYCLE`）。
  - 新增 `recycle.rs` 单测：`encode_layout_matches_version2_record`、`extension_matches_windows_rules`、`free_names_are_unique_paired_and_keep_the_extension`（100 次唯一/同 tag/扩展名保留/已生成名避让）、`layout_ok_checks_the_record_version`（v2/v1/不足 8 字节）；新增 `tests/rm_recycle.rs` 门控真实回收站测试（默认跳过，本机未开启 `RRM_TEST_RECYCLE` 以免污染用户回收站；用例已编译通过）。ReFS 与目录内云占位符无本机卷可实测：保持 NTFS 门控，README 记录已知取舍。
  - `cargo test --bin rrm --test rm_recycle` 51 + 1 全过，clippy 干净。

### T3.10 测试补齐 + CI + 基准冒烟（E-3..E-8） `[x]`

- **优先级/预计/依赖**：P1 / 1d / 各对应任务 ｜ **对应报告**：§2.4
- **清单**：
  1. 修 `tests/rm_paths.rs:104-115` 尾点断言：
     ```rust
     assert!(std::fs::symlink_metadata(format!(r"\\?\{}\trailing.", sb.root.display())).is_err());
     assert!(std::fs::symlink_metadata(format!(r"\\?\{}\trailing ", sb.root.display())).is_err());
     ```
  2. `tests/rm_guards.rs`：新增 T1.1 的 7 种写法；`preserve_root_refuses_a_volume_root` 保留门控，另加 `is_volume_root` 单测与 GLOBALROOT 无害拒绝测试（T1.3）。
  3. `tests/rm_diff_gitbash.rs`：加只读目录 `-r`/`-d`、空文件 `-i`、`-rv build/` stdout 比对（归一化分隔符/引号后比较）、`-I` 边界；扩展 `category()`。
  4. `tests/rm_engine.rs`：T2.4 共享删除句柄用例；T2.7 多兄弟目录用例。
  5. `tests/rm_interactive.rs`：空文件措辞、`-I` 含不可映射操作数、取消（若可稳定实现）。
  6. CI（`.github/workflows/ci.yml`）：
     ```yaml
     name: ci
     on: [push, pull_request]
     jobs:
       test:
         runs-on: windows-latest
         steps:
           - uses: actions/checkout@v4
           - uses: dtolnay/rust-toolchain@stable
             with: { components: clippy, rustfmt }
           - run: cargo fmt --check
           - run: cargo clippy --all-targets -- -D warnings
           - run: cargo test
           - run: cargo test --release
     ```
     （如仓库不在 GitHub，则提供等价的本地 `scripts/check.ps1`：fmt/clippy/test/bench --quick。）
  7. `--version` 输出可加 `option_env!("GIT_HASH")`（`build.rs` 写入）——可选。
- **验收标准**：用例数 ≥120；CI/脚本全绿；`bench.py --quick` 结果归档到 `bench-results/`。
- **进度记录**：2026-12-15 完成。
  - `rm_paths.rs::names_windows_normally_mangles_are_removed` 增加 `\\?\...\trailing.` 与 `trailing ` 的 `symlink_metadata` 断言；`rm_diff_gitbash.rs` 的 `compare` 统一比较归一化 stdout（去各自沙盒根、`\`→`/`、行排序），新增 `verbose_relative_tree_has_the_same_stdout`（`-rv build/`）、`interactive_once_three_files_does_not_ask`、`interactive_once_recursive_asks`，`category()` 已识别 `regular empty file` 等；`rm_guards.rs` 保留卷根门控/7 种 `.` 写法/GLOBALROOT 用例并新增 `preserve_root_all_*`；`rm_engine.rs` 含共享删除句柄与兄弟目录用例；`rm_interactive.rs` 含空文件/只读写保护措辞与 `-I` 不可映射计数。
  - 新增 `.github/workflows/ci.yml`（checkout + stable toolchain clippy/rustfmt：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo test --release`）。可选 `GIT_HASH` 版本注入未做。
  - 本地全量执行：`cargo fmt --check` 通过（全仓 `cargo fmt`）；`cargo clippy --all-targets -- -D warnings` 干净；`cargo test` 152 用例全过（51 unit + 27+23+8+12+11+6+13 集成 + 1 门控回收站跳过返回）；`cargo test --release` 152 全过；`scripts/probe.py --check` 全部 OK（含 `--force=yes`、`-i` 空文件、`-rv build/`、导入表白名单）。
  - 基准冒烟归档：`bench-results/20261215-140354.json`（`--quick` 2 次中位，vs `132903` 本轮机器整体偏慢：`many -rf` 3616 ms +17.7%、`-j 8` +5.6%、`ro-all` 1959 ms +12.5%、`-rv` +41.7%；所有测试同轮均未退化，属环境负载漂移，已如实归档）。
  - 2026-12-16 追加排查：`median_ms` 只计 `subprocess.run` 墙钟，不含 Python 造语料，脚本慢的是串行 `make_tree`（4,000 文件约 15–25 s；quick 2 次共造 ~56k 文件）；改 `ThreadPoolExecutor`（`--workers`，默认 `min(8, cpu)`）后实测 17.5 s→6.3 s（2.8×），`--quick --trials 1` 全脚本 80.9 s（含 8 次 rrm ~37 s），单次冒烟归档 `bench-results/20261215-160618.json`（本机 LoadPercentage 72% 期间取数，绝对毫秒仅作冒烟）。脚本之外直接计时得到 default 3.26–3.75 s / -j1 7.3–8.5 s、rrm CPU 4.3–4.75 s / 4.9–5.6 s，与脚本读数一致，证明偏高来自主机 CPU 竞争而非脚本计时误差。见决策 D-8。

---

## 8. 风险登记与决策记录

### 8.1 风险登记

| 编号 | 风险 | 影响 | 缓解 |
|---|---|---|---|
| RK-1 | 单句柄引擎（T2.7）改动面大，可能引入句柄泄漏/死锁 | 高 | 先落地 T2.2/T2.4/T2.5 降低复杂度；保留旧路径直到迁移完成；新增多兄弟目录/深树测试；`bench.py` 回归 |
| RK-2 | `FileDispositionInformationEx` 在 FAT/exFAT/老系统不支持 | 中 | 明确回退 class 13；`STATUS_*` 白名单；测试只覆盖 NTFS |
| RK-3 | POSIX 语义改变"打开文件仍可见"的可观测行为 | 低 | 与 rm 语义一致；README 说明；如需要可加开关 |
| RK-4 | `crt-static` 增大体积/影响测试 | 低 | 对比体积与 `cargo test`；不行则回退为保持动态 CRT 并只修 README 声明 |
| RK-5 | 回收站 ReFS 行为未验证 | 中 | 先保持 NTFS；实测后再放开；测试门控 |
| RK-6 | `ea_size` 作为 reparse tag 的假设 | 低 | 用 junction 测试验证；`is_name_surrogate()` 复核兜底 |
| RK-7 | 基准受 Defender/机器负载影响 | 中 | 同机同会话交替测；3 次中位；记录环境（RTP 开关） |
| RK-8 | 本机 rustc 缺失导致无法编译 | 高 | T0.1 优先；期间只能做只读探针，不能验收代码任务 |

### 8.2 决策记录

| 编号 | 日期 | 决策 | 理由 |
|---|---|---|---|
| D-1 | 2026-12-15 | `-j` 上限统一为 32（CLI 从 1–64 收紧到 1–32） | 引擎本就 clamp 32；超过 32 线程无收益且增加启动成本 |
| D-2 | 2026-12-15 | `FileDispositionInformationEx` 默认带 `POSIX_SEMANTICS` | 消除 delete-pending 导致的 145 失败；与 POSIX rm / Rust std 一致 |
| D-3 | 2026-12-15 | `--nice` 默认关闭，仅显式开启 | 用户在前台等待完成，默认后台 I/O 优先级会拖慢 |
| D-4 | 2026-12-15 | 脚本 `-r`（stdin 非 TTY）走并行路径，树内 `NotFound` 一律忽略 | 与 GNU 递归删除习惯一致，且无交互风险 |
| D-5 | 2026-12-15 | WSL 裸 POSIX 路径：Git Bash（`MSYSTEM`）下报错提示，不再自动探测 | 避免误删 WSL 内同名路径；cmd/PowerShell 下保留自动映射 |
| D-6 | 2026-12-15 | 优先做 P-1 之外的 T2.2/T2.4/T2.5，再合并做 T2.7 | 降低大改风险，每步可独立验收 |
| D-7 | 2026-12-15 | `--rec` 作为 `--recursive` 的兼容别名；`--re` 仍报歧义 | 扩展选项 `--recycle` 与 `--recursive` 共享 `rec` 前缀，纯前缀规则无法满足计划里 `--rec` 可用的验收 |
| D-8 | 2026-12-16 | `bench.py` 语料创建改线程池并行（默认 `min(8, cpu)`，`--workers` 可调） | 计时本来就只包 `subprocess.run`，但脚本总耗时的绝大部分是串行 Python 建 56k 文件；并行后单棵 4,000 文件树 17.5 s→6.3 s（2.8×），rrm 侧 `median_ms` 采集方式不变 |

---

## 9. 附录：可直接落盘的脚本

### A. `scripts/bench.py`（基准脚本，无第三方依赖）

```python
#!/usr/bin/env python3
"""rrm 基准脚本：重建语料 -> 计时 -> 中位数 -> JSON + Markdown。只清理 %TEMP%/rrm-bench-* 下自建目录。"""
import argparse, json, os, shutil, statistics, subprocess, sys, time, datetime

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RRM = os.path.join(ROOT, "target", "release", "rrm.exe")
WORK = os.path.join(os.environ.get("TEMP", os.environ.get("TMP", ".")), "rrm-bench-work")

def force_rm(path):
    if not os.path.exists(path):
        return
    for dp, dns, fns in os.walk(path, topdown=False):
        for fn in fns:
            p = os.path.join(dp, fn)
            try:
                os.chmod(p, 0o666); os.remove(p)
            except OSError:
                pass
        for dn in dns:
            p = os.path.join(dp, dn)
            try:
                os.chmod(p, 0o777); os.rmdir(p)
            except OSError:
                pass
    try:
        os.chmod(path, 0o777); os.rmdir(path)
    except OSError:
        pass

def make_tree(base, dirs, per, readonly=False):
    for d in range(dirs):
        dp = os.path.join(base, f"d{d:03d}")
        os.makedirs(dp, exist_ok=True)
        for f in range(per):
            fp = os.path.join(dp, f"f{f:05d}.txt")
            with open(fp, "wb") as fh:
                fh.write(b"x")
            if readonly:
                os.chmod(fp, 0o444)

def run_once(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
    t0 = time.perf_counter()
    r = subprocess.run(args, stdin=stdin, stdout=stdout, stderr=subprocess.PIPE)
    return time.perf_counter() - t0, r.returncode

def bench(name, setup, args_fn, trials):
    times = []
    for _ in range(trials):
        target = setup()
        dt, code = run_once(args_fn(target))
        if code != 0:
            print(f"  !! {name}: exit {code}", file=sys.stderr)
        times.append(dt)
        force_rm(target)
    med = statistics.median(times)
    return {"name": name, "median_ms": round(med * 1000, 1), "runs_ms": [round(t * 1000, 1) for t in times]}

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--quick", action="store_true", help="4,000 文件快速冒烟")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--baseline", help="对比的旧 JSON 文件")
    args = ap.parse_args()
    if not os.path.exists(RRM):
        sys.exit(f"missing {RRM}; run cargo build --release first")
    dirs, per = (20, 200) if args.quick else (100, 200)
    os.makedirs(WORK, exist_ok=True)
    results = []
    def setup_many():
        p = os.path.join(WORK, "many"); force_rm(p); os.makedirs(p); make_tree(p, dirs, per); return p
    def setup_flat():
        p = os.path.join(WORK, "flat"); force_rm(p); os.makedirs(p); make_tree(p, 1, dirs * per); return p
    def setup_ro():
        p = os.path.join(WORK, "ro"); force_rm(p); os.makedirs(p); make_tree(p, 20, 100, readonly=True); return p
    def setup_ro_norm():
        p = os.path.join(WORK, "ro_norm"); force_rm(p); os.makedirs(p); make_tree(p, 20, 100); return p
    cases = [
        ("many rrm -rf", setup_many, lambda t: [RRM, "-rf", t]),
        ("many rrm -rf -j 1", setup_many, lambda t: [RRM, "-rf", "-j", "1", t]),
        ("many rrm -r (stdin=null)", setup_many, lambda t: [RRM, "-r", t]),
        ("flat rrm -rf", setup_flat, lambda t: [RRM, "-rf", t]),
        ("ro-normal rrm -rf", setup_ro_norm, lambda t: [RRM, "-rf", t]),
        ("ro-all rrm -rf", setup_ro, lambda t: [RRM, "-rf", t]),
    ]
    for name, setup, fn in cases:
        r = bench(name, setup, fn, args.trials); results.append(r)
        print(f"{name:28s} {r['median_ms']:8.1f} ms  {r['runs_ms']}")
    out_dir = os.path.join(ROOT, "bench-results"); os.makedirs(out_dir, exist_ok=True)
    stamp = datetime.datetime.utcnow().strftime("%Y%m%d-%H%M%S")
    with open(os.path.join(out_dir, f"{stamp}.json"), "w", encoding="utf-8") as fh:
        json.dump({"quick": args.quick, "dirs": dirs, "per": per, "results": results}, fh, indent=2)
    if args.baseline:
        old = {r["name"]: r["median_ms"] for r in json.load(open(args.baseline, encoding="utf-8"))["results"]}
        for r in results:
            if r["name"] in old:
                d = (r["median_ms"] - old[r["name"]]) / old[r["name"]] * 100
                print(f"  vs baseline {r['name']:28s} {d:+6.1f}%")
    force_rm(WORK)

if __name__ == "__main__":
    main()
```

### B. `scripts/probe.py`（行为探针要点）

```python
# 只读/标记文件探针，全部在 %TEMP%/rrm-probe-* 下完成并清理；不执行任何真实删除。
# 1) GetFullPathNameW: nt._getfullpathname 对 ['...', '....', '. ', '.. ', 'C:', 'C:.', 'C:..'] 的解析
# 2) 护栏: 在空沙盒 cwd 下运行 [rrm, '-r', '--', op]（op 为上述怪写法），断言 exit=1 且 stderr 含 refusing；
#    用沙盒内 marker.txt 验证未被删除；对照 op='..' 也拒绝
# 3) 退出码: [rrm, '-f', ''] 与 [rrm, '-f', '/definitely/not/here'] -> 期望 0（修复后）；无 -f -> 1
# 4) 措辞: 空文件上 [rrm, '-i', f] 与 Git rm -i 对比 stderr
# 5) 分隔符: 临时 build/obj/x.o 上 [rrm, '-rv', 'build/'] 与 Git rm 对比 stdout
# 6) 选项: [rrm, '--force=yes'] 期望非 0（修复后）；[rrm, '--rec', 'x'] 期望被识别（修复后）
# 7) PE 导入表: 解析 target/release/rrm.exe，断言 DLL 白名单（修复后不含 SHELL32/ADVAPI32/VCRUNTIME140）
```

### C. 导入表检查片段（PE 解析，无依赖）

```python
import struct
def imports(path):
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3c)[0]
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    dd = opt + (112 if magic == 0x20b else 96)
    imp_rva = struct.unpack_from("<I", data, dd + 8)[0]
    secs = []
    so = opt + struct.unpack_from("<H", data, pe + 20)[0]
    for i in range(nsec):
        name, vsize, va, rsize, raw = struct.unpack_from("<8sIIII", data, so + i * 40)
        secs.append((va, vsize, raw, rsize))
    def off(rva):
        for va, vs, raw, rs in secs:
            if va <= rva < va + max(vs, rs):
                return raw + rva - va
        raise ValueError(hex(rva))
    def cstr(o):
        return data[o:data.index(b"\x00", o)].decode("ascii", "replace")
    o = off(imp_rva); out = {}
    while True:
        oft, ts, fc, name_rva, ft = struct.unpack_from("<IIIII", data, o)
        if not name_rva:
            break
        dll = cstr(off(name_rva)); funcs = []
        t = off(oft or ft)
        while True:
            val = struct.unpack_from("<Q", data, t)[0]
            if not val:
                break
            funcs.append("#%d" % (val & 0xffff) if val & (1 << 63) else cstr(off(val & 0x7fffffff) + 2))
            t += 8
        out[dll] = funcs
        o += 20
    return out
```

---

*计划完。推进时只需：看 §3 看板找下一个未阻塞的 `[ ]` 任务 → 打开对应任务卡 → 按"改法/验收/新增测试"执行 → 回写进度。*
