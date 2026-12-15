# rrm 0.1.0 代码审查与改进报告（v2 · 核对整合版）

> 审查日期：2026-12-15 ｜ 审查对象：`rrm` 0.1.0（commit `9e3d23d`，工作区干净）
> 范围：`src/` 6 个模块（3,087 行）、`tests/` 7 个套件 + 公共设施（1,388 行）、`Cargo.toml`、`README.md`、`target/release/rrm.exe`
> 优先级：**性能 ＞ 功能对齐 ＞ 安全**

**修订说明（v1 → v2）**

- v1 为本助手初版审查；v2 逐条核对第二份审查意见（下称"意见 B"），确认其全部发现成立，并把其中 v1 遗漏的项整合进本报告。
- v2 新增实测证据：Win32 路径归一化探针、`rrm -rf ...` / `. ` / `C:.` / `C:..` 标记文件演示、PE 导入表解析、`GetFinalPathNameByHandleW` 卷根探针、`-f` 映射失败 / 长选项 / 空文件询问措辞 / `-v` 分隔符的 Git rm 差分探针。
- 统一编号：性能 `P-1..P-12`、功能 `F-1..F-15`、回收站 `R-1..R-8`、安全 `S-1..S-8`、工程 `E-1..E-8`；与 v1 及意见 B 编号的对照见附录 E。
- 评分因两项高危安全问题确认而下调：综合 7.8 → **7.0**（详见 §0.3）。

---

## 0. 审查方法、实测与核对结论

### 0.1 方法与环境

1. 逐行通读全部源码与测试，核对 README 每一条声明。
2. 用仓库内 `target/release/rrm.exe`（构建于源码最后修改之后，与 commit 一致）在 `%TEMP%` 下做隔离基准与行为探针，所有临时目录与标记文件已清理。
3. 与 `C:\Program Files\Git\usr\bin\rm.exe` 做差分探针。
4. 只读系统探针：Python `nt._getfullpathname`（即 `GetFullPathNameW`）、ctypes 调 `GetFinalPathNameByHandleW`、Python 解析 PE 导入表。
5. 环境：i7-10875H / Windows 11 专业版 / Defender 实时保护关闭，与 README 基准同型号 CPU。
6. 说明：本机 Rust 工具链缺少 `rustc.exe` 组件（`~/.rustup/toolchains/.../bin` 只有 cargo/clippy/rustfmt），**无法重跑 `cargo test` / `cargo clippy`**；结论均来自源码审阅 + 预编译二进制实测 + 只读系统探针。

### 0.2 对第二份审查意见的真实性核对

| 意见 B 条目 | 核对方式 | 结论 | 备注 / 修正 |
|---|---|---|---|
| S-1 `.`/`..` 护栏被 `...`、`. `、`.. `、`C:`、`C:.`、`C:..` 绕过 | `GetFullPathNameW` 探针 + `rrm -d` / `rrm -rf` 标记文件实测（§5.A） | ✅ **成立（高）** | 精确化：`rrm -rf ...` 会**清空**当前目录，目录本身因被进程占用报 `os error 32`、退出 1；`C:..` 会删父目录内容并继续删兄弟目录。危害等同 `rm -rf .` |
| S-2 递归删除 junction 替换 TOCTOU，回退全路径删除放大 | 代码路径核对（`purge.rs:375,445-448,638`、`win.rs:395-411`） | ✅ **成立（高，共享/CI/管理员场景）** | 相对删除失败后 `.or_else(|_| …)` 对**任意错误**回退全路径删除，确实会跟随 junction |
| S-3 `--preserve-root` 被 `\\?\GLOBALROOT\Device\HarddiskVolumeN\` 绕过 | Rust 路径规则 + ctypes 实测：该路径 `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)` 返回 `"\"` | ✅ **成立（中）** | 修复方案（句柄最终路径 == `"\"`）实测可行，比前缀判断更稳 |
| P-1 每目录打开 3 次以上；深树路径解析 O(深度²) | 代码核对 `list`/`open_dir`/`delete_dir` + 每分片 `open_dir` | ✅ 成立 | — |
| P-2 传统删除语义（delete-pending 拖住父目录；只读多绕 4–5 次） | 代码核对 `win.rs:456-466`、`purge.rs:445-448`、无 145 重试 | ✅ 成立 | 与初版 P-2 合并 |
| P-3 默认后台 I/O 模式 | 代码核对 `purge.rs:267,273` | ✅ 成立 | — |
| P-4 每 16 文件分片重开父目录 | 代码核对 `purge.rs:25,428` | ✅ 成立 | — |
| P-5 逐文件全局锁；`empty()` 无条件 `notify_all` | 代码核对 `purge.rs:421,513-540` | ✅ 成立 | — |
| P-6 文件名两次 UTF-16 转码/分配 | 代码核对 `win.rs:361,424` | ✅ 成立 | — |
| P-7 `-r`（脚本）与 `-v` 被挤到顺序路径；`-v` 逐行系统调用；`Reporter::allow` 每项 `plain()` | 代码核对 + 基准实测 | ✅ 成立 | 实测 `-r` 慢 2.28× |
| P-8 多操作数串行、每操作数重新爬坡 | 代码核对 `main.rs:94`、`remove_tree` 内新建 `Pace` | ✅ 成立 | — |
| P-9 `--recycle` 的 `tree_size` 单线程全量、不可取消 | 代码核对 `recycle.rs:100`、`win.rs:503-522` | ✅ 成立 | — |
| P-10 静态导入 SHELL32、依赖 VCRUNTIME140、WSL 探测阻塞 | PE 导入表解析 + 代码核对 | ✅ **完全成立** | 导入表与意见 B 附录 B 逐项一致（共 121 个函数） |
| P-11 自适应窗口/`allowed`≠活跃线程/`base_cpu` 冷启动等 | 代码核对 `purge.rs:513-711` | ✅ 成立 | — |
| F-1 云文件/ProjFS 等非链接重解析点被当链接 | 代码核对 `win.rs:351-359`、`purge.rs:44-52`（`reserved0` 已读未用） | ✅ 成立 | 顶层操作数即使 `-r` 也不进入 |
| F-2 delete-pending 导致 `Directory not empty` 无重试 | 代码核对 `done()`、`remove_writable` | ✅ 成立 | 由 P-2 一并解决 |
| F-3 Ctrl+C 后剩余操作数仍删；`1\|130=131`；帮助漏 130 | 代码核对 `main.rs:94-96`、`cli.rs:39-42` | ✅ 成立 | — |
| F-4 `-f` 下空路径/映射失败仍报错退出 1 | 实测 `rrm -f ""`、`rrm -f /definitely/not/here` → 均退出 1 | ✅ 成立 | 错误文案重复操作数同时确认 |
| F-5 `--one-file-system` 跳过所有目录链接且无提示 | 代码核对 `purge.rs:436,617` + 现有测试 | ✅ 成立 | 另：README"连链接也不删"对**文件符号链接**不成立（仍会删） |
| F-6 `-d --recycle` 回收非空目录 | 代码核对 `main.rs:179-198`（`-d` 分支直接 `recycle_one`，无空检查） | ✅ 成立 | 未实际运行以免污染回收站 |
| F-7 询问措辞（空文件、只读目录） | 实测 `rrm -i empty.txt` vs Git rm | ✅ 成立 | rrm: `remove regular file`；GNU: `remove regular empty file` |
| F-8 长选项值被静默忽略、无前缀缩写 | 实测 `--force=yes`→0、`--preserve-root=all`→被接受、`--rec`→拒绝 | ✅ 成立 | — |
| F-9 输出分隔符混用、引号转义 | 实测 `rrm -rv build/` vs Git rm | ✅ 成立 | rrm: `build\obj\x.o`；GNU: `build/obj/x.o` |
| F-10 孤立代理无法从命令行删除 | 代码核对 `cli.rs:102` | ✅ 成立 | 树内遍历不受影响 |
| F-11 `--permanent` 幽灵选项、中英混杂 | 代码核对 `recycle.rs:111` | ✅ 成立 | "进度行 48 列残影"仅在计数极大（约 ≥10¹⁵）时出现，列为观察项 |
| F-12 `-I` 计数口径 | 实测（3 有效 + `/` → 不询问直接删） | ✅ 成立 | — |
| F-13 回收站批量通知对父目录发 `SHCNE_RMDIR` | 代码核对 `recycle.rs:133-143` | ✅ 成立 | — |
| F-14 回收站不支持 ReFS（Dev Drive） | 代码核对 `win.rs:548-568`（仅 NTFS） | ✅ 成立 | 放开前需实测 ReFS 上 `$I/$R` 行为 |
| F-15 `list()` `unwrap_or(0)` 静默跳过 | 代码核对 `win.rs:348` | ✅ 成立 | 理论性 |
| S-4 裸 POSIX 路径 → WSL 映射歧义 | 代码核对 `paths.rs:160-185` | ✅ 成立（中低） | — |
| S-5 终端转义注入 | 代码核对 `main.rs:313-319,330-336`（文件名原样进 `format!`/`println!`） | ✅ 成立（中） | GNU 用 quotearg 正是为此 |
| S-6 unsafe 细节 | 代码核对 | ✅ 成立 | `user_sid` 未对齐读 UB 与初版一致；结构布局核对无误 |
| S-7 回收站源路径 TOCTOU | 代码核对 `recycle.rs:92-118` | ✅ 成立（低） | — |

**结论**：意见 B 的 30 余项发现**全部核实成立，未发现虚构或夸大**；仅 S-1 的后果表述需精确为"清空当前目录（目录本身报共享冲突 32）"、F-11 的进度行残影属极端边界。意见 B 未覆盖而 v1 已覆盖的项（只读目录 `-r`/`-d` 失败、`Mapped::show` 每次 `absolute()`、监控线程 200 ms join、`--recycle` 布局抽查 8 条、`\\?\` 下 `\\.\` 畸形、`//server/share`、WSL 子项输出风格、argv[0]、LICENSE/MSRV、尾点断言空转等）继续保留在 v2 中。

### 0.3 总体结论与评分

这份代码的工程底子很好：零依赖手写 FFI 干净、`unsafe` 基本都有 SAFETY 注释、父目录句柄相对删除 / 计数式非递归删树 / 回收站等价性校验 / `. / ..` 护栏的意识都在，实测性能明显领先 `cmd rd`。问题集中在三类：**护栏按原文而非最终路径判断**、**遍历按完整路径（TOCTOU 与 O(深度²)）**、**热路径"最后一公里"与若干 GNU 对齐细节**。

| 维度 | 评分 | 一句话依据 |
|---|---|---|
| 性能 | **8.0 / 10** | 设计扎实，实测 `-rf` 为 `cmd rd` 的 1.9×；但单句柄引擎、POSIX 语义、后台 I/O 模式、脚本 `-r`、只读文件仍有大块可挖空间 |
| 功能对齐 | **6.5 / 10** | 主语义对齐且有 Git rm 差分测试；只读目录、云文件目录、`-d --recycle`、Ctrl+C、`-f` 映射失败、`--one-file-system`、措辞/输出格式有缺口 |
| 安全 | **6.0 / 10** | 链接不跟随、回收站校验等防线到位；但 `. / ..` 护栏可绕过（已演示）、递归 TOCTOU（CVE-2022-21658 同类）、GLOBALROOT 绕过、终端转义注入需优先处理 |
| 测试与工程 | **7.0 / 10** | 97 个测试覆盖主路径；回收站 0 测试、关键护栏默认跳过、无 CI/基准体系、MSRV 与许可证问题 |
| **综合** | **7.0 / 10** | 已具实用价值；Phase 1 止血（S-1/S-2/S-3/F-2/F-3/F-1 等）完成后可回到 8 分档 |

**最值得先做的 8 件事**

1. **S-1** 按 Win32 归一化规则重写 `. / ..` 护栏（`...`、`. `、`.. `、`C:`、`C:.`、`C:..`），补测试。
2. **S-2** 止血：只在特定错误下才回退全路径删除；根治并入单句柄引擎（P-1）。
3. **S-3** 卷根判断改用 `GetFinalPathNameByHandleW(VOLUME_NAME_NONE) == "\"`。
4. **F-1** 顺序路径目录删除与 `-d` 改用 `delete_dir()`（修只读目录）；**P-3** 让脚本里的 `rrm -r` 走并行快路径（实测 2.28×）。
5. **P-2** `FileDispositionInformationEx`（POSIX + IGNORE_READONLY）替代传统语义（只读负载实测 2.43×，并消除 delete-pending 的 145 失败）。
6. **F-2/F-3** Ctrl+C 全路径生效、退出码 130 优先、`-d --recycle` 空检查。
7. **F-4** 按 reparse tag 的 name-surrogate 位区分链接与云文件/ProjFS 目录（用已读未用的 `reserved0`）。
8. **P-1** 单句柄目录引擎（同时根治 S-2、F-4、深树 O(深度²)），先补基准体系再动手。

---

## 1. 性能审查（重点）

### 1.1 瓶颈模型：IRP 与过滤驱动栈

README 基准：2 万文件 / 1 目录，`rrm -rf` 11.6–13.2 s、CPU 18–20 s、实时保护关闭 → 约 1,600 文件/秒、每文件约 1 ms CPU。NVMe + NTFS 上单次删除的纯内核开销通常只有几十微秒，因此时间主要花在**内核与文件系统过滤驱动栈**（Defender 其他组件、索引器、云同步等 minifilter），不在用户态分配。优化方向应是：**减少每个对象"进内核、穿过滤栈"的次数**。

按代码路径估算的 IRP 数：

| 对象 | 当前路径 | 打开次数 | IRP 数（约） |
|---|---|---|---|
| 文件 | `NtOpenFile(DELETE)` → `NtSetInformationFile(13)` → `CloseHandle` | 1 | 4（CREATE, SET_INFO, CLEANUP, CLOSE） |
| 只读文件 | 上面失败 → `DeleteFileW` 失败 → `symlink_metadata` → `set_permissions` → `DeleteFileW` | 4–5 | 15+ |
| 目录 | `FindFirstFileExW(全路径)` + `open_dir(全路径)` + 每 16 文件再 `open_dir` + `RemoveDirectoryW(全路径)` | 3 + ⌈n/16⌉ | 10–12 + 3×⌈n/16⌉ |

`node_modules` 这类"目录多、每目录文件少"的树，目录本身的 IRP 占总量的 30% 以上；200 层深树每次打开都要从盘符逐段解析，总代价 O(深度²)。

### 1.2 实测基准

同一台机器、同一会话内测得；每组删除前重建等量文件；`cmd rd` 波动较大。

**A. 20 目录 × 200 文件 = 4,000 文件**

| 命令 | 墙钟中位数 | 相对 `-rf` | 备注 |
|---|---|---|---|
| `rrm -rf`（默认，上限 4） | **3.08 s** | 1.00× | 3.25 / 3.01 / 3.08 |
| `rrm -rf -j 1` | 6.05 s | 1.96× 慢 | 6.19 / 5.90 |
| `rrm -rf -j 8` | **2.99 s** | 0.97× | 本轮 2.99 / 3.18 / 2.97；另一轮 2.72 / 2.66 |
| `rrm -r`（无 `-f`，stdin=null） | **7.01 s** | **2.28× 慢** | 6.34 / 7.68 |
| `rrm -r -v`（stdout 重定向 null） | 6.98 s | 2.27× 慢 | 7.96 / 5.99 |
| `cmd rd /s /q` | 5.88 s | 1.91× 慢 | 5.77 / 6.00 |

**B. 1 目录 × 4,000 文件**：`rrm -rf` 2.64 s ｜ `-j 1` 7.04 s ｜ `cmd rd` 8.95 s（5.95 / 11.96，噪声大）。

**C. 线程上限扩展（20 目录 × 200 文件）**：默认 4 = 3.12 s ｜ `-j 2` = 4.36 s ｜ `-j 8` = 2.99 s ｜ `-j 16` = **2.86 s** ｜ `-j 32` = 2.96 s。

**D. 只读文件（20 目录 × 100 文件 = 2,000 文件，`rrm -rf`）**：普通 **1.46 s**（0.73 ms/文件）vs 全只读 **3.55 s**（1.77 ms/文件，**2.43×**）。

**E. 其它**：`rrm -f <300 操作数>` 724 ms ≈ 2.41 ms/文件；`rrm --version` 41.8 ms（同机 `where.exe` 269 ms，主要是环境进程创建开销）；README 的"2 万文件 11.6–13.2 s"折算 0.6 ms/文件，与本机 4,000 文件/1 目录 0.66 ms/文件一致，**README 数字可信**。

### 1.3 性能发现

#### P-1（最高收益，大改）单句柄目录生命周期引擎；同时根治 S-2、支撑 F-4、消除 O(深度²)

- **位置**：`src/win.rs:324-411`（`list`/`open_dir`/`Dir`）、`src/purge.rs:370-424`（`empty`）、`426-465`（`remove`）、`468-503`（`done`）、`556-646`（`remove_tree_seq`）
- **现状**：目录被打开 3 次以上（`FindFirstFileExW` 全路径列目录、`open_dir` 全路径、`RemoveDirectoryW` 全路径），大目录里每 16 个文件再 `open_dir` 一次；子目录全部用 `path.join(name)` 拼完整路径再打开，深树 O(深度²)。
- **方案**：每个目录只打开一次，枚举、删子项、删自己都用这个句柄：
  - 目录以 `DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE` 打开，`FILE_SHARE_READ|WRITE|DELETE`，`FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`；
  - 枚举用 `NtQueryDirectoryFile(FileFullDirectoryInformation=2)` + 64 KB 缓冲，循环到 `STATUS_NO_MORE_FILES (0x8000_0006)`；条目 `EaSize`（或 `FindData.reserved0`）在带 `ATTR_REPARSE` 时就是 reparse tag，正好用于 F-4；
  - 子目录用 `NtOpenFile(RootDirectory = 父句柄, name, FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT)` 相对打开，**绝不跟随重解析点**；打开后用 `GetFileInformationByHandleEx(FileAttributeTagInfo=9)` 复核不是 name-surrogate（防枚举后被换成 junction）；
  - 子项删完后对**同一个句柄**设置删除标记再关闭（P-2），不再 `RemoveDirectoryW(全路径)`；
  - `Node` 保存 `Arc<Dir>`；`Task::Files` 携带 `Arc<Dir>` 而非 `PathBuf`（顺带解决 P-4）；`PathBuf` 只在报错时拼。
- **边界**：同时打开的句柄数 ≈ 已列出未删完的目录数（DFS 下约 深度×线程数）；对 ACL 拒绝 `DELETE` 但允许列目录的目录，回退为"只开 LIST 权限、删自己时失败并上报"；FAT/exFAT 不支持某些标志时按 P-2 回退。
- **预期**：目录多的树 IRP 总数 −20~35%；深树路径解析 O(深度²)→O(深度)；单目录省 ⌈n/16⌉ 次额外打开（2 万文件约 1,250 次）。**需先用 §1.4 基准测基线。**

#### P-2（高）删除语义升级：`FileDispositionInformationEx`（POSIX 语义 + 忽略只读）

- **位置**：`src/win.rs:423-473`（`Dir::remove_file`）、`src/purge.rs:111-126`（`remove_writable`）、`445-448`、`638`
- **现状**：class 13 传统语义。两个代价：
  1. **删除挂起**：Defender/索引器/IDE 以 `FILE_SHARE_DELETE` 开着句柄时，名字留在目录里直到对方关闭；父目录 `RemoveDirectory` 得到 `ERROR_DIR_NOT_EMPTY (145)`，rrm **不重试**直接报错（F-10）。README 基准是关实时保护测的，所以没暴露。
  2. **只读文件多绕 4–5 次系统调用**（实测 2.43×）。
- **方案**：
  ```rust
  const FILE_DISPOSITION_INFORMATION_EX: u32 = 64;
  const FILE_DISPOSITION_DELETE: u32 = 0x1;
  const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x2;
  const FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE: u32 = 0x10;
  // 失败且为 STATUS_INVALID_PARAMETER(0xC000000D)/STATUS_NOT_SUPPORTED(0xC00000BB)/
  // STATUS_INVALID_INFO_CLASS(0xC0000003) 时退回 class 13 传统路径（并保留只读回退）
  ```
  - 不支持的卷（FAT/exFAT、老系统）回退传统语义；建议按卷缓存结论（或每次失败仅多 1 个 IRP）。
  - POSIX 语义让名字在句柄关闭时立即消失，`Directory not empty` 偶发失败随之消失；Rust std 的 `remove_dir_all` 同款做法。
  - **A/B 备选**：`NtOpenFile(..., FILE_DELETE_ON_CLOSE=0x1000)` 后直接关闭，每文件省 1 个 `SET_INFORMATION` IRP（4→3），但仍是传统语义；AV 开着时优先 POSIX，AV 关着纯吞吐可对比。
- **预期**：只读负载 2.43×（实测）；AV/索引器开启时稳定性与速度明显改善。

#### P-3（高）脚本里的 `rrm -r` 走单线程顺序路径；顺序路径自身也有多余开销

- **位置**：`src/main.rs:218-220`、`main.rs:288-290`（`Reporter::allow`）、`paths.rs:43-63,83-85`、`main.rs:330-336`
- **现状**：
  1. `fast = options.force && !verbose && interactive == Never`。但 stdin 非终端时 `allow()` 永不提问（`main.rs:306-322`），`descend()` 只在 `interactive == Always` 提问 —— **脚本/CI/管道里的 `rrm -r` 根本不需要交互**，却走顺序引擎，实测 7.01 s vs 3.08 s（**2.28×**）。
  2. 顺序路径 `Reporter::allow` 对每个条目先算 `win::plain(path)`（3 次分配），即使不问；`Mapped::show` 每次调 `base()` → `std::path::absolute` → **一次 `GetFullPathNameW`**；`println!` 每次一行 `WriteFile`/`WriteConsoleW`（Rust `Stdout` 是 `LineWriter`）。
- **方案**：
  ```rust
  let needs_prompt = options.interactive == Interactive::Always
      || (!options.force && stdin_is_terminal());
  let fast = !needs_prompt && !options.verbose;
  ```
  - `Reporter::allow` 先判断是否需要询问，只有要问时才 `win::plain(path)`；
  - `Mapped` 构造时缓存 `base`，`show()` 不再系统调用；
  - `Reporter` 用 `BufWriter<StdoutLock>`，结束 `flush()`；后续（可选）`-v` 也可进并行引擎（每线程本地缓冲，输出顺序说明于 README）。
  - 注意：并行引擎对树内 `NotFound` 静默忽略（`purge.rs:456`）而顺序引擎上报（`purge.rs:641`），扩展快路径前需统一口径（建议树内 `NotFound` 一律忽略，与 GNU 递归删除习惯一致，并在文档说明）。
- **预期**：脚本 `-r` 2.28×；`-v` 大树明显。

#### P-4（中）大目录每个分片重开父目录，分片偏小

- **位置**：`src/purge.rs:25`（`CHUNK=16`）、`391-405`、`428`
- **现状**：每 16 文件一片，每片 `win::open_dir(dir)` 全路径打开 + `PathBuf` 克隆 + 3 次全局锁；单目录 2 万文件 = 1,250 次额外打开。
- **方案**：父目录句柄做成 `Arc<Dir>` 放进 `Node`，分片共用（P-1 的一部分，可先单独落地）；`chunk = clamp(files / (most * 8), 16, 256)`。
- **预期**：大目录省 1/16 路径解析与队列操作，数个点。

#### P-5（中）锁热点与惊群

- **位置**：`src/purge.rs:513-540`（`paced`）、`421`（`empty` 无条件 `notify_all`）、`315-322`、`win.rs:589-593`
- **现状**：每删除一次抢全局 `Pace` 锁 + `Instant::now()`；`Progress::note_removal` 每文件 2 次 `fetch_add`；`empty()` 每列一个目录就 `notify_all()`（`work()` 特意避免的无效唤醒被它抵消，300 子目录 = 300×(most−1) 次）；`is_solid` 两次取锁。
- **方案**：线程本地累计、每 32 次合并到原子计数，跨窗口边界才 `try_lock` 评估；`Progress` 按分片批量提交；`empty()` 仅在 `allowed > active` 且有新任务时按需 `notify_one`；`is_solid` 合并为一次加锁。
- **预期**：数个点，线程越多越明显。

#### P-6（中）每个文件名两次 UTF-16 转码、两次堆分配

- **位置**：`src/win.rs:361`（`OsString::from_wide`）、`424`（`encode_wide().collect()`）
- **现状**：`FindFirstFileExW` 给的是 UTF-16 → 转 `OsString`（分配 #1）→ 删时转回 `Vec<u16>`（分配 #2）。
- **方案**：`Child.name` 存 `Box<[u16]>`（不含结尾 0）或整目录名字 arena；`Dir::remove_file(&[u16])` 直接填 `UNICODE_STRING`；只有报错/`-v`/拼路径时才转 `OsString`（每目录一次，不是每文件一次）。与 P-1 的 `NtQueryDirectoryFile` 缓冲天然契合。
- **预期**：单目录大文件夹省 2n 次分配/转码，数个点。

#### P-7（中）默认后台 I/O 模式与"要绝对快就用默认"矛盾

- **位置**：`src/purge.rs:267-280`、`win.rs:909-930`
- **现状**：调用线程与所有 helper 全程 `THREAD_MODE_BACKGROUND_BEGIN`（CPU 低优先级 + **I/O Very Low**）。用户在终端等着结束；磁盘上有编译/索引/同步时，rrm 的 I/O 被排后甚至节流。
- **方案**：默认不进后台模式；新增 `--nice`（`-j 1` 可自动开启）显式选择。用基准 + 并行编译负载量化。

#### P-8（中）监控线程 join 最多白等 200 ms；线程一次性全量 spawn

- **位置**：`src/purge.rs:228-243,282-288`（`sleep(200ms)` + `join`）、`267-280`（`for _ in 1..most`）
- **现状**：TTY 下短任务尾延迟最多 +200 ms；`-j 64` 在 64–500 文件的树上会先建 31–63 个线程再让它们睡 condvar。
- **方案**：`(Mutex<bool>, Condvar)` + `wait_timeout(200ms)`，收尾 `notify_all()`；线程按 `allowed` 懒创建（`-j` 上限统一后收益变小，可后置）。

#### P-9（中）多操作数完全串行，每个目录操作数重新爬坡

- **位置**：`src/main.rs:94-96`、`purge.rs:221-297`（每次 `remove_tree` 新建 `Pace`）
- **现状**：`rrm -rf */node_modules`、`xargs rrm -f` 场景：逐操作数串行，每个目录重新从 1 线程爬坡、重新起线程；实测 300 文件操作数 2.41 ms/文件（目录树单线程 1.51 ms/文件），且每操作数 `absolute()` 两次（`main.rs:371` + `win.rs:276`）。
- **方案**：目录操作数作为多个 `parent: None` 根节点放进同一个 `Walk`，共用线程池与 `Pace`；文件操作数按父目录分组、每组开一次句柄批量相对删除；`verbatim()` 对已绝对路径跳过 `absolute()`。交互/`-v` 保持顺序。

#### P-10（中）自适应调速细节

- **位置**：`src/purge.rs:27,513-540,664-711`、`cli.rs:85-87`
- **现状**：`WINDOW=128` 在 SSD 上约 80–200 ms，抖动大；`allowed` ≠ 实际活跃线程（HDD `across=false` 或分片取完时吞吐记到 `allowed` 头上）；`base_cpu` 只在 `allowed<=1` 取样且含冷启动；`settled` 后不再探索；从 1 线程起步爬坡约 4%；默认上限 4 可能保守（实测 `-j 8` 2.99 s、`-j 16` 2.86 s vs 默认 3.12 s）。
- **方案**：窗口改"≥128 次且 ≥250 ms"（时间检查每 32 次一次）；窗口内采样 `active` 均值按实际并发记账；丢弃首窗；每隔 N 窗允许试探 +1；默认上限评估 `available_parallelism().min(8)`；`-j 1` 行为不变。

#### P-11（中）启动与部署：静态导入 shell32、依赖 VCRUNTIME140、WSL 探测

- **位置**：`src/win.rs:117-240`（`#[link]` 块）、`paths.rs:170-182,227-245`
- **证据**（PE 导入表，§5.A）：`SHELL32.dll` 静态导入 1 个函数 `SHChangeNotify`；`VCRUNTIME140.dll` 8 个函数 + UCRT 24 个；`ntdll` 仅 5 个；无延迟加载表。
- **方案**：
  - `shell32`/`advapi32` 改为按需 `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32=0x800)` + `GetProcAddress`（`update_bin_icon` 已是此模式；`SHChangeNotify` 同改），只在回收站路径用到；用 `hyperfine "rrm --version"` 对比启动时间；
  - `.cargo/config.toml` 加 `rustflags = ["-C", "target-feature=+crt-static"]`（`[target.x86_64-pc-windows-msvc]`），消除 VCRUNTIME140 依赖；代价是体积增大，需实测；
  - WSL 探测：`wsl_bases()` 缓存结果；默认不探测裸 POSIX 路径（见 S-5）；探测前可先看 WSL 是否运行，避免拉起发行版或等 SMB 超时。

#### P-12（低）回收站 `tree_size` 单线程全量、不可取消

- **位置**：`src/win.rs:503-522`、`src/recycle.rs:100,190`
- **现状**：`tree_size` 单线程完整枚举（`list` 每项 `OsString` 分配；每子目录一次 `join`）填 `$I` 的 size 并检查 `MaxCapacity`；期间不检查取消；`layout_ok` 用 `fs::read` 读整个 `$I` 只取前 8 字节。
- **方案**：超限提前返回（`limit: Option<u64>`）；循环检查 `cancel_flag()`；`layout_ok` 改 `File::open` + `read_exact([u8;8])`；可选复用遍历框架并行枚举。README 措辞改为"不逐个打开文件，只做目录枚举"。

### 1.4 基准体系（建议补上，否则优化无法验收）

| 语料 | 构成 | 观察点 |
|---|---|---|
| A 平铺 | 1 目录 × 2 万 × 4 KB | 单目录竞争、分片调度 |
| B node_modules | 真实 `npm i`（3–5 万文件 / 5–8 千目录；pnpm 含大量 junction） | 目录开销（P-1 主战场） |
| C 深树 | 200 层 × 40 字符 | 路径解析 O(深度²) |
| D 只读混合 | 10% 只读 | P-2 IGNORE_READONLY |
| E 环境矩阵 | Defender 实时保护 开/关；Dev Drive（ReFS）；有/无并行编译负载 | P-2、P-7 |

工具：`hyperfine --prepare "robocopy template work /E /NFL /NDL /NJH /NJS" "rrm -rf work"`；同时记墙钟与 `GetProcessTimes` CPU；`wpr -start GeneralProfile -start FileIO` + WPA 看每文件 IRP 数；`fltmc instances` 看本机 minifilter。小规模冒烟基准（约 5,000 文件、阈值宽松）进 CI 防退化。

### 1.5 优化路线图

| 优先级 | 改动 | 预期收益 | 工作量 | 风险 |
|---|---|---|---|---|
| P0 | P-3 脚本 `-r` 走并行 + 顺序路径开销 | 2.28×（实测） | 0.5 天 | 低 |
| P0 | P-2 `FileDispositionInformationEx` | 2.43×（只读实测）+ 稳定性 | 0.5 天 | 低（有回退） |
| P0 | P-7 默认关闭后台模式 | 繁忙磁盘下避免退化 | 0.5 天 | 低（先基准） |
| P1 | P-8 监控线程 Condvar | 最多 −200 ms（TTY 短任务） | 0.5 小时 | 极低 |
| P1 | P-5 原子计数/批量/精确唤醒 | 数个点 | 1 小时 | 低 |
| P1 | P-4 每目录单句柄 + 自适应分片 | 数个点（大目录） | 2 小时 | 低 |
| P1 | P-11 动态加载 shell32 + crt-static | 启动与部署 | 0.5 天 | 低 |
| P1 | P-6 名字 `Box<[u16]>` | 数个点（大目录） | 2–3 小时 | 低 |
| P2 | P-10 调速窗口/初始档/默认上限 | 4–8% | 0.5 天 + 基准 | 中 |
| P2 | P-9 多根 Walk / 文件操作数分组 | 多操作数 1.5–3× | 1 天 | 中 |
| P2 | P-1 单句柄引擎（含 S-2 根治、F-4） | 目录多 −20~35% IRP；深树 O(深度) | 3–5 天 | 中高（需基准护航） |
| P3 | P-12 回收站枚举优化 | 大目录回收站场景 | 2 小时 | 低 |

---

## 2. 功能对齐审查

### 2.1 与 GNU rm / Git Bash 的差异（实测 + 代码）

| # | 场景 | rrm 0.1.0 | Git Bash `rm` | 判定 |
|---|---|---|---|---|
| F-1a | 含只读子目录的树，`rm -r d`（stdin 非终端） | 退出 1，`Permission denied`，目录保留 | 退出 0，全部删除 | **不对齐（实测）** |
| F-1b | 只读空目录，`rm -d ro` / `rm -d -f ro` | 退出 1，`Permission denied` | `rm -d` 退出 0，删除 | **不对齐（实测）** |
| F-2a | 非递归多操作数 / `--recycle` 时按 Ctrl+C | 事件被吞，循环不检查标志 → **无法中断** | 立即终止 | **不对齐** |
| F-2b | 一个操作数取消(130) + 另一个失败(1) | `130 \| 1 = 131` | 130 | 缺陷 |
| F-3 | `rrm -d --recycle 非空目录` | 整目录移入回收站 | `-d` 报 Directory not empty | **不对齐** |
| F-4 | OneDrive/ProjFS 等重解析点目录 | 当作链接，`-r` 不进入，非空则 145 失败；WOF 文件被问成"symbolic link" | 正常删除 | **不对齐** |
| F-5 | `rrm -f ""`、`rrm -f /definitely/not/here` | 退出 1 并报错 | 静默退出 0 | **不对齐（实测）** |
| F-6 | `rrm -I a b c /`（3 有效 + 1 不可映射） | 不询问，直接删 3 个 | 4 个操作数 → 询问 | **不对齐（实测）** |
| F-7 | `--one-file-system` 遇 junction | 全部跳过且**无提示**，父目录报 145；文件符号链接照删 | 只跳过跨设备目录并提示 `skipping 'x', since it's on a different device` | 不对齐 |
| F-8 | `-i` 空文件 / 只读目录措辞 | `remove regular file`；对带 R 属性的普通文件夹（自定义图标）也问 `write-protected directory` | `remove regular empty file`；MSYS 不把目录 R 当写保护 | 不对齐（实测空文件措辞） |
| F-9 | `-rv build/` 输出 | `removed 'build\obj\x.o'`（混用分隔符） | `removed 'build/obj/x.o'` | 不对齐（实测） |
| F-10 | 树内有被其他进程 `FILE_SHARE_DELETE` 打开的文件 | 传统语义 delete-pending → 父目录 145 失败，无重试 | POSIX 语义下成功 | 不对齐 |
| F-11 | 改名为 `rm.exe` 后错误前缀 | 仍 `rrm:`、`Try 'rrm --help'` | `rm:` | 不对齐 |
| F-12 | 含孤立代理的操作数 | `to_string_lossy` → U+FFFD，删不掉 | 按宽字符处理 | 不对齐 |
| F-13 | `--force=yes`、`--preserve-root=all`、`--rec` | 前两者静默接受（`=all` 语义被忽略），`--rec` 拒绝 | 带值选项报错；支持无歧义前缀；`=all` 有真实语义 | 不对齐（实测） |
| F-14 | `//server/share/x`、`\\.\C:\x` | 前者映射失败；后者 `verbatim()` 拼成 `\\?\UNC\.\C:\...` | 可用 | 缺陷 |
| F-15 | 文案/杂项：`--permanent` 幽灵选项、空操作数 `'': : 空路径`、映射失败重复操作数、WSL 子项输出 Windows 风格、`-v --recycle` 额外 stderr 行、`-j` 64 vs 32、进度行 48 列魔法数、`list()` `unwrap_or(0)` | 见 §2.2 | — | 低 |

### 2.2 功能发现（关键项说明）

- **F-1 只读目录（高，实测）**：顺序路径 `remove_tree_seq` 末尾直接 `fs::remove_dir(&frame.path)`（`purge.rs:592`），未走 `delete_dir()`（`purge.rs:98-100` 的 `remove_writable` 会清只读属性再试）；`-d` 分支 `main.rs:187` 同样直接 `fs::remove_dir`。`allow()` 在非终端下对只读目录不问就返回 true，于是必然失败；`-rf` 走并行引擎的 `done()` → `delete_dir()` 成功。**修复**：两处改用 `purge::delete_dir()`（链接删除保持 `remove_dir`，链接不应清属性）；配合 P-3 后脚本 `-r` 直接走并行路径。
- **F-2 Ctrl+C 与退出码（高）**：handler 对所有事件返回 1（`win.rs:964-971`），默认终止被抑制，但 `CANCEL` 只在 `purge.rs` 的 `cancelled()` 被读取；`main.rs:94-96` 操作数循环、单文件删除、`--recycle` 的 `Batch::recycle`/`tree_size` 都不检查；`ask()` 读 stdin 也不响应。帮助文本（`cli.rs:39-42`）漏了 130。**修复**：操作数循环与 `tree_size` 检查标志、取消优先返回 130（不要 `|=` 混码）、help 补 130。
- **F-3 `-d --recycle`（中）**：`main.rs:179-198` 的 `-d` 分支在 `batch` 存在时直接 `recycle_one`，没有空目录检查；`Batch::recycle` 也只算大小不查空。结果 `rrm -d --recycle 非空目录` 会把整棵非空目录移进回收站，违背 `-d`。**修复**：回收前 `fs::read_dir(&native)?.next().is_none()` 判空，非空报 `Directory not empty`。
- **F-4 重解析点判定（中）**：`list()`（`win.rs:351-359`）与 `ItemKind::of`（`purge.rs:44-52`）把所有 `ATTR_REPARSE` 当链接。`FindData.reserved0` 已读入却未使用——它就是 reparse tag。**修复**：`is_link = attrs & ATTR_REPARSE != 0 && reserved0 & 0x2000_0000 != 0`（name surrogate：MOUNT_POINT 0xA0000003、SYMLINK 0xA000000C 带该位；CLOUD 0x9…、PROJFS 0x9…、WOF 0x8… 不带）。顶层操作数用 `GetFileInformationByHandleEx(FileAttributeTagInfo=9)` 取 tag。`--recycle` 对云占位符保持保守拒绝，WOF 可放行。
- **F-5 `-f` 映射失败（中，实测）**：`run()` 映射失败一律 `status = 1`，不看 `-f`。GNU `rm -f` 忽略不存在。**修复**：`options.force` 时映射失败静默跳过；同时让 `paths::map` 只返回原因，消除 `cannot remove 'x': x: …` 重复（空操作数 `'': : 空路径`）。
- **F-6 `-I` 计数（中，实测）**：`main.rs:80` 用过滤后的 `mapped.len()`；GNU 用全部操作数。**修复**：用 `operands.len()`。
- **F-7 `--one-file-system`（中）**：并行 `purge.rs:436-440`、顺序 `615-619` 对 `Kind::DirLink` 一律 `continue`，不提示；而 `Kind::File`（含文件符号链接）不检查、照删——README 第 134 行"`--one-file-system` 时连链接也不删"对文件符号链接不成立。**修复**：用 tag 区分 MOUNT_POINT 并比较目标卷与起始卷（`GetVolumeNameForVolumeMountPointW` / 卷序列号），仅跨卷时跳过并按 GNU 文案提示；同卷 junction/symlink 照删链接本身；文件符号链接不受影响（同步修 README）。
- **F-8 询问措辞（中）**：`what` 未区分空文件（`metadata.len()==0` 需额外查询，可只在要询问时查）→ 用 `regular empty file`；`allow()` 对目录也看 `ATTR_READONLY` → 目录的 R 是"自定义文件夹"标志，不是写保护，建议只对非目录项判断；`-i` 进入只读目录的 descend 文案也可加 `write-protected`（可选）。
- **F-9 输出格式（中）**：`Mapped::show` 对 Windows flavor 固定 `\` 拼子项（`paths.rs:49-58`）；应从操作数原文推断分隔符（含 `/` 且不含 `\` 用 `/`）。引号/控制字符转义与 S-6 同修。
- **F-10 delete-pending（中）**：见 P-2；不支持 Ex 的文件系统保留 `ERROR_DIR_NOT_EMPTY` 有限退避重试（如 5 次，1 ms 起翻倍）。
- **F-11 ~ F-15（低）**：见 §2.1 表；均为小改动，细节见修复计划对应任务卡。

### 2.3 回收站（`--recycle`）专项

**做得好的地方**：固定 NTFS 卷校验；`$Recycle.Bin\<SID>` 属主属于本人/SYSTEM/Administrators；`hold_folder` 以 `OPEN_REPARSE_POINT` 打开 + `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)` 比对最终路径 + 不含 `FILE_SHARE_DELETE` 的共享模式按住目录；`layout_ok` 校验 `$I` 版本；`NoRecycleFiles`/`RecycleBinSize`/`NukeOnDelete`/`MaxCapacity`；顶层重解析点拒绝；`$I` 用 `create_new` 独占写完并校验长度后再 `MoveFileExW` 无替换改名，失败清理 `$I`；`encode` v2 布局、UTF-16 含结尾 NUL、长度按码元计均正确；`extension()` 对 `.gitignore`/`a.tar.gz`/无扩展名/`foo.` 与 Windows 一致。

| # | 问题 | 位置 | 级别 | 建议 |
|---|---|---|---|---|
| R-1 | 回收站相关代码**零测试** | `src/recycle.rs` 全文件 | 高 | 纯函数单测 `encode`/`extension`/`free_names`；集成测试 `RRM_TEST_RECYCLE=1` 门控或注入临时 bin 目录 |
| R-2 | 错误文案引用不存在的 `--permanent` | `recycle.rs:111` | 低 | 改为"去掉 `--recycle` 直接永久删除" |
| R-3 | `layout_ok` 只抽查 8 条 `$I`，README 写"都是版本 2"；`fs::read` 读整个文件 | `recycle.rs:27,190,198` | 低 | 只读 8 字节头，全量或 ≥64 条；文档一致 |
| R-4 | `free_names` 先 `exists()` 再 `create_new`，并发撞名不重试，报"可能被占用" | `recycle.rs:218-231,253-280` | 低 | `place()` 外层换名重试（如 8 次），区分撞名与占用 |
| R-5 | 超过 64 项对**父目录**发 `SHCNE_RMDIR` | `recycle.rs:133-143` | 中 | 改发 `SHCNE_UPDATEDIR (0x1000)` |
| R-6 | 仅检查顶层重解析点，目录内部云占位符不检查 | `recycle.rs:94-106` | 低 | 递归遇到 CLOUD tag 拒绝或提示；文档说明 |
| R-7 | `$I` 写入后未 `sync_all`；崩溃窗口留孤儿 `$I` | `recycle.rs:213-241` | 信息 | 与 Explorer 同序，写入 README 取舍；可选 `sync_data` |
| R-8 | 只支持 NTFS，ReFS/Dev Drive 被拒；提权时用管理员 SID 的回收站，非提权资源管理器看不到 | `win.rs:548-568` | 低/信息 | 实测 ReFS 上 `$I/$R` 行为后放开；README 加提权提示 |

### 2.4 测试与工程

| # | 问题 | 位置 | 级别 | 建议 |
|---|---|---|---|---|
| E-1 | `rust-version = "1.85"` 与 let-chains（`paths.rs:131-133,141-143,151-153`、`purge.rs:141-143`，Rust **1.88** 才在 edition 2024 稳定）矛盾 | `Cargo.toml:5` | 中 | 改 `1.88` 或改写掉 let-chains |
| E-2 | 声明 AGPL-3.0-only 却**没有 LICENSE 文件** | 仓库根 | 中 | 补 AGPL-3.0 全文 |
| E-3 | 回收站 0 测试（见 R-1） | — | 高 | 见 R-1 |
| E-4 | 关键护栏/选项无测试：`--no-preserve-root`、`-j`/`--threads` 边界、`-q`、Ctrl+C、非 UTF-8；`preserve_root_refuses_a_volume_root` 默认跳过 | `tests/rm_guards.rs:71-94` | 中 | `is_volume_root`/`refuses_dot` 纯函数单测；`GenerateConsoleCtrlEvent` 取消测试；GLOBALROOT 无害拒绝测试 |
| E-5 | 尾点测试断言空转：`sb.exists("trailing.")` 经 Win32 去点后恒查 `trailing`；`trailing ` 未验证 | `tests/rm_paths.rs:104-115` | 低 | 用 `\\?\` 路径 `symlink_metadata` 验证两个怪名文件 |
| E-6 | 无 CI、无基准脚本；README 性能数字不可复现 | 仓库根 | 低 | 见 §1.4 |
| E-7 | 差分测试只比退出码/剩余树/错误类别，不比 stdout；缺只读目录、空文件措辞、`-rv` 分隔符等场景 | `tests/rm_diff_gitbash.rs` | 低 | 增场景 + stdout 归一化比对 |
| E-8 | 其他：Miri 测不了 FFI → 纯函数用 proptest（`pace_of` 输出恒在 `[1, most]`、`encode` 长度、`map` 往返）；`clippy::pedantic` 挑规则；`--version` 带 commit hash；`panic=abort` 与 `cargo test --release` 说明 | — | 低 | 按需 |

---

## 3. 安全审查

### 3.1 已有的防线（保留）

- 递归从不跟随链接：`Kind::DirLink` 不进入、`FILE_FLAG_OPEN_REPARSE_POINT`、`Dir::remove_file` 带 `FILE_OPEN_REPARSE_POINT`；测试覆盖 junction/悬空 junction/`--one-file-system`。
- `. / ..` 按操作数原文判断（在绝对化之前）——**方向对，但规则不完整，见 S-1**。
- 卷根护栏对 `C:\`、`C:/`、`\\?\C:\`、`\\server\share` 生效（`parent().is_none()`），默认开启。
- `\\?\` 前缀统一处理长路径/尾点尾空格/`con`/`nul`。
- 回收站：属主校验 + 最终路径校验 + 持有目录句柄 + `create_new` + 无替换改名；FFI 结构布局核对无误。
- 零第三方依赖，无供应链面；Ctrl+C handler 只做原子写。

### 3.2 安全发现

| # | 级别 | 位置 | 问题 | 修复 |
|---|---|---|---|---|
| S-1 | **高** | `main.rs:376-380`（`operand_ends_with_dot`）、`main.rs:110` | **`.`/`..` 护栏绕过**：只拒绝原文最后一段**严格等于** `.`/`..`；Win32 归一化（`GetFullPathNameW`）会把 `...`、`....`、`. `、`.. ` 解析为当前目录，把 `C:`/`C:.` 解析为当前目录、`C:..` 解析为父目录。实测 `rrm -rf ...` 清空 cwd（目录本身报 os error 32）、`rrm -rf "C:.."` 删父目录内容 | 见 §5.D `refuses_dot()`：按归一化规则判断（剥末尾 `.`/空格；`:` 当分隔符；`X:` 拒绝、`X:\` 交 preserve-root；`\\?\` 只拒严格 `.`/`..`）；纵深防御：相对操作数绝对化后等于 cwd 或其祖先亦拒绝；更新单测（`"..."` 改为应拒绝）与集成测试 |
| S-2 | **高** | `purge.rs:375,445-448,592,638`、`win.rs:395-411` | **递归删除 junction 替换 TOCTOU**（CVE-2022-21658 同类）：按完整路径遍历（`FindFirstFileExW` 跟随中间段重解析点）；相对删除失败后**任意错误**都回退全路径删除，攻击者把子目录换成指向他处的 junction 后，rrm 会跟随并删除目标内文件；目录删除也是全路径 | 止血：仅 `PermissionDenied` / `ERROR_NOT_SUPPORTED(50)` / `ERROR_INVALID_PARAMETER(87)` 才回退；根治：P-1 单句柄相对打开 + `FILE_OPEN_REPARSE_POINT` + 打开后 tag 复核。多用户/CI/管理员清理共享目录场景风险最高，README 补说明 |
| S-3 | 中 | `main.rs:382-384` | `--preserve-root` 被 `\\?\GLOBALROOT\Device\HarddiskVolumeN\` 绕过（`parent()` 为 Some） | 打开操作数（`FILE_FLAG_BACKUP_SEMANTICS|OPEN_REPARSE_POINT`）取 `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)`，卷根返回 `"\"`（已实测：`C:\` 与 GLOBALROOT 卷路径均返回 `"\"`）；可选支持 `--preserve-root=all` 与默认保护 `%SystemRoot%` 等 |
| S-4 | 中低 | `win.rs:650-668` | `user_sid` 从 `Vec<u8>`（对齐 1）按 `*mut c_void` 读 `TOKEN_USER`，未对齐读 UB；两次 `GetTokenInformation` 未循环 | 改 `Vec<u64>` 承载；循环直到 `ERROR_INSUFFICIENT_BUFFER` 解决 |
| S-5 | 中 | `paths.rs:160-185,227-245` | 裸 POSIX 路径（`/home/u/x`、`/tmp/x`）在 WSL 发行版里存在就映射到 WSL：Git Bash（`MSYS_NO_PATHCONV=1` 或从 cmd/PowerShell 调用）下用户以为指 MSYS 路径，可能删错；`RRM_WSL_DISTRO` 未校验；`exists()` 探测可能拉起 WSL 或等 SMB 超时 | 默认不映射裸 POSIX 路径，需 `RRM_WSL_DISTRO` 或 `--wsl` 显式开启；检测 `MSYSTEM` 时按 Git 根解析或报错提示；校验发行版名；缓存发行版列表 |
| S-6 | 中 | `main.rs:313-319,330-336,338-344` | **终端转义注入**：文件名原样进入询问/`-v`/错误输出，恶意仓库文件名可含 `\r`、`\x1b[...` 伪造询问或改终端 | 输出前转义控制字符（<0x20、0x7F、C1），采用 GNU quotearg 风格 `$'\n'`；与 F-9 引号对齐一起做 |
| S-7 | 低 | `recycle.rs:92-118,253-280` | 回收站源路径检查属性→改名之间可被替换（最坏把别的对象移进回收站，可还原）；`$I` 名可预测 + `exists()` 预检竞态 | 可选用 `SetFileInformationByHandle(FileRenameInfo)` 对句柄改名；`place()` 撞名重试 |
| S-8 | 低 | `win.rs:888` 等 | `LoadLibraryW("shell32.dll")`（KnownDLL，无实际劫持风险）；`(units.len()*2) as u16` 理论溢出；发布未签名易被 EDR 误杀 | 统一 `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`；`debug_assert!`；对外分发做代码签名 |

### 3.3 加固顺序

1. S-1（护栏按最终解析结果判断）→ 2. S-2 止血 → 3. S-3（句柄最终路径判卷根）→ 4. S-5/S-6（WSL 默认不猜、输出转义）→ 5. S-4/S-7/S-8 → 6. P-1 落地后关闭 S-2。

---

## 4. 修复优先级与验收标准

（与 `FIX_PLAN.md` 的阶段/任务编号一一对应；每个任务的代码位置、改法与测试见该文档任务卡。）

### Phase 1 —— 止血（1–2 天，改动小、风险低）

| 项 | 改动 | 验收 |
|---|---|---|
| S-1 / T1.1 | 重写 `refuses_dot` + 纵深防御 + 单测/集成测试 | `...`、`....`、`. `、`.. `、`C:`、`C:.`、`C:..` 一律拒绝且不删任何东西；`\\?\…\...` 可作为真实名字删除；`C:\` 仍由 preserve-root 报原错误 |
| S-2 / T1.2 | 限定回退条件（仅 PermissionDenied/50/87） | 现有测试全过；`rrm -rf` 遇 NotFound/共享冲突不再走全路径删除 |
| S-3 / T1.3 | `GetFinalPathNameByHandleW == "\"` 判卷根 | `\\?\GLOBALROOT\Device\HarddiskVolumeN\` 被拒绝；`C:\`、`\\?\C:\`、UNC 根仍被拒绝；纯函数单测 |
| F-2 / T1.4 | 操作数循环与 `tree_size` 检查取消；130 优先；help 补 130 | 混合失败+取消返回 130；Ctrl+C 中断大列表；`--help` 含 130 |
| F-3 / T1.5 | `-d --recycle` 空检查 | 非空目录报 `Directory not empty`，不进回收站 |
| F-5 / T1.6 | `-f` 映射失败静默；`map` 只返回原因 | `rrm -f ""`、`rrm -f /definitely/not/here` 退出 0；无 `-f` 报错无重复路径 |
| F-1 / T1.7 | 顺序路径与 `-d` 改用 `delete_dir()` | 非终端 `rrm -r` 删只读目录成功；`rrm -d -f` 删只读空目录成功；Git rm 差分通过 |
| F-6 / T1.8 | `-I` 用 `operands.len()` | 3 有效 + 1 不可映射 → 询问；答 `n` 一个不删 |
| F-15 / T1.9 | `--permanent` 文案、`-j` 统一 32、`SHCNE_UPDATEDIR`、`list` `unwrap_or` | 对应单测/手工验证 |
| P-7 / T1.10 | 默认关闭后台模式，新增 `--nice` | 基准无退化；`--nice` 生效 |
| P-11 / T1.11 | shell32/advapi32 按需加载 + `crt-static` | 导入表不再含 SHELL32/VCRUNTIME140；`rrm --version` 启动时间对比 |
| E-1/E-2 / T1.12 | MSRV 1.88、补 LICENSE | 1.88 构建通过；仓库含 AGPL 全文 |

### Phase 2 —— 引擎升级（约 1 周，性能主战场）

| 项 | 改动 | 验收 |
|---|---|---|
| 基准 / T0.2 | `scripts/bench.py` 建立语料 A–D 与基线 | 一键复现 §1.2 数字；CI 冒烟基准 |
| P-3 / T2.1 | 快路径条件 + `base` 缓存 + `plain` 懒算 + `BufWriter` | `-r` 7.0 s → ≈3.1 s；`-v` 10k 文件明显变快 |
| P-4 / T2.2 | `Arc<Dir>` 共享 + 自适应 `CHUNK` | `open_dir` 次数 = 目录数；大目录基准不退化 |
| P-5 / T2.3 | `paced` 原子快路径、`Progress` 批量、精确唤醒 | 4,000 文件 `-rf` ≤ 3.08 s（同机） |
| P-2 / T2.4 | `FileDispositionInformationEx` + 回退 | 只读语料 3.55 s → ≈1.5 s；持有 `FILE_SHARE_DELETE` 句柄时 `-rf` 仍成功 |
| P-6 / T2.5 | `Child.name: Box<[u16]>` | 基准不退化；`Dir::remove_file(&[u16])` |
| P-8 / T2.6 | 监控线程 Condvar；懒 spawn | TTY 短任务尾延迟 < 50 ms |
| P-1 / T2.7 | 单句柄引擎 + `NtQueryDirectoryFile` + tag 复核 | node_modules 语料 IRP/墙钟下降；深树 O(深度)；全部测试通过 |
| P-9 / T2.8 | 多根 Walk / 文件操作数分组 | 300 操作数 724 ms → < 400 ms |
| P-10 / T2.9 | 时间窗口、active 采样、默认上限 8 | 3 轮回归不慢于现版本 |
| P-12 / T2.10 | `tree_size` 限值/取消/头部读 | 超限提前返回；取消响应 |

### Phase 3 —— 对齐细节、回收站与安全加固（按需）

| 项 | 改动 | 验收 |
|---|---|---|
| F-4 / T3.1 | reparse tag name-surrogate 判定；`--recycle` WOF 放行 | OneDrive/ProjFS 目录可 `-rf`；WOF 文件提示正确 |
| F-7 / T3.2 | `--one-file-system` 仅跨卷跳过 + 提示 | pnpm junction 树 `--one-file-system` 可删；README 修正 |
| F-8 / T3.3 | 询问措辞（empty file、目录 R 属性） | 与 Git rm 差分一致 |
| F-9 + S-6 / T3.4 | 分隔符推断 + quotearg 转义 | `-rv build/` 输出与 GNU 同形；控制字符被转义 |
| F-11/F-12 / T3.5 | argv[0] 前缀；`OsString` 操作数 | 改名 `rm.exe` 输出 `rm:`；孤立代理文件名可删 |
| F-13 / T3.6 | 长选项严格解析 + 前缀缩写 + `--preserve-root=all` | 差分用例通过 |
| F-14 / T3.7 | `//server/share` 支持；拒绝 `\\.\` | 单测 |
| S-5 / T3.8 | WSL 映射显式化 + env 校验 + 缓存 | Git Bash 下裸 `/tmp/x` 不再误删 WSL |
| R-1..R-8 / T3.9 | 回收站测试 + ReFS 实测 + 通知/重试/头部读 | `encode` 字节级断言；门控集成测试通过 |
| E-3..E-8 / T3.10 | 测试补齐、CI、基准 | 用例数 97 → 120+；CI 绿灯 |

---

## 5. 附录

### A. 核对实验记录（2026-12-15，本机）

**A1. `GetFullPathNameW`（`nt._getfullpathname`，cwd = `…\rrm-pathprobe-xxx\child`）**

```
'...'    -> …\child\          '....'   -> …\child\
'. '     -> …\child\          '.. '    -> …\child\
'..'     -> …                 'C:'     -> …\child
'C:.'    -> …\child           'C:..'   -> …
'x/.. '  -> …\child\x\        'a...'   -> …\child\a
```

**A2. `rrm -rf` 标记文件演示（临时目录，仅删自建标记文件）**

| 命令（cwd） | 结果 |
|---|---|
| `rrm -rf ...`（`child/marker.txt`） | `marker.txt` 被删；目录本身 `os error 32`，退出 1 |
| `rrm -rf ". "`（同上） | 同上 |
| `rrm -rf "C:."`（同上） | 同上 |
| `rrm -rf "C:.."`（cwd=`base/child`，`base/victim.txt`） | `victim.txt` 被删；随后尝试删除 `C:..\child` 报 32，退出 1 |
| `rrm -rf ..`（对照） | 正确拒绝，`marker.txt` 与父目录文件完好 |

`rrm -d ...` 等返回 `os error 32`（试图删除 cwd），进一步证明解析结果就是当前目录。

**A3. PE 导入表（`target/release/rrm.exe`，332,800 字节，共 121 个函数）**

```
KERNEL32.dll 74 | ntdll.dll 5 (NtOpenFile, NtSetInformationFile, RtlNtStatusToDosError, NtReadFile, NtWriteFile)
ADVAPI32.dll 5 (GetSecurityInfo, GetTokenInformation, RegGetValueW, ConvertSidToStringSidW, OpenProcessToken)
SHELL32.dll 1 (SHChangeNotify) | api-ms-win-core-synch-l1-2-0.dll 3 | bcryptprimitives.dll 1
VCRUNTIME140.dll 8 | api-ms-win-crt-* 24（runtime 18 + math 1 + stdio 2 + locale 1 + heap 2）
```

**A4. `GetFinalPathNameByHandleW(VOLUME_NAME_NONE)`（ctypes）**：`C:\` → `"\"`；`\\?\GLOBALROOT\Device\HarddiskVolume8\` → `"\"`（S-3 修复依据）。

**A5. Git rm 差分探针**

| 探针 | rrm | Git rm |
|---|---|---|
| `-r` 删含只读子目录的树（stdin 非终端） | code 1，保留 | code 0，删除 |
| `-d` 删只读空目录 | code 1，保留 | code 0，删除 |
| `-i` 空文件（答 `n`） | `remove regular file '…'` | `remove regular empty file '…'` |
| `-rv build/` | `removed 'build\obj\x.o'` | `removed 'build/obj/x.o'` |
| `-f ""` / `-f /definitely/not/here` | code 1 + 报错 | —（GNU 语义为 0） |
| `--force=yes` / `--preserve-root=all` / `--rec` | 接受 / 接受 / 拒绝 | 报错 / 有 `all` 语义 / 支持 |

### B. 基准方法

临时目录建语料（`dirs × files_per_dir`，可设只读比例）→ `subprocess.run([rrm, …], stdin=DEVNULL, stdout=DEVNULL, stderr=PIPE)` 计时 → 3 次中位数 → Python 清理。语料与工具矩阵见 §1.4。基准脚本随修复计划 T0.2 落入 `scripts/bench.py`。

### C. 逐文件问题索引

| 位置 | 编号 | 问题 | 级别 |
|---|---|---|---|
| `main.rs:80` | F-6 | `-I` 计数在过滤之后 | 中 |
| `main.rs:94-96` | F-2 | 操作数循环不查取消；`\|=130` 混码 | 高 |
| `main.rs:110,376-380` | S-1 | dot 护栏只认严格 `.`/`..` | 高 |
| `main.rs:121-138` | S-2 | 顶层属性检查后按路径遍历 | 高 |
| `main.rs:150,187` | F-1 | `-d`/链接分支目录删除不清只读属性 | 高 |
| `main.rs:179-198` | F-3 | `-d --recycle` 不查空 | 中 |
| `main.rs:218-220` | P-3 | 快路径绑定 `-f` | 高 |
| `main.rs:288-290` | P-3 | `Reporter::allow` 每项 `win::plain` | 中 |
| `main.rs:306-322` | F-8 | 空文件/目录 R 属性措辞与判断 | 中 |
| `main.rs:330-336` | P-3/S-6 | `println!` 逐行 + 未转义文件名 | 中 |
| `main.rs:51-59` | F-5 | `-f` 不忽略映射失败 | 中 |
| `main.rs:382-384` | S-3 | GLOBALROOT 绕过 preserve-root | 中 |
| `cli.rs:39-42` | F-2 | help 漏 130 | 低 |
| `cli.rs:102` | F-12 | `to_string_lossy` 损坏孤立代理 | 低 |
| `cli.rs:116-153` | F-13 | 长选项带值静默接受；无前缀缩写 | 低 |
| `cli.rs:198` vs `purge.rs:264` | F-15 | `-j` 1–64 vs clamp 32 | 低 |
| `paths.rs:43-63,83-85` | P-3 | `show()` 每次 `absolute()` | 中低 |
| `paths.rs:49-58` | F-9 | 分隔符固定 `\` | 中 |
| `paths.rs:109` | F-14 | `//server/share` 不支持 | 低 |
| `paths.rs:160-185,227-245` | S-5/P-11 | 裸 POSIX→WSL 歧义；env 未校验；探测阻塞/重复读注册表 | 中 |
| `purge.rs:25,391-405,428` | P-4 | 每 16 文件重开父目录 | 中 |
| `purge.rs:44-52` | F-4 | 重解析点一律当链接 | 中 |
| `purge.rs:111-126,445-448,638` | P-2/S-2 | 只读回退 5 次调用；任意错误回退全路径 | 高 |
| `purge.rs:228-243,282-288` | P-8 | 监控线程 200 ms join | 中 |
| `purge.rs:267-280` | P-7/P-8 | 默认后台 I/O；全量 spawn | 中 |
| `purge.rs:315-322,421` | P-5 | 唤醒抖动；`empty()` 无条件 `notify_all` | 中 |
| `purge.rs:436-440,615-619` | F-7 | `--one-file-system` 跳过所有目录链接且无提示 | 中 |
| `purge.rs:456` vs `641` | F-10 | 树内 NotFound 两条路径不一致 | 低 |
| `purge.rs:513-540` | P-5 | 每删一次抢全局锁 | 中 |
| `purge.rs:592` | F-1 | 顺序路径目录删除不清只读属性 | 高 |
| `purge.rs:664-711` | P-10 | 调速窗口/active/base_cpu | 中 |
| `win.rs:275-290` | F-14 | `\\.\` 拼成 `\\?\UNC\.\…` | 低 |
| `win.rs:324-375` | P-1/F-4/F-15 | 全路径枚举；tag 未用；`unwrap_or(0)` | 中 |
| `win.rs:351-359` | F-4 | 所有 reparse 目录当 DirLink | 中 |
| `win.rs:361,424` | P-6 | 文件名两次 UTF-16 分配 | 中 |
| `win.rs:423-473` | P-2 | 传统 disposition（class 13） | 高 |
| `win.rs:503-522` | P-12 | `tree_size` 单线程不可取消 | 低 |
| `win.rs:548-568` | R-8 | 只认 NTFS，排除 ReFS | 低 |
| `win.rs:650-668` | S-4 | `user_sid` 未对齐读 UB | 中低 |
| `win.rs:888` | S-8 | `LoadLibraryW` 非 SYSTEM32 限定 | 低 |
| `win.rs:117-240` | P-11 | 静态导入 shell32/advapi32 | 中 |
| `recycle.rs:27,176-210` | R-3 | 抽查 8 条 `$I`；整文件读 | 低 |
| `recycle.rs:94-106` | F-4/R-6 | 顶层 reparse 拒绝过宽；目录内云占位符未查 | 低 |
| `recycle.rs:111` | R-2 | `--permanent` 不存在 | 低 |
| `recycle.rs:133-143` | R-5 | 父目录发 `SHCNE_RMDIR` | 中 |
| `recycle.rs:218-231,253-280` | R-4/S-7 | 撞名不重试；`exists` 预检竞态 | 低 |
| `recycle.rs` 全文件 | R-1/E-3 | 回收站 0 测试 | 高 |
| `Cargo.toml:5` | E-1 | MSRV 1.85 与 let-chains 矛盾 | 中 |
| `Cargo.toml:7` | E-2 | 缺 LICENSE | 中 |
| `tests/rm_guards.rs:71-94` | E-4 | preserve-root 测试默认跳过 | 中 |
| `tests/rm_paths.rs:104-115` | E-5 | 尾点断言空转 | 低 |

### D. 关键修复参考片段

**D1. `. / ..` 护栏（S-1）**

```rust
/// 按 Win32 归一化规则判断操作数是否等价于 `.` 或 `..`。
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

**D2. 卷根判断（S-3）**

```rust
fn is_volume_root(path: &Path) -> bool {
    let abs = absolute(path);
    if abs.parent().is_none() {
        return true;
    }
    // 设备路径（\\?\GLOBALROOT\Device\HarddiskVolumeN 等）：卷根的最终路径就是 "\"
    win::final_path_no_volume(&abs).is_some_and(|p| p.as_os_str() == "\\")
}
```

**D3. 删除语义（P-2）**

```rust
const FILE_DISPOSITION_INFORMATION_EX: u32 = 64;
const FILE_DISPOSITION_DELETE: u32 = 0x0000_0001;
const FILE_DISPOSITION_POSIX_SEMANTICS: u32 = 0x0000_0002;
const FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE: u32 = 0x0000_0010;

#[repr(C)]
struct DispositionEx { flags: u32 }

// Dir::remove_file 内，NtOpenFile 成功之后：
let mut ex = DispositionEx {
    flags: FILE_DISPOSITION_DELETE
        | FILE_DISPOSITION_POSIX_SEMANTICS
        | FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE,
};
let marked = unsafe {
    NtSetInformationFile(handle, &mut status, (&mut ex as *mut DispositionEx).cast(), 4,
        FILE_DISPOSITION_INFORMATION_EX)
};
// 不支持（0xC0000003 / 0xC000000D / 0xC00000BB）→ 退回 class 13 单字节 + 现有只读回退
```

**D4. 快路径与取消（P-3 / F-2）**

```rust
// remove_dir_tree
let needs_prompt = options.interactive == Interactive::Always
    || (!options.force && stdin_is_terminal());
let fast = !needs_prompt && !options.verbose;

// run()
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

**D5. 重解析点判定（F-4）**

```rust
const IO_REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
// FindData.reserved0 在 REPARSE_POINT 时即 reparse tag
let is_link = attrs & ATTR_REPARSE != 0 && reserved0 & IO_REPARSE_TAG_NAME_SURROGATE != 0;
```

### E. 编号对照表

| v2（本报告） | v1 初版 | 意见 B |
|---|---|---|
| S-1 dot 绕过 | 未发现 | S-1 |
| S-2 TOCTOU | S-4（低） | S-2 |
| S-3 GLOBALROOT | S-1 | S-3 |
| S-4 user_sid 对齐 | S-2 | S-6 |
| S-5 WSL 歧义/env | S-3 | S-4 / P-10 |
| S-6 终端转义 | 未发现 | S-5 |
| S-7 回收站 TOCTOU | R-4/R-6 | S-7 |
| S-8 unsafe/签名 | — | S-6 / S-8 |
| P-1 单句柄引擎 | P-3/P-11 部分 | P-1 + S-2 根治 |
| P-2 删除语义 | P-2 | P-2 / F-2 |
| P-3 快路径+顺序开销 | P-1/P-9 | P-7 |
| P-4 分片重开 | P-3 | P-4 |
| P-5 锁/惊群 | P-4/P-11 | P-5 |
| P-6 文件名转码 | P-5 | P-6 |
| P-7 后台 I/O | P-7B | P-3 |
| P-8 监控 join/spawn | P-6/P-7A | — |
| P-9 多操作数 | P-10 | P-8 |
| P-10 调速细节 | P-8 | P-11 |
| P-11 启动/部署 | — | P-10 |
| P-12 tree_size | P-12 | P-9 |
| F-1 只读目录 | F-1 | — |
| F-2 Ctrl+C/130 | F-2/F-3 | F-3 |
| F-3 `-d --recycle` | — | F-6 |
| F-4 云文件/重解析 | F-14 | F-1 |
| F-5 `-f` 映射失败 | — | F-4 |
| F-6 `-I` 计数 | F-4 | F-12 |
| F-7 one-file-system | F-15 | F-5 |
| F-8 询问措辞 | — | F-7 |
| F-9 输出格式 | F-12/F-13 | F-9 |
| F-10 delete-pending | — | F-2 |
| F-11 argv0 | F-5 | — |
| F-12 非 UTF-8 | F-6 | F-10 |
| F-13 长选项 | — | F-8 |
| F-14 `//server`、`\\.\` | F-9/F-10 | — |
| F-15 文案杂项 | F-7/F-8/F-11/F-13 | F-11/F-15 |
| R-1..R-8 回收站 | R-1..R-10 | F-13/F-14/S-7 部分 |
| E-1..E-8 工程 | E-1..E-7 | §5 |

---

*报告完。所有实测均在 `%TEMP%` 下临时目录完成并已清理；未修改仓库内任何源码或配置。修复执行请配合 `FIX_PLAN.md`。*
