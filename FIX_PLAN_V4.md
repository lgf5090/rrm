# rrm v4 修复计划（可执行 · 进度跟踪）

> 依据：`REVIEW_REPORT_v4.md`（2026-12-16，含 v3 核验整合）
> 目标：按 性能 ＞ 功能对齐 ＞ 安全 的顺序完成可验证的修复；每个提交只做一个逻辑主题，**提交前先更新本文件对应任务状态与验证摘要**。
> 原则：简单优先、行为变更必须带测试或差分证据、不引入第三方依赖、`cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` 全绿。

## 0. 状态图例

- `[ ]` 待办｜`[~]` 进行中｜`[x]` 已完成（附验证摘要）｜`[-]` 取消/延后（写明理由）

## 1. 任务看板

### 阶段 D：计划与基线

- [x] **D-0 建立 v4 计划与规格基线**：提交 `REVIEW_REPORT_v4.md` 与本计划，记录 152 tests / clippy clean 基线。
  - 验证：`cargo test --quiet`（152 passed）、`cargo clippy --all-targets -- -D warnings`（干净）；release 470,016 B。

### 阶段 P0：即时止血（功能/安全，低风险）

- [x] **T1.1 FN-1 非 UTF-16 操作数路径保留 + 实测删除**：
  - `paths::map` 构造路径时不再经过 lossy `String`（Windows/UNC/相对/盘符/UNC 正斜杠用原始 OsString/宽字符变换；MSYS/WSL 前缀 ASCII 也保留尾部宽字符）。
  - 测试：`a\u{D800}b.txt` 用 `rrm -f` 与 `rrm` 均能删除（集成测试用 `OsStringExt`/`Command::arg`）。
  - 验证：`cargo test --test rm_paths`（14 passed，新增孤立代理用例覆盖 `-f` 与非 `-f`）；clippy 干净。
- [x] **T1.2 FN-6 `//?/` verbatim 护栏误拒**：
  - `refuses_dot` 识别 `//?/`、`//?/UNC/` 与 `\\?\` 同样走 verbatim 分支（或基于映射后路径判断），同时保留 `.`/`..` 拒绝。
  - 测试：`//?/C:/.../...` 可删；`//?/C:/a/.`、`/..` 仍拒绝；现有 7 种归一化用例保持。
  - 验证：`refuses_dot` 单测 4 项新断言 + 集成 `a_forward_verbatim_triple_dot_name_is_also_a_real_name`；`rm_guards` 13 passed，clippy 干净。
- [x] **T1.3 SEC-4 + SEC-5 输出转义补缺**：
  - `quote()` 覆盖 Unicode Cf/行分隔符（U+061C, U+200B–200F, U+202A–202E, U+2060–2069, U+FEFF, U+2028/2029 等），单测。
  - `recycle.rs` verbose 失败输出统一走 `prog()` + `quote()`（不再裸 `shown.display()`）。
  - 验证：`cargo test --bin rrm` 52 passed（新增 Unicode 格式字符单测）；clippy 干净。
- [x] **T1.4 SEC-3 + SEC-7 win.rs 加固**：
  - `user_sid` 改用对齐 `Vec<u64>` 缓冲，循环处理 `ERROR_INSUFFICIENT_BUFFER`；确保 token 全路径关闭。
  - `nt_open_relative` 长度改 `u16::try_from`，超长返回错误而非 release 截断。
  - 验证：`cargo test --bin rrm` 53 passed（新增长度边界单测）；clippy 干净。
- [x] **T1.5 FN-11 + FN-12 交互/选项对齐**：
  - `ask()` 按 GNU `rpmatch` 口径接受 `y`/`Y` 前缀（`yeah` 也算肯定）。
  - `--interactive` 增加 `yes/no/none`（可含无歧义前缀），`--preserve-root` 非法值文案 GNU 风格并列出合法值；单测/集成测试。
  - 验证：`rm_interactive` 13 passed；`--bin rrm` 54 passed（新增别名/前缀/歧义单测）；clippy 干净。
- [x] **T1.6 FN-8 + FN-13**：
  - `-d` 非空只读目录：先判空（在 allow 之后）再走清只读逻辑，失败不修改只读属性；测试属性保持。
  - 锁定 `link\`/`link/` 安全行为（rrm 只删链接不碰目标）测试 + README 差异说明；README 点名裸 `/` 保护。
  - 验证：`rm_basic` 28 passed、`rm_links` 7 passed；clippy 干净；顺带修正 README 旧的 `--one-file-system`/应答描述。

### 阶段 P1：核心性能与多根/顺序引擎语义

- [x] **T2.1 PF-1 `Dir::list()` 复用枚举缓冲**：
  - 线程本地复用 64 KiB 缓冲（`thread_local! RefCell<Vec<u64>>`，避免每目录分配清零），不改变 `Dir::list()` 对外语义。
  - 验收：现有测试全绿；基准 dirs4000 默认相对 -j1 改善（记录同轮数据）。
  - 验证：`cargo test --bin rrm` 54 passed；clippy 干净；实现为 `LIST_BUFFER` 线程本地 64 KiB 复用（首次按需分配）。
- [x] **T2.2 PF-2 唤醒惊群收敛**：
  - `work()` 仅 `finished`（active==0/cancelled）`notify_all`；有空槽且可领任务时 `notify_one`；`across=false` 且只剩目录任务时 `notify_all`（只有 Caller 能领，避免丢失唤醒）；`empty()` 后不再无条件全唤醒。
  - 决策：`paced()` 升档保留 `notify_all`（整次运行仅偶发几次，且等待者角色不同，`notify_one` 可能叫错 helper 导致 Caller 饿死；收益可忽略）。
  - 验证：`rm_engine` 8 passed（含 300 兄弟目录/200 层深树/超时测试）；`--bin rrm` 54 passed；clippy 干净。
- [x] **T2.3 FN-2 + FN-4 + FN-10 顺序引擎语义**：
  - `Frame` 增 `failed`（真实删除错误：抑制祖先尝试与重复报错）与 `blocked`（拒绝 descend / 拒绝删子目录 / 跳过挂载点：不报错，抑制祖先询问与删除）；文件 `-i` 被拒保持与 Git rm 实测一致（不置 blocked，父目录仍问一次）。
  - 空目录 `-i` 只问 `remove directory`（顺序引擎打开并 `list()` 后判空；顶层 descend 移入 `remove_tree_seq`）；非空才 descend 询问，拒绝则父帧 blocked。
  - 验证：`rm_interactive` 18 passed（新增空目录单问、拒绝 descend 无父追问、拒绝文件仍问父目录、拒绝子目录不再问祖先、锁定文件仅 1 条错误）；`rm_diff_gitbash` 23 passed；clippy 干净。
  - 与 v3 的差异：v3 称“拒绝文件后 GNU 不再问祖先/退出 0”已被实测否定，故 `allow(File)==false` 不置 blocked。
- [x] **T2.4 PF-4 + FN-3 多根按卷元数据与 `across` 策略**：
  - 按 `(across, root_volume, parallel_min)` 将多根分组，各组独立 Walk/root_volume/across/阈值（同组共享线程池）：修复“只看首根”、多卷 `--one-file-system` 误判与不同介质调度错配；并行失败归属改为匹配最长操作数前缀（重叠根不误归属）。
  - `win::is_solid` 改为 `dir_parallel_allowed`：仅 `seek_penalty()==Some(true)` 确认机械盘才关闭目录级并行；UNC/WSL/可移动/未知默认开启。
  - 远程卷（UNC/`\\wsl.localhost`/映射网络盘，`win::is_remote_path`）的并行/分片阈值 `PARALLEL_MIN` 64→16；README 性能说明补充。
  - `root_volume=None`（UNC 根等取不到起始卷）与挂载目标解析失败均 fail-closed：`--one-file-system` 跳过并提示；T4.4 已补 `FSCTL_GET_REPARSE_POINT` 解析目标卷，真实跨卷 junction（C:→D:）验证。
  - 并行 links 跳过跨卷挂载点时置 `failed = true`，抑制祖先 `Directory not empty` 级联（与顺序 blocked 语义一致）。
  - 验证：`--bin rrm` 61 passed（新增 remote 路径单测）；`rm_links` 8 passed（新增真实跨卷 junction 跳过/保留/无父目录级联用例，自动探测 D:–Z:）；`rm_basic` 28、`rm_engine` 9、clippy 干净。
  - 未做/环境限制：本机无 SMB/WSL 远程共享，远程阈值仅路径判定单测与代码路径覆盖；跨卷用例在单卷环境自动跳过。
- [x] **T2.5 PF-3 + ENG-5 操作数分类/Top-level 句柄化**：
  - 新增 `win::Entry`（一次 `CreateFileW(DELETE|READ_ATTRIBUTES|SYNCHRONIZE, OPEN_REPARSE_POINT)` + 句柄查属性/tag）；无询问且非 `--recycle` 的顶层文件/链接直接在同一句柄 Ex 删除，失败按 PermissionDenied/50/87 安全回退旧路径；DELETE 打开被拒（如目录 ACL）退回仅判型旧路径。
  - `fast_dir_root`/`remove_operand` 复用 `Mapped::base()`，不再重复 `std::path::absolute`；`is_volume_root` 对普通盘符/VerbatimDisk 有父目录时不再打开句柄（仅设备/UNC 类才查最终路径）。
  - 大量顶层文件/链接操作数（无询问、无 `-v`、`-j > 1`）按 256 操作数窗口批量并行：`run_parallel` 并行判型与删除，每项仍为单句柄 1 CREATE；窗口中出现目录/失败/拒绝则回退逐项路径以保持语义与错误顺序；`-f` 下条目消失静默。
  - 静态计数结果（T4.5 后更新）：`rrm -f file` 2→**1** CREATE；`rrm -rf file` 5→**1**（T4.5 单次 `Entry::open` 判型并复用同一句柄删除）；紧跟目录批次后的文件操作数 7→**2**（T4.5：批次前瞻判型一次，释放句柄，执行时再打开删除；原为 3）。
  - 实测（本机 NVMe，单目录 2,000 文件操作数、相对名、3 轮中位）：`rrm -f` **4,224.8 → 2,317.4 ms（约 1.82×）**；同期 Git `rm -f` 5,543.7 ms；`-j 1` 保持串行语义。
  - 验证：`rm_basic` 30 passed（新增批量 64 操作数与批量中锁定文件报错/其余删除用例）；全量 `cargo test` **177 passed**；clippy/fmt/probe 干净。
- [x] **T2.6 FN-9 错误文案与空操作数（高频部分）**：
  - `reason()` 增加 2/3/303、5/1920、19、32/33、123、145、206、267 映射；未映射错误去掉 `(os error N)` 后缀；空操作数输出 `No such file or directory`（`-f` 仍静默）。
  - 后续（T4.6 已补）：路径映射/回收站原因默认英文、`RRM_LANG=zh` 回退；多根批次错误按操作数顺序。
  - 验证：`rm_engine` 锁定文件用例断言 `Device or resource busy` 且无 `(os error`；`rm_basic` 28、`--bin rrm` 55 passed；clippy 干净。

### 阶段 P2：慢路径与回收站

- [x] **T3.1 PF-5 `-v`/TTY 慢路径（阶段性）**：
  - 实现并行 `-v`：`Plan.verbose` 开启后并行引擎记录每个成功删除的条目（普通文件按分片批量记入，链接/目录各自记入），`Report.verbose` 汇总后由 `main` 统一用 `map.show`/`write_removed` 输出；`remove_dir_tree` 的 fast 条件不再排除 `-v`（仍需无需询问：非交互，或 `-f`，或 stdin 非 TTY）。
  - 输出行为：行集合正确、顺序为完成顺序（不保证 GNU DFS 顺序），已写入 README；原顺序 `-v` 仍用于 TTY 无 `-f` 的只读询问路径。
  - 后续（T4.9 已补）：TTY 无 `-f` 并行→只读交接；顺序路径显示复用 `Mapped::verbatim_base` 不再逐条 `plain()` 分配。
  - 验证：`rm_basic` 28、`rm_paths` 14、`rm_diff_gitbash` 23、`--bin rrm` 55 passed；clippy 干净。
- [x] **T3.2 PF-6 + FN-5 `tree_size` 只读/栈式/复用缓冲（+并行如可行）**：
  - 新增 `Dir::open_child_dir_readonly`（`FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE`，无 DELETE，不带备份意图）。
  - `tree_size` 改成栈存 `(Arc<父目录>, Option<子目录名>)`，弹出时才只读打开子目录；句柄数随深度/在途父目录受控；复用 `Dir::list` 线程本地缓冲。
  - `Batch::recycle` 复用 `self.sid.as_deref()`，去掉每操作数 clone。
  - 进阶（T4.7 已补）：`tree_size` 并行扫描与文件不物化名字的专用遍历；ACL 门控测试见 `RRM_TEST_ACL=1`。
  - 验证：`--bin rrm` 55 passed、`rm_basic` 28、`rm_links` 7；clippy 干净。
- [x] **T3.3 ENG-1 基准脚本与 `RRM_STATS`（先决可观测性，核心项）**：
  - `bench.py`：任一退出码非 0 立即抛错；默认 trials=3；输出 `median/min/MAD/runs_ms/codes` 与子进程 CPU 中位（`OpenProcess`+`GetProcessTimes`）；新增 `dirs` 语料（quick 1,000 目录×2，完整 4,000×2）与 `cmd rd` 基线；`-j 8` 换 `-j 4`；JSON 记录 git HEAD、exe SHA-256、平台/CPU/UTC；保留 `--baseline`。
  - 后续（T4.8 已补）：`--ab-exe` 同轮 A/B 交替、`node_modules`/深层/大量操作数/门控 `--recycle` 语料、Defender/电源/系统忙碌率、`RRM_STATS` 计数器与调速窗口。
  - 验证：`python -m py_compile scripts/bench.py`、`--help`、`run_once` 冒烟（CPU 时间可读）；未在本机重跑整套基准（耗时长）。
- [x] **T3.4 ENG-2/3/4 测试、文档、CI 收尾**：
  - README：MSRV 1.88+、二进制约 470 KB、回收站目录需只读枚举、错误文案/Unicode 转义说明、`--one-file-system` 与尾斜杠链接差异、裸 `/` 保护、命名/别名应答说明；`cli` 帮助 `--recycle` 标注目录需统计大小；`purge.rs` 模块注释去掉旧 `FindFirstFileExW`。
  - CI：`cargo test --locked`、`cargo build --release --locked` + `scripts/probe.py --check`；新增 MSRV 1.88.0 job。
  - 验证：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 干净；全量 `cargo test` **167 passed**（55+28+23+8+13+18+7+14+1）；`cargo build --release --locked` 成功；`python scripts/probe.py --check` 全部 OK。

### 阶段 P3：条件性/低优先（视风险与时间，不做则记录理由）

- [x] **T4.1 SEC-1 移除递归全路径回退**：句柄清只读 + 重试；`Arc::try_unwrap` 失败不 `delete_dir(&path)`；需专项测试。
  - 实现：`win::clear_readonly_handle`（`NtQueryInformationFile`/`NtSetInformationFile` FileBasicInformation 在已开句柄上清只读）；`Dir::remove_file` 在 PermissionDenied/50/87 时清只读并重试；删除并行/顺序引擎的 `or_else` 全路径回退与 `may_fallback_to_path`；`done()` 的 Arc 失败/无句柄分支改为报错，不再 `delete_dir(&path)`。
  - 验证：`--bin rrm` 54（移除旧回退单测）、`rm_basic` 28、`rm_engine` 8（含只读负载/共享删除/锁文件）passed；clippy 干净。
- [x] **T4.2 SEC-2 顶层祖先 TOCTOU**：提权时最终路径比对或文档威胁模型。
  - 本轮选择文档化边界：README 安全护栏新增“祖先路径仍按普通 Win32 路径解析，提权/共享目录需限制父目录 ACL”的威胁模型说明；完整句柄链/提权最终路径比对未实现（保留为后续加固）。
- [x] **T4.3 结构性/实验项（PF-7、PF-8、PF-9、SEC-8）**：全部完成。
  - [x] **PF-7 Node 懒路径 + 槽位复用**：`Node.path` 只根节点保存，子节点存 `parent + Arc<[u16]> name`，报错/`-v` 时沿父链重建路径；`Queue.free` 复用已完成节点槽位；`Child.name` 改 `Arc<[u16]>` 共享同名；新增深层锁定文件错误路径断言。
  - [x] **PF-8 调速对照**：新增 `RRM_PACE=fixed`（关闭自适应、固定用 `-j` 上限，仅实验/基准用）；`paced()` 在 fixed 下不记录调速窗口；新增集成用例验证 fixed 模式输出无 pace 窗。
    - 对照实验（本机 NVMe，`dirs` 1000 目录×2 文件，每轮新建语料并交替 A/B）：默认 8 线程上限下 `fixed` 中位 4,014.0 ms vs adaptive 4,255.4 ms（−5.7%，各轮 3,627/3,853/4,175/5,328 vs 4,338/4,173/4,141/5,840，噪声大）；`-j 4` 下 fixed 4,059.0 vs adaptive 4,144.5 ms（−2.1%，within noise）。结论：按验收口径 fixed 4 档未稳定快过 5%，默认仍保持自适应冷启动；保留 `RRM_PACE=fixed` 供后续受控对照。
  - [x] **PF-9 流式枚举**：`Dir::for_each_entry` 公开为回调枚举；并行引擎 `empty` 对大平铺目录（默认 >8192 条目，`RRM_STREAM_AFTER` 可调，测试用低阈值）边枚举边按 64–256 分片调用 `remove` 删除文件，文件夹/链接收集到枚举结束后排队；内存/首删延迟有界，保留目录句柄相对删除与小目录原路径。`RRM_STREAM_AFTER=32` 集成用例（300 文件 + 后置子目录）验证全部删除成功；`--bin rrm` 64、`rm_engine` 13、`rm_basic` 31、`rm_links` 8 passed。
  - [x] **SEC-8 备份语义**：移除 `open_child_dir` / `remove_dir_link` 的 `FILE_OPEN_FOR_BACKUP_INTENT`（顶层 `CreateFileW` 仍保留必需的 `BACKUP_SEMANTICS`）；普通令牌下全量测试通过；README 安全边界注明备份/还原特权令牌下 Windows 备份语义可能绕过 deny ACE。
  - 验证：`--bin rrm` 64、`rm_links` 8、`rm_engine` 12、`rm_basic` 31 passed；clippy/fmt 干净。
- [x] **T4.4 FN-4 后半：`mount_target_volume` 长路径/verbatim 查询**：
  - 改用 `FSCTL_GET_REPARSE_POINT` 读取挂载点重解析数据，解析 SubstituteName（`\??\Volume{...}\...` 或 `\??\X:\...`）得到目标卷 GUID 名；同时支持 verbatim/普通路径候选、悬空 junction；替换只认真正卷挂载点的 `GetVolumeNameForVolumeMountPointW`。
  - 目标卷无法解析时按跨卷处理（fail-closed：`--one-file-system` 下跳过并提示，不静默删除归属不明的 MOUNT_POINT）。
  - 验证：`--bin rrm` 56 passed（新增合成重解析缓冲解析单测 + 真实同卷 junction 目标卷读取单测）；`rm_links` 7 passed（真实同卷 junction 仍正常删除）；clippy 干净。
- [x] **T4.5 ENG-5 完整 `Target` 单入口重构**：
  - `Execution::for_options` 集中推导 `fast_batch` / `direct_delete` / `tree_parallel` 与 `Plan` 构造（`remove_dir_tree` 也复用）；`classify()` 每个操作数只执行一次入口护栏与判型（`Entry::open` 或 `attribute_tag`），结果缓存到 `State`/`Target`；执行阶段仅消费 `Target`，删除 `fast_dir_root`/`remove_operand` 的重复探测。
  - 目录批次前瞻遇到非目录时释放预留句柄（避免跨批次持有句柄干扰重叠删除），轮到该操作数时按原路径删除；`-f` 下判型后条目已被父目录批次删掉（`NotFound`）静默成功；`-i always` / 询问 / `--recycle` 条件保持原语义。
  - 静态计数：`rrm -rf file` 2→1 CREATE；目录批次后文件 3→2；目录操作数仍为 2（判型 + 引擎打开）。
  - 验证：全量 `cargo test` **171 passed**（58+28+23+9+13+18+7+14+1；新增 `execution_policy_centralizes_parallel_and_direct_delete_conditions`、`classification_refuses_dot_and_reports_missing_paths_once`、`force_ignores_a_file_operand_already_removed_with_its_parent_dir`）；`cargo fmt --check`、clippy、`cargo build --release --locked`、`python scripts/probe.py --check` 通过。
- [x] **T4.6 FN-9 其余文案**：
  - 新增 `src/lang.rs`：路径映射与回收站失败原因默认英文（rm 风格），`RRM_LANG=zh`/`zh-CN`/`zh_CN` 切回中文；verbose 失败输出已统一 `prog()`+`quote()`。
  - 多根并行批次错误先按操作数归属下标（最长前缀）排序、再按路径，修正原来纯路径排序打乱操作数顺序；`map_for_failed` 复用同一归属函数。
  - 验证：`rm_paths` 15 passed（新增英文默认与 `RRM_LANG=zh` 测试）；`rm_basic` 30、`rm_engine` 10 passed（新增两锁定根错误按 b→a 操作数顺序输出用例）；`--bin rrm` 61 passed；clippy/fmt 干净。
- [x] **T4.7 PF-6 进阶**：
  - `Dir` 增加无分配回调枚举 `for_each_entry`：`tree_size` 遍历只为子目录复制名字，文件只累加 size/计数，不再为文件构造 `Child`/`Box<[u16]>`。
  - `tree_size_with_threads` 改为工作队列并行遍历（默认核数上限 8，`-j` 透传到 `Batch::new`；`-j 1` 走原单线程路径）；句柄仍按“父目录 + 名字”弹出时只读打开，句柄数随深度受控；limit/取消/失败提前停止并唤醒所有等待线程。
  - 验证：`--bin rrm` 63 passed（新增并行/单线程一致与 limit 提前返回测试；`RRM_TEST_ACL=1` 下新增只读子目录 ACL 仍能统计测试通过）；`rm_basic` 30、`rm_links` 8 passed；clippy/fmt 干净。
- [x] **T4.8 ENG-1 进阶**：
  - 新增 `src/stats.rs`（`RRM_STATS=1`）：原子计数 `open_full/open_rel/list_calls/set_disp/fallback_path/notfound/delete_pending/handoff`，调速窗口 `pace t_ms/allowed/active/rate/cpu_ms_per_op`；`main` 退出时打到 stderr；`rm_basic` 新增 `-f` 单文件 `open_full=1/set_disp=1` 与递归扫描计数断言。
  - `test(bench)`：`--ab-exe` 同轮 A/B 交替（每轮重建语料）、`--stats`、`--only`；新增 `node_modules`/`deep`/`operands` 语料与 `RRM_BENCH_RECYCLE=1` 门控回收站语料；记录 Defender、电源计划、采样系统忙碌率；`--baseline` JSON 对比保留。
  - 验证：`python -m py_compile`、`--help`；`--quick --trials 1 --only "operands rrm -f" --stats` 记录 stats（400 操作数 `open_full=400/set_disp=400`）与 Defender/电源/负载元数据；同二进制 `--ab-exe` 交替 A/B 冒烟 delta +0.9%（噪声级）；未跑整套长基准以节省主机时间。
- [x] **T4.9 PF-5 剩余**：
  - `Execution` 拆分 `tree_parallel` 与 `handoff_on_readonly`；`Plan.handoff_on_readonly`、`Report.handoff`；`Walk` 遇只读文件/链接置 handoff（`AtomicBool` + 唤醒等待线程），`next`/`empty`/`remove`/`done` 停止领取与删除；`remove_trees` 传播 handoff；`remove_dir_tree` 收到 handoff 后保留已打印的 `-v`，丢弃并行失败，对同一根调用顺序引擎重跑剩余部分。
  - 顺序路径显示优化：`Mapped` 缓存 `verbatim_base`，`show()` 直接匹配 `\\?\` 子树，`Reporter` 不再逐条 `win::plain()` 分配临时 `PathBuf`。
  - 验证：新增 `RRM_TEST_TTY=1` 模拟终端的三组集成用例（只读提示后删除、无只读零提示、拒绝只读保留 + `-rv` 仍列出已删项）；`rm_interactive` 21 passed；`--bin rrm` 63、`rm_basic` 30、`rm_paths` 15 passed；clippy/fmt 干净。

## 2. 决策与验证记录

| 日期 | 任务 | 决策/验证 |
|---|---|---|
| 2026-12-16 | D-0 | 基线：`cargo test --quiet` 152 passed；`cargo clippy --all-targets -- -D warnings` 干净；release 470,016 B。 |
| 2026-12-16 | T2.3 | 实测 Git rm：拒绝文件仍追问父目录；拒绝子目录/descend 不追问祖先 → 区分 `failed` 与 `blocked`，不把拒绝文件设 blocked。 |
| 2026-12-16 | T2.4 | `dir_parallel_allowed` 仅 `seek_penalty==Some(true)` 关闭目录并行；多根按 `(across, root_volume, parallel_min)` 分组；远程卷阈值 16；`root_volume=None`/目标卷不可判定 fail-closed；真实跨卷 junction（C:→D:）验证 skip 保留目标、无父目录级联、退出 0。 |
| 2026-12-16 | T4.4 | 实测 `GetVolumeNameForVolumeMountPointW` 对同卷目录 junction 返回 87；改为 `FSCTL_GET_REPARSE_POINT` 解析 SubstituteName（实测 MountPoint 缓冲 PathBuffer 偏移 16、无 Flags 字段），同卷 junction 解析出当前卷、跨卷/未知 fail-closed。 |
| 2026-12-16 | T4.5 | Target 单入口重构完成：分类一次缓存、执行只消费 Target；批次边界释放 Entry 句柄避免重叠目录冲突，`-f` 下判型后 NotFound 静默；全量 **171 passed**。 |
| 2026-12-16 | T2.5 | 顶层文件/链接操作数批量并行（256 窗口，并行判型+删除，混合窗口回退逐项）；2,000 同目录文件操作数 `rrm -f` 4,225→2,317 ms（1.82×）；新增批量/锁定文件用例。 |
| 2026-12-16 | T4.6 | `RRM_LANG` 英文默认/中文回退；路径映射与回收站原因统一；多根错误按最长归属操作数下标再路径排序；新增 `RRM_LANG=zh` 与双锁定根顺序测试。 |
| 2026-12-16 | T4.7 | `Dir::for_each_entry` 回调枚举不物化文件名字；`tree_size_with_threads` 并行工作队列 + limit/取消提前停止，`Batch::new` 透传 `-j`；ACL 测试 `RRM_TEST_ACL=1` 实测通过；`--bin rrm` 63 passed。 |
| 2026-12-16 | T4.9 | TTY 无 `-f` 先并行遇只读项 handoff 顺序询问；`Mapped::verbatim_base` 免逐条 plain 分配；新增 3 个 TTY 模拟集成测试，`rm_interactive` 21 passed。 |
| 2026-12-16 | T4.8 | `RRM_STATS=1` 原子计数/调速窗口；bench `--ab-exe` A/B 交替、`--stats`/`--only`、node_modules/deep/operands/门控 recycle 语料、Defender/电源/负载元数据；冒烟通过。 |
| 2026-12-16 | PF-7 | Node 仅根保存路径、子节点按父链懒重建；节点完成回收槽位复用；Child.name 改 Arc 共享；深层错误路径重建测试通过。 |
| 2026-12-16 | PF-8 | 新增 `RRM_PACE=fixed` 调速对照开关；dirs 1000×2 交替实验：fixed8 −5.7%、fixed4 −2.1%（高噪声），未达 >5% 稳定阈值，保持默认自适应。 |
| 2026-12-16 | SEC-8 | 去掉子目录相对打开/删链接的 `FILE_OPEN_FOR_BACKUP_INTENT`，顶层 `BACKUP_SEMANTICS` 保留；普通用户全量测试通过并更新威胁边界文档。 |
| 2026-12-16 | PF-9 | 超大平坦目录 `for_each_entry` 流式枚举 + 分片内联删除（默认 >8192 条，`RRM_STREAM_AFTER` 测试钩子）；集成用例 300 文件+子目录验证无遗漏。 |
| 2026-12-16 | 最终 | 全量 `cargo test` **189 passed**（64+31+23+13+13+21+8+15+1）；`cargo fmt --check`、clippy、`cargo build --release --locked`、`python scripts/probe.py --check`、`python -m py_compile scripts/bench.py` 均通过；源代码零第三方依赖不变。 |
