# rrm 0.1.0 全面审查与改进报告（v4 · 修复后实测复审 · 整合 v3 核验）

> 审查日期：2026-12-16｜对象：当前 HEAD `630e6e6`（`main`，工作区无已跟踪源码改动）｜审查范围：`src/` 6 个文件（4,820 行）、`tests/` 9 个文件（1,950 行）、`scripts/`、CI、`Cargo.toml`、README、`target/release/rrm.exe`（470,016 B）
> 前提：`REVIEW_REPORT.md`（v2）与 `FIX_PLAN.md` 的 35 张任务卡（T0.1–T3.10）已全部完成。本报告以这些修复为基线，**只列本轮新发现、上轮遗漏、修复后残留/回归**；优先级：**性能 ＞ 功能对齐 ＞ 安全**。
> 编号独立于 v2：性能 `PF-*`、功能 `FN-*`、安全 `SEC-*`、工程 `ENG-*`。每条均给出位置、证据、改法与验收标准。
> **v3 整合说明**：本版对 `REVIEW_REPORT_v3.md` 逐条做了代码核对与实测。**采纳**其经证实的发现（归档纵向分析、目录级并行策略、空目录双问、`yeah`/选项别名、尾斜杠链接差异、Unicode 格式字符、`debug_assert` 长度截断、基准方法等）；**修正/降级**其证据不足或不准确的断言（多根重叠"高危"、拒绝文件后"GNU 不再追问祖先"、`link/` 下 GNU 的退出细节、PERF-09 影响估计等）；v3 未测项一律不作为确认缺陷。逐条对照见附录 D。

---

## 0. 摘要

### 0.1 评分（v2 → 本轮）

| 维度 | v2 | 本轮 | 依据 |
|---|---:|---:|---|
| 性能 | 8.0 | **8.2** | 单句柄引擎、`FileDispositionInformationEx`、脚本 `-r` 并行、name `Box<[u16]>` 都已落地且在代码中生效；但**目录密集场景并行扩展性几乎消失**（本轮实测默认仅比 `-j 1` 快 6.7%），`-v`、TTY `rrm -r`、文件操作数、回收站目录统计仍是明显慢路径 |
| 功能对齐 | 6.5 | **7.8** | v2 的 F-1..F-15 绝大多数已修并有测试；仍存在**非 UTF-16 操作数无法删除且 `-f` 静默成功**、顺序引擎失败级联、多根跨卷语义错误、`//?/` 误拒、交互提示中 Ctrl+C 被吞掉等；本轮另实测确认空目录 `-i` 双问、`yeah` 应答差异、尾斜杠链接行为差异（多为低优先级） |
| 安全 | 6.0 | **7.6** | S-1/S-3/S-5/S-6（Cc 控制字符）等已修；但递归引擎仍保留全路径回退、顶层根路径仍有祖先级 TOCTOU、`user_sid` 未对齐读 UB 仍未修、回收站 verbose 失败输出绕过 `quote()`、Unicode 格式字符未转义 |
| 测试与工程 | 7.0 | **8.0** | 152 个测试全绿、clippy 干净、CI 已建；但缺非 UTF 实际删除、跨卷/多卷、顺序级联、真实目录回收站、性能回归测试；基准缺目录密集/深树/回收站语料和 CPU 指标，且随机负载漂移很大 |
| **综合** | **7.0** | **8.0** | 已明显从“高危护栏缺失”进入“主干正确、性能细节与少数语义洞待补”的阶段。v3 给性能 8.5 偏乐观：其未覆盖目录密集语料，本轮 `dirs4000` 实测显示用户态/调度仍有明显空间，故维持 8.2 |

### 0.2 最优先的 8 件事

1. **PF-1 / PF-2（目录密集性能）**：`Dir::list()` 每个目录都分配并清零 64 KiB 缓冲区、每个条目一次堆分配，任务完成后又 `notify_all` 全部 helper。本轮 8,000 文件语料里把 40 个目录换成 4,000 个目录后，`rrm -rf` 从 7.26 s 涨到 **19.17 s**，仅比 `cmd rd` 快 13%，比 `-j 1` 只快 6.7%。
2. **FN-1（P0，非 UTF-16 操作数静默假成功）**：`paths::map()` 最终仍用 `to_string_lossy()` 的结果构造 `PathBuf`；本轮实测文件名含孤立代理 `U+D800` 时，`rrm -f <file>` 退出 0 且文件仍在。F-12 只修了“保留 original”，没修实际删除路径。
3. **PF-3（文件操作数重复打开）**：`rrm -rf *.o` / `xargs rrm -f` 的每个文件操作数默认要 **5 次 CREATE**（紧跟目录批次时 7 次）；只读单文件还走旧 `DeleteFileW` + `set_permissions` 回退。`rrm -f` 也要 2 次 CREATE。
4. **FN-2（顺序引擎失败级联）**：`-v` / `-i` / 非 `-f` 终端场景下，一个子文件删不掉会让每个祖先目录各报一条 `Directory not empty`（本轮实测 1 个锁文件 → 4 条错误，退出 1），交互模式下还会多问/多尝试删除祖先目录。
5. **FN-3 / FN-4（多根与 `--one-file-system`）**：合并多根后 `root_volume` 与 `across` 只取第一个根；跨卷多根时同卷 junction 被误跳过、跨卷挂载点可能漏跳过，并行目录调度也按第一个根的介质判定。另：跳过跨卷挂载点后未标记父目录失败，会额外报父目录 `Directory not empty`；长路径的挂载目标查询失败时按“非跨卷”继续删链接。
6. **PF-5（`-v` 与 TTY `rrm -r`）**：`-rv` 仍走单线程顺序引擎，且每条输出都做 `win::plain()` + `Mapped::show()` + `quote()` 多重分配；归档基准中 `-rv` 5.8–8.7 s，约为 `-rf` 的 2 倍。终端里直接敲 `rrm -r`（没加 `-f`）也整棵走顺序引擎。
7. **PF-6 / FN-5（回收站目录统计）**：`tree_size()` 单线程全量枚举；统计每个目录时会把所有兄弟子目录一次性打开并把句柄压栈；子目录用带 `DELETE` 权的 `open_child_dir()` 打开。对 node_modules 类目录，`--recycle` 的耗时与子树规模**线性相关**，与 README “代价与子树规模基本无关”不符；ACL 只读子目录还会误报“列不出来”。
8. **SEC-1 / SEC-3 / SEC-4**：递归引擎 `may_fallback_to_path` 仍会回退全路径删除；`user_sid` 仍用 `Vec<u8>` 承载 `TOKEN_USER` 并做未对齐指针读（旧 S-4 从未落任务卡）；`recycle.rs` 的 verbose 失败输出绕过 `quote()`，且 `quote()` 不转义 U+202E 等 Unicode 格式字符。

### 0.3 上轮修复核验（通过项）

- `cargo test --quiet`：**152 passed, 0 failed**（51 单测 + 101 集成；`rm_recycle` 在未设 `RRM_TEST_RECYCLE` 时提前返回也算通过）。
- `cargo clippy --all-targets -- -D warnings`：干净；`cargo build --release` 产物 470,016 B。
- 代码抽查确认已生效：`.`/`..` 归一化护栏与纵深防御（`main.rs:626-681`）、GLOBALROOT 卷根判定（`main.rs:695-703`）、`FileDispositionInformationEx`（`win.rs:742-782`）、单句柄目录引擎与相对删除（`purge.rs:460-684`）、重解析点按 name-surrogate tag 判定（`win.rs:484-491`）、`-f` 映射失败静默（`main.rs:110-120`）、`-d --recycle` 判空（`main.rs:373-389`）、`argv[0]` 前缀、长选项严格解析、WSL 发行版校验、回收站 v2 布局单测与门控集成测试。旧报告中的主要问题**不应重复列为未修**。
- 额外保留的好设计（v3 核验同意）：裸 `/` 不映射（`paths.rs:187-195`，可阻断 `rm -rf "$EMPTY/"` 类空变量事故，建议 README 明确写出）；卷根按句柄最终路径判定；回收站 `create_new` + 失败回滚；两引擎链接只删链接。尾斜杠链接行为见 FN-13（rrm 更安全，需文档化+测试锁定）。

---

## 1. 本轮实测与证据

### 1.1 探针结果（均在 `%TEMP%` 自建目录完成并清理；未修改源码）

| 探针 | 操作 | 实测结果 |
|---|---|---|
| 非 UTF-16 操作数（`FN-1`） | 用 `OsString::from_wide` 创建文件名 `a\u{D800}b.txt`（孤立高代理），`std::fs::write` 成功；`rrm -f <完整 OsString 路径>` | `create: Ok(())` → `exists before: true` → **`rrm status Some(0) stderr=""`** → **`exists after: true`** |
| 正斜杠 verbatim 形式（`FN-6`） | 创建真实目录名为 `...`；分别用 `//?/C:/.../...` 与 `\\?\C:\...\...` 两种写法删除 | 前者退出 1，stderr 为 `refusing to remove '.' or '..' directory: skipping '//?/C:/.../...'`，目录仍在；后者退出 0，目录消失 |
| 只读非空目录 `-d`（`FN-8`） | 只读非空目录：`rrm -d -f dir` vs `Git rm -d -f dir` | rrm 退出 1 `Directory not empty`，**只读属性 1→0 被清掉**；Git rm 退出 1，只读属性保持 1 |
| 顺序引擎错误级联（`FN-2`） | `a/b/c/locked.txt` 被独占句柄锁住，分别运行 `rrm -rv a` 与 `Git rm -rv a` | 两者退出 1、stdout 均 2 行；Git rm stderr **1 行** `Device or resource busy`；rrm stderr **4 行**：`locked.txt`（本地化系统文案 + `(os error 32)`）+ `c` + `b` + `a`（后三行 `Directory not empty`） |
| 锁文件错误文案（`FN-9`） | 同上，观察锁文件那一行 | `...locked.txt': 另一个程序正在使用此文件，进程无法访问。 (os error 32)`；Git rm：`...locked.txt': Device or resource busy` |
| 空操作数（`FN-9`） | `rrm ''` vs `Git rm ''` | rrm：`cannot remove '': 空路径`，退出 1；Git rm：`cannot remove '': No such file or directory`，退出 1 |
| 空目录 `-ri`（`FN-10`） | 空目录分别运行 `rrm -ri dir` 与 `Git rm -ri dir`，输入 `y\ny\n` | rrm 问 **2 次**（`descend into directory` + `remove directory`）后删除，退出 0；Git rm 只问 **1 次**（`remove directory`）后删除，退出 0 |
| `-i` 拒绝语义（`FN-2`） | 非空目录 `dir/f.txt` 输入 `y n y`：rrm 与 Git rm 对比；另有 `a/sub/f` 中对 `sub` 回答 n 拒绝 descend | 拒绝文件：**两者都**继续问 `remove directory`，答 y 后均报 `Directory not empty`、退出 1（**v3 称 GNU 不再问/退出 0，被实测证伪**）；拒绝 descend：Git rm 直接停止、退出 0、不再问父目录；rrm 仍问父目录并报 `Directory not empty`、退出 1 |
| 应答 `yeah`（`FN-11`） | 单个文件 `-i`，stdin 输入 `yeah\n` | Git rm 视为肯定并删除（退出 0）；rrm 视为否定，文件保留（退出 0） |
| `--interactive` 别名与报错（`FN-12`） | Git rm `--interactive=yes/no/none`；rrm 同参数；`--preserve-root=bad` | Git rm 全部接受（退出 0）；rrm 报 `invalid argument 'yes' for '--interactive'`、退出 1；rrm 对 `--preserve-root=bad` 报 `invalid argument 'bad' for '--preserve-root'` |
| 尾斜杠 junction（`FN-13`） | 临时目录建 `target/keep.txt` 与 junction `link → target`，分别 `rrm -rf link\` 与 `Git rm -rf link\` | rrm：退出 0，`keep.txt` 保留，链接消失；Git rm：退出 0，**`keep.txt` 被删除**，junction 本身仍在（v3 称“之后 rmdir 失败”不准确） |
| 重复/重叠根（观察项） | `rrm -rf a a/b`、`rrm -rf a a`：小树 5 次 + 约 380 文件树 4 次 + 约 3,100 文件树（20 目录×150 文件）2 次 | 本轮 **11 次**均退出 0、无 stderr、无残留；v3 将其列为高危但自述“需实测确认”，本报告不采纳为已确认缺陷，仅保留理论竞态/去重建议 |

### 1.2 目录密集场景微基准（本轮新增，2 次中位；同机同会话）

环境：Windows 11 专业版，16 个逻辑处理器，release 二进制 470,016 B。主机当时有明显后台负载/Defender 未隔离，绝对毫秒偏大，**请主要看同一会话内的相对关系**（既有归档中同机 `many -rf` 也在 2.78–4.14 s 间漂移）。

| 语料（均 8,000 文件） | 目录数 | `rrm -rf`（默认） | `rrm -rf -j 1` | `cmd rd /s /q` | rrm / cmd | 默认相对 `-j 1` 加速 |
|---|---:|---:|---:|---:|---:|---:|
| 平铺 flat | 1 | 8,575.9 ms | 15,962.5 ms | 17,254.2 ms | 0.50× | 1.86× |
| 多目录 many40 | 40 | **7,261.8 ms** | 17,595.0 ms | 16,951.8 ms | 0.43× | **2.42×** |
| 目录密集 dirs4000（每目录 2 文件） | 4,000 | **19,171.8 ms** | 20,453.7 ms | 22,163.3 ms | **0.86×** | **1.07×** |

读法：

- 同样 8,000 文件，4,000 个目录比 40 个目录慢 **2.64×**；rrm 为多出的 3,960 个目录付出 ≈11.9 s（**≈3.0 ms/目录**），`cmd rd` 只多付 ≈5.2 s（≈1.3 ms/目录）。
- 多目录/平铺上默认相对 `-j 1` 有 1.9–2.4× 加速；目录密集时加速降到 **6.7%**，rrm 相对 `cmd rd` 的优势从 2 倍缩到 1.16×。这正是 PF-1/PF-2/PF-4 的直接信号：目录任务太碎、每次任务唤醒过多等待者、每目录 64 KiB 清零分配与路径/名字分配占比升高。
- 既有 `bench-results/` 也证明噪声很大：`many rrm -rf` 2,776.7 ms（`20261215-131301`）→ 4,140.1 ms（`20261215-160618`，**+49%**）；`-rv` 5,800.3 → 8,676.1 ms（**+49.6%**）。后续验收必须同会话交替、≥3 轮中位并记录机器负载（见 ENG-1）。

### 1.3 当前成本模型（静态计数）

| 对象 | 当前路径 | 关键剩余开销 |
|---|---|---|
| 树内文件（并行/顺序） | `NtOpenFile(DELETE)` → `NtSetInformationFile(Ex)` → `CloseHandle` | 已是合理下限；仍每文件 3 次进入内核 |
| 树内目录 | `NtOpenFile` → tag 复核 → `NtQueryDirectoryFile`（通常 2 次）→ `SetInfo` → `Close` | 每目录 **64 KiB 清零分配**；每子目录入队 `path.join`；每个条目 `Box<[u16]>` 分配；每任务完成 `notify_all` |
| 文件操作数（`rrm -rf file` / `-rf` 后的文件） | 见 PF-3 | 默认 **5 次 CREATE**（紧跟目录批次 **7 次**）；不带 `-r` 也要 2 次；只读单文件还走旧回退 |
| 目录操作数（`rrm -rf dir`） | 预检 1 次 + `fast_dir_root` 1 次 + `attribute_tag` 1 次 + `open_top_dir` 1 次 | 4 次 CREATE 才进入引擎；顶层目录提前全部打开并持有句柄 |
| 回收站目录 | `tree_size()` 先单线程遍历整棵树，再 `MoveFileExW` 改名 | 改名是 O(1)，但统计是 O(条目数) 且只用一个线程 |

### 1.4 归档基准纵向核验（整合 v3 §1，已用 JSON 逐一核对）

v3 对比了 `bench-results/20261215-092923.json`（基线）与 `20261215-130727.json`（修复后），数字与本轮读取 JSON 一致。此对比为**单次历史归档**、噪声大，只能作方向参考，不等于本轮新测：

| 用例（quick 4,000 文件；只读组 2,000 文件） | 基线 09:29 | 修复后 13:07 | 变化 | 判读（v3 结论核验） |
|---|---:|---:|---:|---|
| `-rf` 默认 | 2,718 ms | 2,780 ms | +2.3% | 单次差异在噪声内，不能证明用户态优化无效；只能说明此场景未测出收益 |
| `-rf -j 1` | 5,593 | 5,968 | +6.7% | 噪声内 |
| `-rf -j 8` | 2,698 | 3,016 | +11.8% | **与默认完全等价**（`default_threads()=min(8,16)=8`），该用例冗余，证实应换 `-j 2/4/16` |
| `-r`（stdin=null） | 6,622 | 2,822 | **−57.4%** | 脚本 `-r` 从顺序改并行，收益成立（约 2.35×） |
| `-rv`（stdout=null） | 6,903 | 6,213 | −10.0% | 仍约 `-rf` 的 2.2×、≈`-j 1`，验证 PF-5 |
| `flat -rf`（1 目录 4,000 文件） | 2,698 | 2,765 | +2.5% | 噪声内 |
| `ro-normal -rf` | 1,467 | 1,441 | −1.8% | 对照组 |
| `ro-all -rf` | 3,968 | 1,389 | **−65.0%** | `FileDispositionInformationEx` 忽略只读，只读负载≈普通负载，收益成立（约 2.86×） |

**核验结论**：
- 归档数据支持 v3 的“两条路径级修复有效”与“`-j 8` 用例冗余”；不支持把“用户态优化在主场景无收益”外推为“引擎内部没有空间”——本轮 **`dirs4000` 实测（§1.2）显示目录密集场景并行加速仅 6.7%**，恰好是现有语料未覆盖的盲区。
- v3 的“单线程 1.48 ms/条目偏高，大头很可能在过滤驱动（Defender `WdFilter` 等）”是合理假设但**未用 WPR/ETW 证实**；只能作为诊断方向（见 ENG-1/§6）：`fltmc instances -v C:` 看过滤驱动栈，`wpr -start FileIO -start Minifilter` 录一次 `rrm -rf` 后在 WPA 看 IRP 分布；基准记录 Defender 状态、电源计划和系统负载（v3 PERF-12）。
- v3 对 PERF-09（`list()` 64 KiB 缓冲）估计“占比 <0.5%–2%”同样缺少测量；本轮目录密集数据表明每次目录任务的固定开销在树形语料上可放大，不能按主场景比例低估（见 PF-1/PF-2）。

---

## 2. 性能审查（重点）

### PF-1 [P0] `Dir::list()` 每目录分配并清零 64 KiB；每条目一次堆分配

- **位置**：`src/win.rs:652-656`（`let mut buffer = vec![0u64; 8192]; let mut out = Vec::new();`）、`src/win.rs:709-719`（`units.to_vec().into_boxed_slice()`）；调用点 `src/purge.rs:533, 853, 935, 872`。
- **问题**：
  1. 每个目录（包括空目录、只有 2 个文件的目录）都会 `vec![0u64; 8192]`：一次 64 KiB 分配 + 65,536 字节清零，随后释放。4,000 个目录 ≈ **256 MiB 清零写入 + 4,000 次大块分配/释放**；10,000 个目录 ≈ 640 MiB。64 KiB 超出 Windows 低碎片堆（LFH）范围，走进程堆后端分配，多线程下竞争更重。
  2. 每个条目再 `units.to_vec()` 分配一个 `Box<[u16]>`（`n` 个文件 = `n` 次堆分配 + `n` 次释放）；大目录另有 `children`、`folders`、`files`、`links`、`shares`/`chunk` 多个 `Vec` 的扩容与搬移。
  3. 这是本轮 `dirs4000` 相对 `many40` 慢 2.64×、相对 `cmd rd` 优势缩到 1.16× 的主要用户态差异之一。
- **改法**：
  - 给 `Dir` 增加 `list_into(&self, buf: &mut Vec<u64>, out: &mut Vec<Child>)`（或 `thread_local!` 复用缓冲），worker 在 `Walk` 生命周期内复用一份 scratch；顺序引擎在 `remove_tree_seq` 复用一份；`tree_size` 复用一份。首次分配后不再清零，只在首次分配时清零一次。
  - 目录条目名字改为每目录一块 `Vec<u16>` arena + `(offset, len)` 索引：单个目录分配从 `n + 2` 次降到 2 次，`Dir::remove_file` 直接接收 `&arena[offset..offset+len]`。`Child` 仅保留 `offset/len/attrs/size/kind/reparse_tag`。
  - 低风险分两步：先落 scratch 复用（改动小、收益立竿见影并可用现有基准验证），再做 arena（收益取决于分配器压力，需对比验证）。
- **验收**：`dirs4000` 语料同会话交替 3 轮，默认墙钟明显下降；不改变任何行为测试；可选加一个计数全局分配器的测试，断言 4,000 目录场景 `list` 相关分配次数为 O(worker 数) 而非 O(目录数)。

### PF-2 [P0/P1] 每完成一个任务 `notify_all()` 唤醒全部 helper；`empty()` 又重复唤醒

- **位置**：`src/purge.rs:390-418`（`work()` 尾部 `wake = queue.active == 0 || (work && queue.allowed > 1); if wake { notify_all() }`）、`src/purge.rs:402-409`、`src/purge.rs:629-641`（`empty()` 已按 `wake_n` `notify_one`，随后 `work()` 再 `notify_all`）、`src/purge.rs:811-819`（调速升高 `allowed` 时 `notify_all`）。
- **问题**：
  - 只要还有任务且 `allowed > 1`，每完成一个目录/分片任务都把全部等待 helper 叫醒；默认 7 个 helper 时，4,000 个目录任务 = 约 2.8 万次无效唤醒；`-j 32` 时最多 31 个 helper 被逐个唤醒、抢锁、看到无槽位或无权限领目录后再睡回去（惊群 + 锁护送）。
  - `empty()` 已在持锁期间算出 `wake_n` 并按新增任务唤醒；返回 `work()` 后释放 active 槽位时无条件 `notify_all`，造成重复唤醒。对 `across=false` 的卷，helper 还不能领目录，被叫醒后只会空转。
  - 在文件分片任务（每片 16–256 个文件）上占比小；在目录密集/每目录少量文件的任务（1–3 ms/任务）上占比较高，正好对应 `dirs4000` 的并行退化。
- **改法**：
  - 引入等待者/空闲槽位计数（`waiters: usize` 或 `Condvar` 只做单次 `notify_one`）：
    - 任务结束释放一个 active 槽位且仍有可领取任务时，`notify_one()` 一次（仅当存在等待者且 `allowed > active` 或其他线程能领该任务类型）。
    - `empty()` 入队新任务后按 `min(added, allowed - active)` 逐个 `notify_one()`；避免在 `work()` 再次 `notify_all`。
    - 只有终止（`active == 0 && 无任务` 或 `cancelled`）、`allowed` 上调时按新增槽位数唤醒；取消时一次 `notify_all`。
  - 注意丢失唤醒：所有“检查谓词 + 修改 active/入队”仍须在互斥锁内完成，`notify_*` 在释放锁后调用。
- **验收**：加 `RRM_STATS` 或测试钩子统计 `Condvar` 唤醒次数（`dirs4000 -j 8` 应从 O(任务×线程) 降到 O(任务+线程)）；不出现死锁/提前退出（现有超时测试 + `-j 32` 压力）；对 `dirs4000` 与 `many40` 同轮对比无回退。

### PF-3 [P1] 文件操作数重复判型/打开：默认 5 次 CREATE，紧跟目录批次 7 次；顶层仍用旧 `DeleteFileW` 路径

- **位置**：`src/main.rs:126-145`（preserve-root 预检对每个操作数调 `is_volume_root` → `final_path_no_volume` 打开句柄）、`main.rs:257-276`（`fast_dir_root` 再调 `is_volume_root` + `attribute_tag`）、`main.rs:174-246`（内层合并时对紧随目录批次之后的文件操作数**再次**调用 `fast_dir_root`，外层循环又调一次）、`main.rs:303`（`remove_operand` 再 `attribute_tag`）、`main.rs:343`（`purge::delete_file` → `fs::remove_file`）；`src/purge.rs:94-127`。
- **CREATE 计数**（`rrm -rf file`，默认 `--preserve-root`、非 TTY）：
  1. 预检 `is_volume_root(file)`：1 次。`is_volume_root`（`main.rs:695-703`）在 `abs.parent().is_none()` 为 false 后仍调用 `final_path_no_volume`，后者用 `CreateFileW` 打开句柄并查询最终路径是否为 `"\"`。
  2. `fast_dir_root(file)`：`is_volume_root` 1 次 + `attribute_tag` 1 次 = 2 次。
  3. 若目录后紧跟文件：合并循环再 `fast_dir_root` 一次 = 2 次。
  4. `remove_operand`：`attribute_tag` 1 次。
  5. 删除：`fs::remove_file`（`DeleteFileW`）= 1 次。
  - 合计：**普通文件操作数 5 次；紧跟目录批次后 7 次**；只读文件再走 `remove_writable`（`symlink_metadata` + `set_permissions` + 重试）额外 3 次左右。非递归 `rrm -f file` 仍要 2 次（`attribute_tag` + `DeleteFileW`）。
- **问题**：
  - `attribute_tag` 只申请 0 访问权限（`win.rs:494-533`），查到属性后关闭句柄；随后 `delete_file` 用完整路径重新打开。文件操作数、批量 `xargs rrm -f`、`git clean` 场景下内核/过滤驱动成本被放大 2–3 倍。
  - 顶层单文件/`-d` 空目录仍走 `DeleteFileW`/`RemoveDirectoryW` 传统路径，没有享受树内的 `FileDispositionInformationEx`（忽略只读 + POSIX 语义）；只读项多 4–5 次系统调用。
  - `std::path::absolute` 每操作数还重复 3–4 次（`Mapped::base` 已缓存却未复用，见下）。
- **改法**：
  1. 每个操作数只分类一次，产出 `Target { display, abs, native, attrs, tag, kind }`；后续预检、快路径、`remove_operand` 全部复用。`Mapped::base()` 已有缓存，直接使用而不是再 `absolute(&map.path)`。
  2. 先判型（一次 `attribute_tag` 或单句柄），只对 `kind == Dir` 的候选取做卷根/挂载点检查；不要对每个文件做 `is_volume_root` 的句柄打开。
  3. 新增句柄式删除原语：以 `DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE` + `FILE_OPEN_REPARSE_POINT | BACKUP_SEMANTICS` 打开一次，在句柄上 `GetFileInformationByHandleEx(FileAttributeTagInfo)` 判型；普通文件直接 `mark_delete(handle)`（Ex + `IGNORE_READONLY`）后关闭；链接按目录/文件属性走 `RemoveDirectoryW`/`mark_delete`；目录可把已打开句柄直接交给并行引擎作为顶层 `Dir`，避免再开一次。旧文件系统不支持 Ex 时，在同一句柄上用 `NtSetInformationFile(FileBasicInformation)` 清只读后重试，不再回退完整路径。
  4. 对无交互/无 verbose 的大量同父目录文件操作数，按父目录分组交给并行引擎分片删除（复用相对名逻辑），而不是逐个操作数串行。
- **验收**：`RRM_STATS=1` 下 `rrm -rf file` 的 CREATE 次数从 5 降到 1–2；`rrm -f not_readonly` 从 2 降到 1；同目录 2,000 个文件操作数批量基线墙钟显著下降；现有语义测试全过；只读顶层文件仍删除成功（`IGNORE_READONLY`）。

### PF-4 [P1] `across` 只看首根且把非固定/非 SSD 卷全部排除出目录级并行

- **位置**：`src/purge.rs:327`（`let across = nodes.first().is_some_and(|node| win::is_solid(&node.path));`）、`purge.rs:405`（helper 领取条件）、`purge.rs:431`（`self.across || who != Who::Helper` 才允许 helper 取目录任务）；`src/win.rs:1013-1077`（`is_solid`：`drive_root` 为 None、非 `DRIVE_FIXED`、`seek_penalty` 读不到都返回 false）。
- **问题**：
  - `across=false` 时 helper 只能领文件分片、不能领目录任务；在 `PARALLEL_MIN=64` 下，每目录文件少于 64 的树（node_modules、源码树、文档树）没有任何文件分片可领 → **整棵树实际只由 Caller 单线程处理**。
  - 这对机械盘是合理的（避免寻道），但对 **SMB/UNC、WSL `\\wsl.localhost`、USB 可移动 SSD、Storage Spaces/部分 RAID/VHD（seek_penalty 读不到）** 是把最需要隐藏往返延迟的场景关掉了并行；这些场景 `is_solid=false` 与机械盘共用同一分支。
  - 多根合并时只看 `nodes.first()`：第一个根是 HDD → 后续 SSD 根也失去目录并行；第一个根是 SSD → 后续 HDD 根被 helper 并发打开目录，制造寻道。
- **改法**：
  - 区分“确认是旋转介质（`seek_penalty == Some(true)`）”与其他情况：仅确认机械盘时关闭目录级并行；UNC/远程/可移动/未知卷默认允许（必要时用环境变量或 `-j` 降级覆盖）。
  - 每个根/节点记录自己的 `across` 与卷标识；`next()` 里按任务所属卷判断 helper 是否可领；或更简单：按卷将根分组，对每组独立运行一个 `Walk`（同卷根共享线程池，不同卷各自决策）。
  - 远程卷可把 `PARALLEL_MIN` 降到 8–16（网络延迟下小目录也值得并行），并在 README 记录可调项。
- **验收**：在 WSL UNC 或 SMB 共享上跑 node_modules 风格语料（需实测，当前本机无可用远程卷）；多卷测试需 D:/E: 临时目录或门控集成测试；单卷 SSD 基准不回退。

### PF-5 [P1] `-v` 与 TTY 下 `rrm -r` 仍为单线程顺序路径，且每行输出有多重分配

- **位置**：`src/main.rs:168-172`（`fast` 排除 `verbose`、`interactive==Always`、非 `-f` 且 TTY）、`main.rs:424-463`（`remove_dir_tree` 同样判断，否则 `remove_tree_seq`）、`main.rs:505-526`（`Reporter.removed` 对每条调用 `win::plain(path)`，再 `map.show()`、`quote()`）、`src/purge.rs:836-989`（顺序遍历）。
- **问题**：
  - `-rv` 在归档基准中 5,800–8,676 ms，而同轮 `-rf` 约 2,780–4,140 ms；`-rv` 与 `-j 1` 接近，说明瓶颈是单线程而不是 `BufWriter`。
  - 终端中不带 `-f` 的 `rrm -r` 即使树里没有任何只读项也整棵走顺序引擎（因为“可能有只读项需要问”）；这是用户手动删目录最常用的形式，却比 `rrm -rf` 慢约 2 倍。
  - 顺序路径每条目强制构造 `path = frame.path.join(child.os_name())`，`-v` 时再 `win::plain`（去 `\\?\` 前缀，分配/扫描）→ `map.show`（再分配/拼接）→ `quote`（再分配）；删除本身只花几次系统调用，用户态输出开销占比被放大。
- **改法（分两层）**：
  - **短期（低风险）**：优化顺序路径显示：复用一次计算的根前缀/风格，直接以 `display` + 相对片段拼接，不逐条 `win::plain`；`Reporter` 使用可复用的 `String` 缓冲；`-v` 的 `quote` 只对含控制字符/单引号的名字走慢路径。
  - **长期（结构）**：
    - `-v` 支持并行引擎：删除仍按现有并行任务执行，每个分片在本地拼好输出字符串，任务结束后对共享 `Mutex<BufWriter<Stdout>>` 加锁批量写入；目录行在 `done()` 删除成功后写。目录内“先内容后目录”仍由计数保证，跨目录输出顺序会交错；README 说明 `-j 1` 保持严格顺序。
    - TTY 无 `-f`：`Plan` 增加 `handoff_on_readonly`；并行遇到第一个只读项时置 handoff 标志，把剩余部分交回顺序引擎询问（已删的保留）。全树无只读项时全程并行，有只读项时最多多一次剩余枚举并与现状语义一致。或者至少在 README 明确 `rrm -rf` 更快并在提示中给建议。
- **验收**：`-rv`（stdout 到 NUL）≤ 1.2× `-rf`；`-rv -j 1` 输出与现状逐行一致；ConPTY/继承控制台下的 TTY `rrm -r`（无只读项）接近 `-rf`；现有交互测试全过。

### PF-6 [P1] `--recycle` 目录统计 `tree_size()`：单线程全量遍历、句柄扇出、带 DELETE 打开子目录

- **位置**：`src/win.rs:861-892`（`tree_size`：`pending` 中存已打开的 `Dir`，`for child in current.list()` 对每个 `Kind::Dir` 立即 `current.open_child_dir` 并 `pending.push`）、`src/win.rs:595-605`（`open_child_dir` 申请 `DELETE | ...`）、`src/recycle.rs:99-120`（目录必先 `tree_size` 再 `place`）；`README.md:17-18`、`src/cli.rs:30`。
- **问题**：
  - 目录回收站模式下，`MoveFileExW` 改名只是毫秒级，但为了给 `$I` 记录写正确大小，`tree_size()` 必须先单线程打开并列出整棵树所有目录与条目；node_modules 这类几万目录的树，耗时几乎全在这里。**README/模块注释“代价与子树规模基本无关”与实际 O(条目数) 不符**；help 文案“一次改名 + 一条 $I 记录”对目录也未提及大小扫描。
  - `tree_size` 对每个目录同样调用 `Dir::list()`，每次都有 64 KiB 清零分配（PF-1）；`pending` 中存已打开句柄还让句柄数随目录宽度增长，而不是随深度受控。
  - 子目录通过 `open_child_dir()` 打开，带 `DELETE` 访问权；仅用于读取大小的遍历不应要求删除权，而且持有 DELETE 访问打开会让未共享 `FILE_SHARE_DELETE` 的其他进程遇到共享冲突。若某个子目录 ACL 只允许列出/读取而不允许删除，`tree_size` 返回 `None`，`--recycle` 报“子树里有文件夹列不出来”；但实际上重命名顶层目录并不需要子目录的 DELETE 权限（见 FN-5）。
  - `Batch::recycle` 对每个操作数还重复 `sid.clone()`（`recycle.rs:74`）、`absolute()`、`attribute_tag()`（文件还要再 `symlink_metadata` 取大小，`recycle.rs:103-109`）和 `encode()` 分配；大批量文件 `--recycle` 固定开销偏高。
- **改法**：
  - 新增只读子目录打开 `open_child_dir_readonly`（`FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE`，不要 DELETE），`tree_size` 改为栈里存 `(Arc<Dir>, name)`，弹出时再打开；限制同时打开的句柄数（≈ 深度×worker）。
  - `tree_size` 复用 PF-1 的 scratch 缓冲；文件条目只累加 `size`/计数，不分配 `Box<[u16]>` 名字（可给 `Dir` 加回调式 `for_each` 或大小专用迭代器）；对顶层子目录并行（复用 Walk 或简单 `-j` 分片只读遍历），保留 `limit` 提前返回和取消检查。
  - `Batch` 预计算一次 `sid: String` 的引用/借用或用 `Option<&str>` 传参；对普通文件在同一句柄查询 size 避免第二次 `symlink_metadata`；`encode` 复用 `Vec<u8>` 缓冲。
  - 文档同步：明确目录回收站需要 O(条目数) 的一次只读枚举，只有文件是严格 O(1) 改名。
- **验收**：`--recycle` 回收 2,000 目录×5 文件树，墙钟降到现状 1/2 以下（需实测；本报告未污染真实回收站）；任意时刻句柄数 ≤ 线程数×深度；`tree_size` 单测（limit/取消）继续通过；ACL 场景新增门控测试（icacls 拒绝子目录 DELETE 仍能回收顶层）。

### PF-7 [P2] 并行引擎为每个子目录预先拼完整 `PathBuf`；`nodes` 只增不减

- **位置**：`src/purge.rs:164-179`（`Node.path: PathBuf`）、`purge.rs:464-472`（`empty` 里 `n.path.clone()`，即使没报错也复制）、`purge.rs:613-624`（入队每个子目录 `path: path.join(child.os_name())`，每次 `os_name()` 分配 + `PathBuf` 分配/拷贝）、`Queue.nodes: Vec<Node>` 只 push 不回收（`purge.rs:615`）。
- **问题**：所有实际文件操作已走父句柄 + 名字，`Node.path` 只在报错/显示时使用，但每个目录入队都要构造整条路径：目录深度为 `d` 的树，字符串拷贝总量 O(目录数×深度)，大型深层树会放大内存与用户态时间；`Node` 约 90 B + 路径，几十万目录时 `nodes` 保留数十 MB 且 `Vec` 扩容在全局锁内进行（大 memcpy 阻塞线程）。
- **改法**：`Node` 只存 `parent: Option<usize>` 与 `name: Option<Box<[u16]>>`（已有）；报错时沿父链重建显示路径（慢路径，仅错误时）；根节点保留 `PathBuf`。`nodes` 改用空闲槽位复用（`free: Vec<usize>`）或分块存储，`done()` 后归还槽位；或至少 `Vec::with_capacity` 预估并避免反复大扩容。注意 `Folder.path` 同样只在报错时用，可传根/父链上下文。
- **验收**：深层+宽树（如 500 目录×5 层，需新增语料）峰值内存与分配计数下降；错误信息路径与现状一致；不再有节点表随已删目录无限增长。

### PF-8 [P2] 自适应调速冷启动：从 1 档开始 + 250 ms 窗口，短任务可能全程未升档

- **位置**：`src/purge.rs:340`（`allowed: 1`）、`purge.rs:786-820`（`paced()`：每 32 次检查，`elapsed < 250 ms` 不评估）、`purge.rs:1028-1033`（首窗只建基准后 `grow(1)`→2）。
- **问题**：从 1 档爬到 8 档至少需要 3 个满足“≥250 ms 且 ≥128 次操作”的窗口（≥750 ms），期间并发不足；短于 500 ms–1 s 的任务可能还没完成升档就结束。对目录密集场景，首窗在单线程下统计的 `best_rate` 也偏低，后续涨档更保守。具体收益需对照实验，不宜先验改写；v3 估算的“约 1.25 s 处于非最优并发/占 2.8 s 任务的 45%”是**推断而非实测**，不采纳为事实。
- **改法**：数据驱动实验：`RRM_PACE=fixed`（直接用 `most`）与当前自适应交替对比 `many40`/`dirs4000` 的短树；若固定 4 档稳定快 >5%，将 `allowed` 初始设为 `min(4, most)`（仅确认 SSD/低延迟卷），前 1–2 个窗口用 100 ms 或“128 次操作且 ≥100 ms”。保留 `-j 1` 严格单线程语义。
- **验收**：新增 `RRM_PACE` 仅用于基准/测试；3 轮交替对照，短树（~1 s）目标提升 5–15%，长树不回退；`-j 1` 行为不变。

### PF-9 [P3] 超大平铺目录先整表枚举再删除：峰值内存高、首删延迟大

- **位置**：`src/win.rs:652-731`（`Dir::list()` 读到 `NO_MORE_FILES`/`NO_SUCH_FILE` 才返回）、`src/purge.rs:533-608`（`empty()` 拿到完整 `children` 后才分类、分片、入队）。来自 v3 PERF-11，代码核对属实。
- **问题**：单目录 100 万文件时，`Vec<Child>` + 每个名字的 `Box<[u16]>` 约 60–100 MB 全部驻留后才开始第一次删除；大目录在内存紧张机器上可能失败，首删延迟也高。
- **改法（可选）**：每读满一批（约 64 KiB 目录缓冲）就把解析出的条目转成分片投入队列，边枚举边删除（NTFS 上已删条目不会再出现在后续查询）；需处理 `NtQueryDirectoryFile` 枚举/删除并发与 `restart=0` 语义、目录句柄存活到删目录前。收益主要是峰值内存/首删延迟，墙钟收益需实测，不建议与 PF-1/PF-2 同期做。
- **验收**：新增 10 万+ 单目录文件的内存/首删基准（仅作观测），条目不重不漏；现有大目录测试通过。

### 2.3 备选实验与不建议项（整合 v3 评估）

| 想法 | 结论/风险 |
|---|---|
| `FILE_DELETE_ON_CLOSE` 替换 `NtSetInformationFile(Ex)`（v3 PERF-06） | 仅作 A/B 实验，不直接合入：可能每文件省一次 SET_INFO；但只读文件在打开时可能失败需回退，且传统 delete-on-close 语义在别人以 `FILE_SHARE_DELETE` 打开时可能保留名字到关闭，导致祖先目录删不掉（回归 T2.4 的修复）。必须保留 `a_file_open_with_share_delete_does_not_block_recursive_remove` 测试并通过，再用 5 轮交替基准 + WPR 判断收益 |
| 去掉 `open_child_dir` 后的 `is_name_surrogate()` 复核 | 不建议：它是树内 S-2 竞态防护核心，省 1 次 QUERY 的收益远小于风险 |
| 默认线程上限超过 8 | 不建议作为默认：当前主场景并行收益有限且 CPU 成本上升；可作为 `-j` 上限显式选择 |
| 全路径回退删除 / 递归回退 `DeleteFileW` | 不建议：见 SEC-1，应改为同一句柄清只读后重试 |
| `--recycle` 回退 `IFileOperation` | 维持“不偷偷改永久删除/不降级到慢引擎”的设计原则 |
| 用无锁任务队列替换全局 `Mutex<Queue>`（v3 未提） | 本轮无证据表明队列锁是主瓶颈（PF-2 的唤醒与 PF-1 的分配更直接）；先做低风险项再评估 |

---

## 3. 功能对齐审查

### FN-1 [P0] 非 UTF-16（孤立代理）操作数仍无法删除；带 `-f` 时静默“成功”

- **位置**：`src/paths.rs:125-224`（`let text_cow = original.to_string_lossy();`，随后所有分支 `PathBuf::from(text)` / `format!` 基于 lossy 字符串）；`src/paths.rs:35-46`（`original: OsString` 标记 `#[allow(dead_code)]`，只保留不参与路径构造）；`main.rs:110-120`（`-f` 时映射失败静默，但本例映射“成功”）。
- **实测**：见 §1.1；`rrm -f <含 U+D800 的路径>` 退出 0、stderr 为空，文件仍在。无 `-f` 时则会按 lossy 后的路径查不到并报 `No such file or directory`。
- **影响（P0）**：F-12 上轮验收只验证了 `Mapped.original` 保留与 `display` 含 `a` 的单测（`tests` 中 `the_original_operand_is_kept_as_an_os_string`），未验证真正删除；脚本若用 `rm -f` 清理含异常代理的文件，会**静默漏删**，退出码 0 掩盖失败。
- **改法**：
  - 把 `paths::map` 的识别与构造分开：识别用 lossy 字符串判断前缀/风格；构造 `PathBuf` 时：
    - 普通 Windows/UNC/相对路径直接用 `PathBuf::from(original)`；
    - 盘符 `C:/...` 或 `//server/share/...` 在宽字符 `Vec<u16>` 上做 `/`→`\` 变换后 `OsString::from_wide`，不要经过 UTF-8 `String`；
    - MSYS/WSL 路径的前缀是 ASCII，可对尾部做 UTF-16 变换以保留代理。
  - `display` 仅用于输出；作为 `show()` 的子项路径时用 `strip_prefix(base)` 的 `OsStr` 比较（不要求 UTF-8）。
  - 回归测试：用 `std::os::windows::ffi::OsStringExt` 构造 `a\u{D800}b.txt`，`fs::write` 后用 `Command::arg(&path)` 调 `rrm -f` 和 `rrm`（不带 `-f`），断言文件确实消失；再测目录树内含有该名字的条目的 `-rf`（树内名字来自宽字符 `Child.name`，应已可用）。
- **验收**：上述新测试通过；`-f` 不再把无法映射（lossy 路径不存在）的孤立代理当成成功；`Mapped::original` 不再是死字段。

### FN-2 [P1] 顺序引擎不向上传播失败/不区分“拒绝”：级联误报、拒绝 descend 后仍追问祖先

- **位置**：`src/purge.rs:827-833`（`Frame` 无 `failed/blocked` 标记）、`purge.rs:876-888`（子项处理完后无条件 `sink.allow(Dir)` + `frame.dir.delete()`）、`purge.rs:890-988`（文件/目录失败只 `sink.failed`，不标记 frame；`sink.descend` 返回 false 时只 `continue`）。对比并行引擎的 `Node.failed` 传播（`purge.rs:687-760`）是正确的。
- **实测（与 `Git rm -rv` 同场景对比，见 §1.1）**：
  1. **删除失败级联（确认）**：`locked.txt` 被独占锁 → rrm 输出 4 条错误（`locked.txt` + `c` + `b` + `a`），退出 1；Git rm 只输出 1 条 `Device or resource busy`，退出 1。stdout 两者均 2 行已删条目。
  2. **拒绝 `descend into directory`（确认）**：在 `a/sub/f.txt` 中对 `sub` 答 n → Git rm 立即停止、退出 0、不再询问父目录；rrm 仍问 `remove directory 'a'?`，答 y 后报 `Directory not empty`、退出 1。
  3. **在 `-i` 中对文件答 n（修正 v3 断言）**：v3 FUNC-02 第 2 条称“GNU 不会再问祖先目录、退出码 0”，本轮实测 **Git rm 仍会问 `remove directory 'd'?`，答 y 后同样报 `Directory not empty`、退出 1**，rrm 行为与 Git rm 一致。因此修复时**不能**把“用户拒绝删除文件”简单等同为祖先 blocked，否则反而偏离 GNU；只有删除失败、`descend` 被拒、跳过挂载点才标记 blocked。
- **影响**：`-v` / `-i` / 终端无 `-f` 场景错误信息噪声大；拒绝 descend 后还会无意义询问并报错。
- **改法**：`Frame` 增加 `blocked: bool`（语义：不得尝试删除本目录，且不再对本目录询问/报错）：
  - 子项删除失败（`sink.failed`）、`sink.descend` 被拒、`--one-file-system` 跳过、打开/枚举目录失败时，置当前 frame `blocked = true`。
  - 弹出 frame 时若 `blocked` 为真：不调用 `sink.allow(Dir)`、不 `delete()`、不报告 `Directory not empty`，只把 blocked 传给父 frame；若本 frame 未 blocked 但自身 `delete()` 失败，报告自身错误并把失败传给父 frame。
  - 对交互中“拒绝删除文件/目录”（`allow` 返回 false）**不置 blocked**，保持与 Git rm 实测一致的后续询问/报错；需在发布前用差分测试锁定这一细节。
- **验收**：`rm_diff_gitbash` 新增三组场景：深层锁定文件 `-rv`（恰好 1 条错误）、拒绝 descend（无父目录追问、退出 0）、拒绝文件（与 Git rm 提示序列/退出码一致）；并行引擎既有行为不变。

### FN-3 [P1] 多根合并只取第一个根的卷：`--one-file-system` 与目录级并行判定在多卷下错误

- **位置**：`src/purge.rs:327-335`（`across`、`root_volume` 都取 `nodes.first()`）；`purge.rs:431`、`562-572`、`948-957`；`win.rs:1000-1011`（`is_other_volume_mount` 与传入的单一 `root_volume` 比较）。
- **场景**：
  - `rrm -rf --one-file-system C:\a D:\b`，`D:\b\j` 是指向 D: 同卷目标的 junction（MOUNT_POINT tag）：`root_volume` 为 C:，`j` 的目标卷 D: ≠ C: → 被错误打印 `skipping ... different device` 并保留；而它相对起始根 D: 是同卷，应删链接本身。
  - 根顺序为 C:(HDD) + D:(SSD)：`across=false` 使 D: 的目录任务也只能由 Caller 串行处理，失去并行；反过来 C:(SSD)+D:(HDD) 时 helper 会并发打开 HDD 目录，造成寻道。
  - 首根无盘符/卷名取不到（如 UNC 根）：`root_volume=None`，`is_other_volume_mount` 对所有挂载点返回 false → 跨卷挂载点不会被跳过，违背 `--one-file-system`。
  - 另外 `remove_trees` 在 `report.failed` 归属时用 `mapped.iter().find(|e| failed.starts_with(e.base()))`（`main.rs:205-210`）；前缀/重叠根下可能把第二个根的错误显示成第一个根的相对文本（低概率，建议按根下标记录更稳）。
- **改法**：给 `Node` 增加 `root: usize`（或 `root_volume: Arc<Option<String>>`、`across: bool` 按根存储）；`next()`/`empty()` 所有 helper 资格判断、挂载点比较都用该节点所属根的数据。最简单的实现：在 `run()` 合并时按卷分组，每组单独 `remove_trees`（共享同一 `Pace` 可选），先解决正确性。失败归属改为记录 `(root_index, path)` 由引擎返回。
- **验收**：新增多卷门控测试（如存在第二个可写卷）覆盖同卷 junction、跨卷挂载点与不同介质调度；无第二卷时至少单测 `Walk` 节点的 per-root 判定函数；同卷多根基准无回退。

### FN-4 [P1/P2] `--one-file-system` 的两个缺口：跳过挂载点后父目录多报错；长路径/空格路径挂载目标查询失败时静默删链接

- **位置**：
  - 跳过路径：`src/purge.rs:560-573`（并行 links 循环遇跨卷 `continue`，未置 `failed`/不计入“保留”状态）、`purge.rs:686-760`（`done` 仍尝试删父目录）；顺序 `purge.rs:945-957` 同样 `continue`。结果：打印 `skipping '<path>', since it's on a different device` 后，父目录删除必然 `Directory not empty`，再报一条父目录错误并退出 1。
  - 目标卷查询：`src/win.rs:979-996`（`mount_target_volume` 对 `plain(link)` 拼 `\` 后调用 `GetVolumeNameForVolumeMountPointW`，**去掉了 `\\?\` 前缀**）；`win.rs:1000-1011`（取不到目标卷时返回 false → 视为同卷，照常删链接）。超过 MAX_PATH 或含行尾点/空格的路径、取不到卷信息时都会 fail-open；`--one-file-system` 的语义是“跳过并保留”，此时会删掉挂载点链接（目标内容不受影响，但挂载入口消失）。
- **改法**：
  - 跳过项按“有意保留”处理：设置节点/父 frame 的 `blocked` 标记（与 FN-2 共用），祖先目录删除失败时不再额外报告。退出码口径需用跨卷门控差分确认：v3 称 GNU 只提示 skipping、退出 1，本轮未创建跨卷挂载点实测，故不把“GNU 退出码=1/0”写成既定事实。
  - 挂载目标查询改用句柄：打开该 reparse point 的句柄（`OPEN_REPARSE_POINT`/备份语义），通过 `GetFinalPathNameByHandleW` 或 `GetVolumeInformationByHandleW` 取目标卷；或至少传 `\\?\` 路径并在失败时按“无法确认则跳过并提示”处理，不静默删除。
- **验收**：跨卷 junction 可用时（D:/E: 或管理员 mountvol 门控测试）验证：同卷链接删除、跨卷挂载点保留 + 仅一条 skipping 提示 + 无父目录多余错误；长路径挂载点也跳过；`--one-file-system` 关闭时行为不变。

### FN-5 [P2] 回收站目录统计用带 `DELETE` 权的子目录打开：ACL 只读子目录导致 `--recycle` 误报失败

- **位置**：`src/win.rs:595-605`（`open_child_dir` 申请 `DELETE | FILE_LIST_DIRECTORY | ...`）、`win.rs:874-876`（`tree_size` 对 `Kind::Dir` 调 `open_child_dir`）、`recycle.rs:103-104`（`tree_size(...).ok_or_else(|| "子树里有文件夹列不出来")`）。
- **问题**：重命名顶层目录进入回收站只需要源父目录上的删除/改名权限，不需要遍历子树时对每个子目录拥有 `DELETE` 权限。若子目录 ACL 禁止当前用户删除（但允许列出），`tree_size` 打开失败返回 `None`，`rrm --recycle -d/-r` 报“子树里有文件夹列不出来”并放弃；资源管理器/同卷改名可以成功。
- **改法**：只读大小遍历用 `open_child_dir_readonly`（仅 `FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE`，可加 `FILE_OPEN_REPARSE_POINT` 以防链接），不要复用删除路径的 `open_child_dir`；单独列出失败仍按原错误上报。
- **验收**：用 `icacls` 给子目录设置拒绝 DELETE 但仍可读（门控/管理员环境）后，`--recycle` 顶层目录成功、`$I` 大小正确；不开启该 ACL 时现有单测全过。

### FN-6 [P2] `//?/C:/...` 正斜杠 verbatim 写法被 `. / ..` 护栏误拒

- **位置**：`src/paths.rs:135-138`（`//?/` 被归一化成 `\\?\...`，但 `Mapped.display` 保留 `//?/...` 原文）；`src/main.rs:258, 282`（`refuses_dot(&map.display)`）；`main.rs:626-648`（只有 `original.starts_with(r"\\?\")` 才走 verbatim 分支，否则按 Win32 归一化剥尾部点/空格）。
- **实测**：见 §1.1；真实目录名 `...` 用 `//?/C:/.../...` 删除退出 1 被错误拒绝；同一路径写成 `\\?\C:\...\...` 退出 0 成功删除。功能上属于路径写法支持不一致（`paths.rs` 明确支持 `//?/C:/x/y`）。
- **改法**：`refuses_dot` 按“映射后的实际路径”或同时识别 `\\?\` 与 `//?/`（以及 `//?/UNC/`）前缀走 verbatim 分支；或把 `Mapped.path` 按宽字符判断前缀，不只依赖原始 `display` 字符串。普通 `.`/`..` 防护不能在归一化分支丢失。
- **验收**：新增用例：`//?/C:/.../...` 目录可删；`//?/C:/dir/.`、`//?/C:/dir/..` 仍拒绝；现有 7 种归一化写法全部保持拒绝。

### FN-7 [P2] 交互询问等待输入时 Ctrl+C 被吞掉，无法退出

- **位置**：`src/win.rs:1413-1427`（`SetConsoleCtrlHandler` 对**所有**事件返回 1 并只置 `CANCEL`）、`src/main.rs:600-611`（`ask()` 用阻塞 `stdin().read_line()`，未检查取消标志，也无法被唤醒）。
- **问题**：`-i` / `-I` / 只读提示停在询问时，Ctrl+C 事件被 handler 消费（返回 1），读行仍阻塞；用户按 Ctrl+C 没反应，只能回车或关终端。FIX_PLAN 将此记为“已知限制”但未解决，实际是交互体验缺陷。
- **改法**：仅对 `CTRL_C_EVENT`/`CTRL_BREAK_EVENT` 返回 TRUE 并置位（对 close/logoff/shutdown 返回 FALSE 让系统处理），同时让提示读取可被取消：把控制台输入句柄与 handler 设置的事件用 `WaitForMultipleObjects` 等待，再用 `ReadConsoleW`/重叠读；或至少用 `GetNumberOfConsoleInputEvents` + 短超时轮询取消标志（实现简单，但空转少量 CPU）。检查取消后返回 130 并清理。
- **验收**：交互提示期间按 Ctrl+C 立即停止、退出 130，后续不删；自动测试可用 `GenerateConsoleCtrlEvent` + 独立控制台/ConPTY（若不稳定至少覆盖 `ask()` 可取消单元逻辑）。

### FN-8 [P3] `-d` 删除非空只读目录会先清掉只读属性再报 `Directory not empty`

- **位置**：`src/main.rs:391-402`（`purge::delete_dir(&native)`）→ `src/purge.rs:99-127`（`remove_writable`：`fs::remove_dir` 返回 PermissionDenied 时读取 metadata、`set_permissions(false)`、重试）。
- **实测**：见 §1.1；`rrm -d -f` 对只读非空目录退出 1 报 `Directory not empty`，但只读属性从 1 变成 0，目录保留；Git rm 同样报错但属性保持 1。副作用虽然不影响内容，却修改了用户未要求删除的目录属性，并与 GNU 不一致。
- **改法**：对 `-d` 先用 `Dir` 句柄或 `list` 判空/尝试非清属性的删除；只有确认空目录且失败确为只读导致时，才清只读并重试（或走句柄式 Ex 忽略只读，不修改持久属性）。`-d --recycle` 已有判空，应同样避免属性修改。
- **验收**：新增加只读非空目录 `-d` 用例：退出 1、只读属性保持、无内容删除；只读空目录 `-d` 仍成功；与 Git rm 差分通过。

### FN-9 [P3] 错误文案不统一：本地化系统文本 + `(os error N)`、中文映射错误、多根错误顺序

- **位置**：`src/main.rs:589-597`（`reason()` 只映射 raw 2/3/5/145/206，其余 `error.to_string()`）；`src/paths.rs:130`（`"空路径"`）及所有中文映射错误；`src/recycle.rs` 中文错误；`src/purge.rs:381`（批内错误按路径 `sort_by` 输出）。
- **实测（见 §1.1，已与 Git rm 对比）**：
  1. 锁文件（raw 32）：rrm `另一个程序正在使用此文件，进程无法访问。 (os error 32)`；Git rm `Device or resource busy`；rrm 还级联多报 3 行祖先。
  2. 空操作数：rrm `cannot remove '': 空路径`；Git rm `cannot remove '': No such file or directory`。
  3. 英文 rm 句式里夹中文原因，脚本 grep/差分测试不稳定；README“保留系统原文”与实际带 `(os error N)` 后缀不符。
  4. 多根批次错误在整批结束后按**路径排序**输出，而非按根操作数顺序（v3 FUNC-08；实测文档正确，影响低）。
- **改法**：
  - `reason()` 补充常见映射：`32/33 → Device or resource busy`、`19 → Read-only file system`、`123 → Invalid argument`、`267 → Not a directory`、`303(DELETE_PENDING) → No such file or directory`、`1920 → Permission denied` 等；其余用 `FormatMessageW(LANG_ENGLISH)` 取英文原文（失败再退回系统语言），去掉 `(os error N)` 后缀（可放 `RRM_DEBUG=1`）。空操作数映射为 `No such file or directory`（仍受 `-f` 静默）。
  - 路径映射/回收站错误统一英文 rm 风格（可选 `RRM_LANG=zh` 保留本地化）；`prog()` 前缀统一。
  - 错误排序按 `(root_index, path)` 稳定排序以便同批次输出符合操作数顺序。
- **验收**：`rm_diff_gitbash` 增加锁定文件**错误文案**（期望 `Device or resource busy`）、空操作数、多根顺序；现有错误文案单测通过。

### FN-10 [P2] `-i` 对空目录多问一次 `descend into directory`（v3 FUNC-03，已实测）

- **位置**：`src/main.rs:412-419`（顶层目录递归时无条件 `ask("descend into directory ...")`）、`main.rs:497-503`（`Reporter::descend` 对树内每个目录无条件询问；`purge.rs:893-895` 在 `open_child_dir` 前调用）。当前先问 descend、再 `list()`，故空目录被问两次。
- **实测（见 §1.1）**：空目录 `-ri` 输入 `y\ny\n`：rrm 提示 `descend into directory` + `remove directory` 两次；Git rm 只提示 `remove directory` 一次；两者均删除并退出 0。用管道喂答案的脚本（`yes | rm -ri`）会因答案错位把后续操作答错。
- **影响**：交互/管道语义偏差，中等偏低；非空目录仍应对（见 FN-2 的拒绝 descend 语义）。
- **改法**：打开目录并 `list()` 后判断是否为空：空目录跳过 `descend` 询问，直接进入 `allow(Dir)`；顶层与树内统一。注意避免为了判空多一次目录枚举成本（可把 `list()` 结果作为后续顺序帧的 `children` 复用）。
- **验收**：`rm_diff_gitbash` 增加空目录 `-ri` 提示次数/顺序对比；空目录一次 `y` 即删；非空目录提示顺序不变；现有交互测试通过。

### FN-11 [P3] 交互应答只认整词 `y`/`yes`，不认 `yeah` 等（v3 FUNC-06，已实测）

- **位置**：`src/main.rs:600-611`（`answer.eq_ignore_ascii_case("y") || ... "yes"`）。
- **实测（见 §1.1）**：`-i` 输入 `yeah\n`：Git rm 视为肯定并删除；rrm 视为否定并保留文件（退出 0）。
- **改法**：按 GNU/POSIX `rpmatch` 口径采用 `answer.trim_start().starts_with(['y', 'Y'])`（文档注明不读 locale `yesexpr`）；若担心 `yellow` 被误当肯定，GNU 本身即 `^[yY]`，保持一致即可；README “与 GNU 的差异”相应删除该条。
- **验收**：单测覆盖 `y`/`Y`/`yes`/`yeah`/`n`/空行/EOF；差分测试 `yeah` 场景一致。

### FN-12 [P3] `--interactive` 取值别名、`--preserve-root` 报错文案与 GNU 不一致（v3 FUNC-07，已实测）

- **位置**：`src/cli.rs:175-209`（仅认 `never/once/always`；错误 `invalid argument '<x>' for '--preserve-root'`）。
- **实测（见 §1.1）**：Git rm 接受 `--interactive=yes` / `no` / `none`；rrm 均报 `invalid argument 'yes' for '--interactive'`、退出 1；`--preserve-root=bad` 时 rrm 报 `invalid argument 'bad' for '--preserve-root'`，GNU 为 `unrecognized --preserve-root argument: 'bad'` + `Valid arguments are: ...`（v3 所述文案已按 coreutils 口径记录，本轮未逐字比对 Git 版本输出）。
- **改法**：交互值表加 `no`/`none`/`yes`（可复用无歧义前缀逻辑）；非法值报错列出合法取值；`--preserve-root` 非法值改 GNU 风格并列出 `all`。属于低成本对齐项，可与 `resolve_long` 表合并，避免选项表与参数表分散。
- **验收**：`cli` 单测覆盖全部别名/前缀/非法值文案；差分测试通过。

### FN-13 [信息] 尾斜杠 junction：rrm 只删链接（更安全），Git rm 会清空目标内容——应文档化并锁定

- **位置**：`src/win.rs:494-533`（`attribute_tag` 带 `OPEN_REPARSE_POINT`；`verbatim_absolute` 保留尾斜杠但打开重解析点本身）、`main.rs:302-356`；`tests/rm_links.rs` 现有用例未覆盖尾斜杠。
- **实测（见 §1.1）**：临时目录中 `link` 为指向 `target`（含 `keep.txt`）的 junction：
  - `rrm -rf link\`：退出 0，target 内 `keep.txt` **保留**，junction 被删除。
  - `Git rm -rf link\`：退出 0，target 内 `keep.txt` **被删除**，junction 本身仍在（v3 称“之后 rmdir 失败”不准确；实际本次 Git rm 退出 0）。
- **结论/建议**：rrm 的更安全行为符合“从不跟随重解析点”的产品原则；**不要为了 GNU 兼容改成跟随**。在 README“与 GNU rm 的差异”明确写出（含 `link/`、`link\` 含义），补测试锁定该安全行为；这也解释了为什么不能直接删掉顶层 `OPEN_REPARSE_POINT`。

### 观察项（低概率/理论风险）

- `main.rs:174-238` 合并连续递归目录操作数时未按 `(volume, FileId)` 去重，也未排除“后一个是前一个后代”的根：`rrm -rf a a/b` 会同时开两个根处理重叠子树。v3 FUNC-01 将其列为“高危”（但自述需实测）；本轮实测 **5 次小树 + 4 次约 380 文件树 + 2 次约 3,100 文件树，共 11 次均退出 0、无 stderr、无残留**，未能复现任何假错误，故不采纳为已确认缺陷。仍建议在重构多根时用 `FileIdInfo` 去重并按最终路径剔除被祖先覆盖的根，补集成测试与 `STATUS_DELETE_PENDING` 映射作为防御性加固（若未来复现再升级）。
- 历史文档整理（v3 ENG-05，可选）：`FIX_PLAN.md`（121 KB）与 `REVIEW_REPORT.md` 可归档到 `docs/history/`；不影响正确性。

---

## 4. 安全审查

### 4.1 保留的防线

递归内部相对打开（`RootDirectory` + 名字）、`FILE_OPEN_REPARSE_POINT`、打开后 `is_name_surrogate()` 复核（`purge.rs:481-490`）、链接只删链接、`.`/`..` 归一化护栏与 CWD 纵深防御、GLOBALROOT 最终路径判卷根、`--preserve-root=all` 挂载点、`-f` 映射错误静默、`quote()` 对 Cc 控制字符/单引号/反斜杠的转义、回收站属主/最终路径/`hold_folder` 无 DELETE 共享/`create_new` + `nofollow` 改名、DEVICE 路径拒绝、System32 限定加载、crt-static。以上均保留；以下为残留/新增问题。

### SEC-1 [P1] 递归引擎仍保留全路径回退：S-2 只是收窄，未根治

- **位置**：`src/purge.rs:129-136`（`may_fallback_to_path`：`PermissionDenied` / raw 50 / raw 87）、`purge.rs:657-663`（并行：失败按 `remove_writable(&dir_path.join(child.os_name()), unlink_file)` 删除）、`purge.rs:974-980`（顺序：`delete_file(&path)`）、`purge.rs:709-741`（`Arc::try_unwrap` 失败时 `delete_dir(&path)` 全路径删除）。
- **问题**：`dir_path`/`path` 是按完整路径构造的显示路径；递归期间若攻击者把某个祖先目录替换成指向他处的 junction，且相对删除恰好返回 PermissionDenied/50/87，回退会用完整路径重新解析并跟随新 junction；`done()` 的 `Arc` 失败分支同理。相比 v2 的“任意错误都回退”，触发条件窄了很多，但在共享/CI/多用户目录中仍未关闭 CVE-2022-21658 同类面。`Arc::try_unwrap` 失败正常情况下不应发生，但保留全路径 `delete_dir` 作为兜底仍是不必要的风险。
- **改法**：在递归引擎中彻底移除全路径回退：旧文件系统/只读失败改为在已经打开的句柄上操作——`NtSetInformationFile(FileBasicInformation=4)` 清只读后重试 class 13/Ex 删除；`NtOpenFile` 返回 50/87（不支持相对打开）时直接上报错误而不是改走路径。`done()` 的 `Arc::try_unwrap` 失败改为显式错误（或保留句柄链由父句柄按名删除），不再 `delete_dir(&path)`。顶层 `delete_file/delete_dir` 可保留全路径（操作数本身经护栏/句柄判型后调用），但应尽量改为句柄式（见 PF-3）。
- **验收**：单测确认 `may_fallback_to_path` 被删除/不再进入递归路径；新增演练：在相对删除返回 PermissionDenied 的桩上，祖先目录被换为 junction 时目标内容不受影响；现有锁定/只读/共享句柄测试全过。

### SEC-2 [P2] 顶层根与中间路径仍按完整路径打开：祖先级 TOCTOU 未覆盖

- **位置**：`src/win.rs:793-839`（`open_dir_handle`/`open_top_dir` 用完整路径 `CreateFileW`；只检查最终对象是否 name-surrogate）、`win.rs:494-533`（`attribute_tag` 完整路径）、`main.rs:302`、`purge.rs:280`（顶层 `open_top_dir` 打开的 `top` 路径由 `win::verbatim` 拼出）。
- **问题**：引擎只保证“子树内部”不跟随重解析点；`C:\shared\work` 这类路径的中间段 `shared` 若被替换成 junction，`CreateFileW` 会先跟随中间段再打开 `work`，`is_name_surrogate` 只看最终对象，无法察觉。攻击者需要对根路径的某个祖先有写权限并赢得检查/打开竞态（提权清理或 CI 共享目录场景更相关）。v2 的 S-2 主要针对树内替换，本轮新引擎后这一残余面仍在。
- **改法**：可选加固：从可信锚点（当前卷根或已打开的 cwd 句柄）开始，用 `NtOpenFile(RootDirectory=parent, name, FILE_OPEN_REPARSE_POINT)` 逐段打开并校验每一段不是 reparse point，再进入遍历；短路径解析改成句柄链。**低改动过渡方案（v3 SEC-05）**：进程已提权时，打开顶层目录后用 `GetFinalPathNameByHandleW(VOLUME_NAME_DOS)` 与词法绝对路径比较（大小写不敏感、去 `\\?\`），不一致就拒绝并提示（普通/非提权场景不启用，避免破坏经 junction 合法工作的开发目录）。若暂不做，至少在 README 威胁模型中说明“不防御操作数祖先被替换”，并配合 SEC-1 去掉递归内全路径回退。
- **验收**：若实现句柄链，新增“祖先被换 junction”演练；若仅文档化，需在安全说明中明确边界并评审是否接受。

### SEC-3 [P2] `user_sid()` 未对齐读 UB 仍在（上轮 S-4 遗留）；且未循环查询长度

- **位置**：`src/win.rs:1088-1106`：`let mut buffer = vec![0u8; len as usize];` `get_token_information(token, TOKEN_USER, buffer.as_mut_ptr().cast(), len, &mut len)`；随后 `let sid = unsafe { *buffer.as_ptr().cast::<*mut c_void>() };`。
- **问题**：`Vec<u8>` 的对齐只有 1，`TOKEN_USER` 首字段是指针对齐 8；虽然 Windows 堆实现通常给出足够对齐，但按 Rust 类型系统这是未对齐指针解引用/写入（UB）；`GetTokenInformation` 第一次返回长度后若 token 在第二次调用前变化，返回 `ERROR_INSUFFICIENT_BUFFER` 时未重试。旧报告 S-4 未在 FIX_PLAN 中落卡，代码至今原样。
- **改法**：
  ```rust
  let mut buffer: Vec<u64> = vec![0; (len as usize).div_ceil(8).max(1)];
  let ok = loop {
      let mut got = 0u32;
      let ok = unsafe { get_token_information(token, TOKEN_USER,
          buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut got) };
      if ok != 0 { break true; }
      let err = io::Error::last_os_error();
      if err.raw_os_error() == Some(122) { // ERROR_INSUFFICIENT_BUFFER
          buffer.resize((got as usize).div_ceil(8).max(1), 0);
          continue;
      }
      break false;
  };
  ```
  成功后 `let user = unsafe { &*buffer.as_ptr().cast::<TokenUser>() };`（结构体首字段为 `*mut c_void`），确保对齐；`token` 用 guard/及时 `CloseHandle` 在所有路径关闭。补充单测无法直接测 UB，可用 `align_of_val` 断言缓冲对齐并覆盖两次调用路径。
- **验收**：代码使用对齐 `u64` 缓冲；`cargo miri` 不适用于 FFI，但可人工审查/加结构断言；`--recycle` 文件门控测试仍通过。

### SEC-4 [P2] 回收站 verbose 失败输出绕过 `quote()`，且带中文裸格式化

- **位置**：`src/recycle.rs:240-242, 248-250, 256-258, 263-265`：`eprintln!("  {}：$I 记录没写成功", shown.display());` 等四处直接打印 `shown.display()`，没有 `prog()` 前缀，也没有 `crate::quote(...)`。
- **问题**：只有当 `--recycle -v` 且 `place()` 失败时才触发；但 `shown` 来自用户路径，若名字含控制字符/换行/ESC（在支持这类名字的卷或重定向场景），会绕过 S-6 的统一转义，直接进入终端；同时错误格式与其它路径不一致。严重度中低。
- **改法**：统一走 `eprintln!("{}: cannot remove {}: ...", prog(), quote(&shown.to_string_lossy()), ...)`，或至少 `quote()` 且加 `prog()` 前缀；去掉裸 `{}` 格式化。
- **验收**：`place()` 失败路径（可单测注入不存在 bin 或只读目录）输出含 `$'...'` 转义、无原始 ESC/换行，前缀为程序名；不开启 verbose 时行为不变。

### SEC-5 [P3] `quote()` 不转义 Unicode 格式字符（bidi 等），终端可被视觉欺骗

- **位置**：`src/main.rs:23-51`（仅 `c.is_control()` 走转义；`char::is_control` 只覆盖 Unicode Cc 类别，不含 Cf）。
- **问题**：`U+202A..U+202E`（LRE/RLE/PDF/LRO/RLO）、`U+2066..U+2069`（LRI/RLI/FSI/PDI）、`U+200E/200F` 等格式字符以及 `U+2028/U+2029` 行分隔符不含在 `is_control()` 中，会原样输出；恶意仓库文件名可用 RLO 让错误/询问文案的前后顺序颠倒，伪造“已拒绝/将删除”等显示，属于终端输出欺骗（不是命令执行）。与 S-6 同源但上轮只修了 Cc。
- **改法**：对非可打印/格式字符统一转义：在 `quote` 中对 `c` 增加显式范围（Unicode Cf 的常见区段或所有 `general_category` 非图形字符），用 `\u{202e}` 或复用 `\xNN` 样式（按 UTF-8 字节输出）；保留普通 Unicode 文件名可读性，但转义至少覆盖 bidi 隔离/嵌入/覆盖、零宽与行/段分隔符。新增单测 `quote("a\u{202e}b")` 输出不含原始 U+202E。
- **验收**：单测覆盖 U+202E、U+2066、U+2028；现有 quote 测试保持；普通中文/emoji 文件名仍原样显示在单引号内。

### SEC-6 [P3] 回收站路径检查/改名 TOCTOU 与可预测名字（低风险残留）

- **位置**：`src/recycle.rs:70-120`（`attribute_tag` 检查顶层链接/云占位符后，`tree_size` 与 `place` 仍按路径重新解析）、`recycle.rs:214-267`（`$I`/`$R` 名字由时间/pid/计数生成并先 `exists()` 检查再 `create_new`/`MoveFileExW`）、`recycle.rs:281-308`。
- **问题**：顶层对象在检查后被替换为另一对象/链接时，最坏结果是把替换后的对象移进回收站（可还原，不会删除目标内容）；`$R` 名字冲突的竞态会被 `MoveFileExW(flags=0)` 拒绝且清理 `$I`，不会覆盖已有文件，但会报错。名字随机数非密码学安全，仅防撞名；本地同用户攻击面低，维持 v2 的信息/低危判断。
- **改法（可选）**：用已打开句柄的 `SetFileInformationByHandle(FileRenameInfoEx)` 完成改名并做最终 reparse tag 复核；`free_names` 生成后用一次 `create_new($I)` 作为唯一占位，`$R` 冲突则重试。至少保留现有“失败清理 `$I`、无替换改名”不变量。
- **验收**：不要求本轮必做；若实现，补撞名/并发单测，确保无覆盖、无孤儿 `$I`。

### SEC-7 [P3] `nt_open_relative` 长度校验只在 debug 下生效，release 会 `as u16` 截断（v3 SEC-08）

- **位置**：`src/win.rs:556-558`（`debug_assert!(name.len() * 2 <= u16::MAX as usize); let bytes = (name.len() * 2) as u16;`）。
- **问题**：release 构建没有断言；若传入超过 32,767 个 UTF-16 单元的名字，长度截断后 `UNICODE_STRING.length/maximum_length` 指向另一个更短的前缀名，理论上可能误删/误开别的对象。当前所有调用方的名字来自 `Child.name`（NTFS 单段 ≤255 单元）或固定短名，**现实中不可触发**；属于零成本加固项。
- **改法**：`let bytes = u16::try_from(name.len() * 2).map_err(|_| io::Error::from_raw_os_error(206))?;`（ERROR_FILENAME_EXCED_RANGE）；或将断言改为 release 也执行的错误返回。
- **验收**：单测构造超长 name 断言返回错误且不调用内核；正常用例不受影响。

### SEC-8 [P3，条件性加固] `open_child_dir`/`remove_dir_link` 的 `FILE_OPEN_FOR_BACKUP_INTENT`（v3 SEC-02 降级核验）

- **位置**：`src/win.rs:599-604`（`open_child_dir` 的 `FILE_OPEN_FOR_BACKUP_INTENT`）、`win.rs:632-635`（`remove_dir_link`）；`win.rs:793-807`（顶层 `open_dir_handle` 使用 `CreateFileW` 的 `FILE_FLAG_BACKUP_SEMANTICS`）。
- **问题（代码事实）**：若进程令牌已**启用** `SeBackupPrivilege`/`SeRestorePrivilege`（普通非提权用户默认没有；管理员需显式启用/由备份类程序启用），`FILE_OPEN_FOR_BACKUP_INTENT` 可让访问检查走备份语义，绕过显式 DACL 拒绝 ACE，形成权限放大。
- **核验修正**：v3 将其列为“中，去掉这两处即可”；但顶层 `CreateFileW` 为了拿到目录句柄**必须**带 `FILE_FLAG_BACKUP_SEMANTICS`（Win32→NT 同样对应 backup intent），所以只删子目录两处**未必能完全消除**备份语义，而且原生 `NtOpenFile` 删除/打开子目录是否仍全部成功需实测（普通用户下预期成功）。rrm 自身也不主动启用这两个特权。
- **建议**：列为条件性加固项：先在启用特权的令牌下验证显式 deny ACE 行为，再把 `open_child_dir`/`remove_dir_link` 改为去掉该标志并跑全量测试；若顶层仍无法避免，至少 README 安全说明注明“令牌启用备份/还原特权时不保证遵守 deny ACE”，或增加显式 `--respect-dacl` 行为。不要未经测试直接盲删。
- **验收**：普通用户全部测试通过；特权令牌门控测试显示 deny ACE 被尊重（或文档明确说明边界）。

### 可选加固建议（不计为当前缺陷）

- **`--preserve-root=system`（v3 SEC-06）**：`rrm -rf "$HOME/$X"` 在 `X` 为空时会递归删除整个用户目录（GNU 同样如此，非本工具回归）。可额外提供可选系统目录保护（`%SystemRoot%`、`%ProgramFiles%`、`%ProgramFiles(x86)%`、`%ProgramData%`、`C:\Users`、`%USERPROFILE%` 本身），默认是否开启由维护者决定；先做成显式选项最低风险。
- **README 点名裸 `/` 防护**：`paths::map` 对 `/`、`//`、`///` 直接报错，可阻断 `rm -rf "$EMPTY/"` 这类空变量灾难，建议写入安全说明。
- **CI 供应链（v3 SEC-09）**：见 ENG-4（固定 action 版本/增加 action 校验、MSRV、`--locked`、probe/bench 冒烟）。

---

## 5. 测试、基准与文档工程

### ENG-1 [P1 · 先决] 基准语料、统计方法与可观测性不足：恰好漏掉本轮最差的目录密集场景

- **位置**：`scripts/bench.py:118-159`（语料只有 `many`、`flat`、`ro`、`ro_norm`；命令没有目录密集、深层、`--recycle`、`cmd rd`/Git rm 基线、TTY；`bench()` 只收 `codes` 不校验非零）；`--trials` 默认 2（中位数即两值均值）；无 `RRM_STATS` 计数。
- **问题**：
  - 4,000 目录×2 文件的语料不在脚本里；本轮实测该场景默认相对 `-j 1` 仅快 6.7%，rrm 相对 `cmd rd` 优势从 2 倍降到 1.16×，只看现有 `many` 基准会误以为性能仍充足。
  - `bench()` 不检查 `codes` 是否全 0；删除失败/提前返回可能让耗时变“快”却仍被记录。
  - 没有子进程 CPU 时间（内核+用户）、Defender 状态、系统 CPU 忙碌率、磁盘类型/电源计划；归档漂移达 +49%（见 §1.2），过小 trial 数分辨不出 10% 以内改动（v3 §1 核验同意）；`-j 8` 与默认等价，属冗余用例。
  - 无法从运行结果验证“每个条目几次打开/回退/调速档位/唤醒次数”，优化只能靠猜。
- **改法（整合 v3 PERF-12/ENG-06 与 5.1）**：
  - **可观测性**：新增 `RRM_STATS=1`（默认仅一个分支检查，零侵入）：原子计数 `open_rel/open_full/list_calls/set_disp/fallback_path/notfound/delete_pending/handoff/wakes`，调速窗口输出 `(t, allowed, active, rate, cpu/op)`；退出时打到 stderr。仅测试/基准使用。
  - **语料**：新增 `dirs4000`（4,000×2 或 5,000×1）、`deep`（约 200 层+每层兄弟）、`node_modules` 风格（约 3,000 目录×1–5 文件、深 4–6 层）、`many-operands`（单目录 2,700 文件操作数，命令行长度合规）、`recycle-file` / `recycle-dir-tree`（门控隔离，避免污染真实回收站）、`overlap-roots`（仅正确性，退出码必须 0）。
  - **统计**：`bench()` 任一 `code != 0` 直接失败并打印 stderr；每用例 ≥5 个 trial、A/B 交替跑（A/B/A/B 而非先跑完 A），报告 min/中位/MAD；记录子进程内核+用户 CPU（`GetProcessTimes` via ctypes）、系统忙碌率、Defender 状态、电源计划；语料创建后等约 2 秒再计时，避开新写入文件的实时扫描争用；同轮加入 `cmd /c rd /s /q` 与可选 Git `rm -rf` 基线；`-j 8` 换 `-j 2/4/16` 并加 `RRM_PACE=fixed` 对照；JSON 记录 `git HEAD`、`rrm.exe` SHA-256、Defender 状态、负载；`-v` 分别测 `stdout=NUL` 与真实重定向文件。
  - **系统层诊断**：`fltmc instances -v C:` 查过滤驱动（Defender `WdFilter` 等）；`wpr -start FileIO -start Minifilter` 录一次 `rrm -rf`，WPA 看 IRP 时间归因（v3 PERF-12，尚未在本轮执行）。
  - 在 CI/发布前保留轻量冒烟（`--quick --trials 1` 只检查 `codes` 与宽松阈值，或仅 `codes` 检查，不把噪声当回归）。
- **验收**：`python scripts/bench.py --quick` 覆盖新语料并校验 codes；一次对照运行能显示 dirs4000 的并行退化；`RRM_STATS=1` 能输出文件操作数 CREATE 计数与调速窗口；文档中的性能数字注明环境/噪声口径。

### ENG-2 [P1] 测试缺口（对应当前确认/重点问题）

- **位置**：`tests/` 全部 9 个文件（1,950 行）；`tests/rm_links.rs:73-75` 明确跨卷挂载点未实测；`tests/rm_recycle.rs:10-12` 默认提前返回且只测单文件；`tests/rm_engine.rs` 只断言成功/超时，无性能阈值。
- **缺口清单**：
  1. 非 UTF-16/孤立代理操作数**实际删除**与 `-f` 不静默（FN-1）。
  2. 顺序引擎 `-rv`/`-ri` 深层锁定文件只产生 1 条错误、不重复询问（FN-2）。
  3. 多卷/多根 `--one-file-system`（同卷 junction、跨卷挂载点、不同介质调度）与 `root_volume=None`（FN-3、FN-4）。
  4. `//?/C:/a/...` verbatim 写法（FN-6）与 `//?/C:/a/.` 仍拒绝。
  5. 只读非空目录 `-d` 不修改属性（FN-8）。
  6. `--recycle` 真实目录（不仅是文件）、`$I` 大小/路径、ACL 只读子目录（PF-6/FN-5）、并发撞名（可选）。
  7. 交互提示期间 Ctrl+C 退出 130（FN-7）。
  8. 目录密集/深树性能冒烟与 `RRM_STATS` 计数（PF-1/PF-2/PF-3/PF-7）。
  9. 交互差分：空目录 `-ri` 只问一次（FN-10）、`yeah` 应答（FN-11）、`--interactive=yes/no/none` 别名与非法值文案（FN-12）、`link\`/`link/` 尾斜杠安全行为锁定（FN-13）、拒绝 descend vs 拒绝文件（FN-2）。
  10. 并行 `-v` 的行集合等价（换 `-v` 并行后逐行多重集比对）；TTY 只读交接（PF-5）；bidi/格式字符 `quote` 转义（SEC-5）；`user_sid` 对齐缓冲结构断言（SEC-3）；超长 `nt_open_relative` 错误返回（SEC-7）；重叠/重复根回归（观察项，若实现去重）。
- **改法**：按阶段补测试；对需要多卷/ACL/控制台的用例使用环境变量门控并在 README/CI 说明；纯逻辑（`quote`、去重函数、`reason` 映射、`Walk` 唤醒计数）用单测/属性测试；把本轮探针固化为 `scripts/probe_v4.py`（只操作 `%TEMP%` 自建目录），并让 `scripts/probe.py --check` 进入 CI。
- **验收**：新增用例覆盖上述行为且不依赖管理员（非管理员跳过项明确理由）；`cargo test` 默认通过时间仍可控（耗时较长的微基准不要放进默认测试）。

### ENG-3 [P2] 文档与代码漂移

| 位置 | 文档说法 | 实际 | 建议 |
|---|---|---|---|
| `README.md:23` | 需要 Rust edition 2024，**1.85+** | `Cargo.toml:5` `rust-version = "1.88"`（let-chains 需要 1.88） | 改 1.88+ |
| `README.md:17-18`、`recycle.rs` 模块注释、`cli.rs:30` | 回收站“代价与子树规模基本无关”“一次改名 + 一条 `$I` 记录” | 目录必须先 `tree_size` 全量枚举（O(条目数)）；只有单文件是改名 + 记录 | 改为“不逐个打开文件，但目录需一次只读枚举统计大小”；help 加“目录会先统计大小” |
| `README.md:7` | 当前版本约 430 KB | release 二进制 470,016 B（≈459 KiB） | 更新数字或写“约 470 KB” |
| `README.md:125-126` | 其余错误保留系统原文（例如“文件正被占用”） | raw 32 实际带本地化全文 + `(os error 32)` 后缀；见 FN-9 | 与 FN-9 的映射策略同步更新 |
| `src/purge.rs:4`（模块文档） | 目录列表一次带回属性与大小（`FindFirstFileExW`） | 已改为 `Dir::list()` 的 `NtQueryDirectoryFile` | 更新注释避免误读 |
| `README.md:190-204` | 性能数字/场景 | 数字是旧环境且波动大；缺目录密集/远程卷/`-rv` 对比条件 | 标注环境、样本数与波动范围，把本轮发现的新基准纳入；可增加“系统层诊断/Defender/过滤驱动”说明 |
| `README.md` “与 GNU rm 的差异” / 链接说明 | 未提尾斜杠 junction 差异；未点名裸 `/` 保护 | 实测 `rrm -rf link\` 只删链接（安全），Git rm 会清空目标；裸 `/` 被拒绝可防 `"$EMPTY/"` | 补明确说明并加测试锁定；在安全护栏/README 点名裸 `/` 保护（FN-13） |

- **验收**：文档与实现一致；`cargo doc`/README 校对通过。

### ENG-4 [P3] CI/构建矩阵与供应链

- **位置**：`.github/workflows/ci.yml:1-13`（`actions/checkout@v4`、`dtolnay/rust-toolchain@stable` 浮动标签，未测 MSRV；无 `--locked`；无 probe/bench）；`.cargo/config.toml:1-2`（只有 `x86_64-pc-windows-msvc` 加 `+crt-static`）。
- **问题**：MSRV 声明 1.88 但 CI 只跑最新 stable；`aarch64-pc-windows-msvc`/`*-windows-gnu` 不继承 crt-static（若对外分发多架构需补）；CI 未运行 `scripts/probe.py --check`；浮动 action tag 有供应链风险（低）。
- **改法**：矩阵加 `1.88.0` job 与 `cargo build/test --locked`；跑 `python scripts/probe.py --check`；固定 action 版本/SHA（或使用受信镜像）；Windows runner 可加 `bench.py --quick --trials 1` 只检查退出码的冒烟；多架构需求明确后再补 target 配置。低优先级。
- **验收**：1.88 编译/测试通过；CI 绿灯并包含 probe 检查。

### ENG-5 [P2] 操作数分类与批次控制流分散，建议先重构为单一入口（v3 ENG-04）

- **位置**：`src/main.rs:168-172` 与 `424-428`（`fast` 条件写两遍）、`main.rs:198-203` 与 `430-435`（`Plan` 构造两遍）、`main.rs:126-145`/`257-276`/`303`（同一操作数预检、`fast_dir_root`、`remove_operand` 多次分类）。`Plan` 字段将来若加 `handoff_on_readonly` 等会继续分叉。
- **问题**：这与 PF-3 的重复打开是同一根因：没有单一 `Target` 分类结果；且两份快路径条件容易漂移（例如 PF-5 的 TTY 交接若只改一处会漏）。
- **改法**：引入 `Target { map, abs, native, attrs, tag, kind }`，一次完成映射/绝对化/判型；`needs_prompt`、`fast`、`Plan` 构造集中到一个函数；执行阶段仅消费 `Target` 列表。把它作为 PF-3/PF-5/FN-3 的前置小重构，避免行为改动隐藏在大改里。历史文档归档（v3 ENG-05）可顺带做，不影响正确性。
- **验收**：纯重构 PR 现有 152 测试全绿、`RRM_STATS` 前后 CREATE 计数只降不升；再在其上落功能改动。

---

## 6. 建议实施顺序与门禁

| 阶段 | 项 | 目标/验收 |
|---|---|---|
| **P0：即时止血（0.5–1 天）** | FN-1（路径保留原始 OsString/宽字符 + 测试）；SEC-3（`user_sid` 对齐缓冲 + 重试）；SEC-4（recycle verbose 走 quote）；SEC-5（格式字符转义）；FN-6（`//?/` 护栏）；FN-8（`-d` 不误清只读）；SEC-7（长度 `try_from`）；FN-11/FN-12（`yeah`/别名/文案，低成本对齐）；FN-13（README 差异+测试锁定 `link\` 安全行为）；文档最小修正 | 新测试全绿；`rrm -f` 孤立代理文件被真实删除；`link\` 目标保留且被测试锁定；`cargo test`/clippy 保持干净 |
| **P1：基准与计数先落地（0.5–1 天）** | ENG-1（`RRM_STATS` + bench 增加 dirs4000/node_modules/deep/CPU/strict codes/≥5 trials 交替）；ENG-5（`Target` 单入口重构作为前置）；ENG-2 测试骨架 | 能稳定复现 dirs4000 与 many40 差异；基准失败即报错；`RRM_STATS` 可验证 CREATE/唤醒/调速数据 |
| **P1：目录密集与操作数性能（2–4 天）** | PF-1（scratch 复用，先不做 arena）；PF-2（唤醒计数，去 notify_all）；PF-3（单次判型/打开 + 句柄 Ex，去掉文件操作数重复 CREATE）；PF-4（`across` 按卷/介质，修多根）；FN-3/FN-4（per-root 卷数据 + 跳过标记 + 挂载查询用句柄/长路径） | `dirs4000` 默认相对 `-j 1` 加速显著回升；rrm/cmd 恢复明显优势；文件操作数 CREATE 5/7→1–2；跨卷/多根测试通过 |
| **P2：慢路径与功能对齐（2–4 天）** | PF-5（先优化顺序输出；再做并行 `-v` 与 TTY 只读交接）；PF-6/FN-5（tree_size 只读并行/句柄栈 + 复用缓冲）；FN-2（顺序引擎失败传播 + 拒绝 descend 语义，**不**把拒绝文件设为 blocked）；FN-10（空目录单问）；FN-7（提示可取消）；FN-9（错误码映射/英文文案/多根顺序）；PF-7（懒路径/节点复用） | `-rv` 与 TTY `-r` 显著接近 `-rf`；--recycle 目录树加速且 ACL 场景成功；单锁定文件仅 1 条错误；拒绝 descend 不追问父目录（退出 0）；空目录只问一次；Ctrl+C 可退出 |
| **P3：安全加固与工程（按需）** | SEC-1（移除递归全路径回退/句柄清只读）；SEC-2（根路径句柄链或提权时最终路径比对）；SEC-8（备份语义条件性加固，先测再改）；PF-8（调速对照实验）；PF-9（超大平铺目录流式枚举，可选）；PF-6 中的 arena 第二阶段；ENG-3/4；可选 `--preserve-root=system` | 静态/动态检查通过；安全测试与文档完成；对应基准不退化 |

> v3 的 FUNC-01（多根去重）本轮未复现其“高危”假错误，**不列入阻塞项**；若做多根重构可按观察项顺手加 `FileIdInfo` 去重与回归测试。v3 的 PERF-06（`FILE_DELETE_ON_CLOSE`）仅作为基准实验，不列入默认路线图。

**总门禁**：每个性能 PR 必须带同机同语料改前/改后 `bench.py`（含 CPU 与退出码校验；≥5 次或至少 3 次交替并记录负载）；每个功能/安全 PR 必须带对应失败场景的新测试（交互类用 Git rm 差分锁定）；任何递归路径不得重新引入“全路径回退删除”。

---

## 7. 附录

### A. 本轮复现探针要点

- 非 UTF-16 文件名探针（Rust，临时编译后已删除）：`OsString::from_wide` 构造 `a` + `0xD800` + `b.txt`，`fs::write` 后以 `Command::new(rrm).arg("-f").arg(&file)` 执行；本轮输出见 §1.1。
- `//?/` 探针：`tempfile.mkdtemp` 后用 `os.mkdir("\\\\?\\" + root + "\\...")` 建真实 `...` 目录，再分别 `rrm -rf //?/C:/.../...` 和 `rrm -rf \\?\C:\...\...`。
- 顺序级联探针：`a/b/c/locked.txt` 以 `CreateFileW(share=0)` 独占打开，分别运行 `rrm -rv a` 与 Git `rm -rv a`；同时记录锁文件错误文案。
- 交互/行为探针：`-ri` 空目录与非空目录喂固定 stdin（`y n y`）、`-i` 喂 `yeah`、`--interactive=yes/no/none`、`rrm ''`、Git rm 接受别名情况；`%TEMP%` 内建 junction `link → target` 后分别对 `rrm/Git rm` 执行 `-rf link\`（所有删除均限于自建沙盒）。
- 微基准：Python `ThreadPoolExecutor` 创建 3 种 8,000 文件语料，`subprocess.run` 计时 2 次取中位；每轮删除后清理；仅操作 `%TEMP%` 自建目录。

### B. 主要位置索引

| 位置 | 关联 | 摘要 |
|---|---|---|
| `src/win.rs:652-656, 709-719` | PF-1 | 每目录 64 KiB 清零缓冲；每条目 `Box<[u16]>` 分配 |
| `src/purge.rs:390-418, 629-641, 811-819` | PF-2 | `notify_all` 惊群 / 重复唤醒 |
| `src/main.rs:126-145, 174-246, 257-276, 303-356` | PF-3 | 操作数重复判型/打开，5–7 次 CREATE；顶层旧 `DeleteFileW` |
| `src/purge.rs:327-335, 405, 431` / `src/win.rs:1013-1077` | PF-4, FN-3 | `across`/`root_volume` 只看首根；非固定/非 SSD 全部排除目录并行 |
| `src/main.rs:168-172, 424-463, 505-526` / `src/purge.rs:836-989` | PF-5 | `-v`/TTY `-r` 单线程 + 逐条显示分配 |
| `src/win.rs:863-892` / `src/recycle.rs:99-120` | PF-6, FN-5 | tree_size 单线程/句柄扇出/带 DELETE 打开子目录 |
| `src/purge.rs:164-179, 464-472, 613-624` | PF-7 | 每目录预拼 PathBuf；nodes 只增不减 |
| `src/purge.rs:340, 786-820, 1028-1033` | PF-8 | 调速冷启动 1 档 + 250 ms 窗口 |
| `src/paths.rs:125-224` | FN-1 | lossy `text` 构造 PathBuf；孤立代理路径丢失 |
| `src/purge.rs:827-888, 890-988` | FN-2 | 顺序引擎无失败传播，祖先级联报错 |
| `src/purge.rs:560-573, 945-957` / `src/win.rs:979-1011` | FN-4 | 跳过挂载点未标记失败；`plain` 路径查目标卷 fail-open |
| `src/main.rs:282, 626-648` / `src/paths.rs:135-138` | FN-6 | `//?/` verbatim 被归一化分支误拒 |
| `src/win.rs:1413-1427` / `src/main.rs:600-611` | FN-7 | 交互提示阻塞读不响应取消 |
| `src/main.rs:391-402` / `src/purge.rs:99-127` | FN-8 | `-d` 非空只读目录先清只读属性 |
| `src/main.rs:589-597` | FN-9 | 错误映射不全，raw 32 带本地化与 `(os error N)` |
| `src/purge.rs:129-136, 657-663, 725-741, 974-980` | SEC-1 | 递归全路径回退残留 |
| `src/win.rs:793-839` / `main.rs:302` | SEC-2 | 顶层根路径完整路径打开，祖先级 TOCTOU |
| `src/win.rs:1088-1106` | SEC-3 | `Vec<u8>` 承载 TOKEN_USER 未对齐读 UB + 未重试长度 |
| `src/recycle.rs:240-265` | SEC-4 | verbose 失败输出未走 `quote()` |
| `src/main.rs:23-51` | SEC-5 | `quote()` 未转义 Unicode Cf/行分隔符 |
| `src/recycle.rs:70-120, 214-308` | SEC-6 | 回收站路径 TOCTOU/可预测名字残留（低） |
| `src/win.rs:556-558` | SEC-7 | `nt_open_relative` 仅 debug 断言长度，release `as u16` 截断 |
| `src/win.rs:599-604, 632-635, 793-807` | SEC-8 | `FILE_OPEN_FOR_BACKUP_INTENT` 条件性权限放大（需实测再改） |
| `src/win.rs:652-731` / `src/purge.rs:533-608` | PF-9 | 超大平铺目录整表枚举（内存/首删延迟） |
| `src/main.rs:412-419, 497-503` / `src/purge.rs:893-895` | FN-10 | `-i` 空目录被问两次 descend+remove |
| `src/main.rs:600-611` | FN-11 | 交互只认 `y`/`yes`，不认 `yeah` |
| `src/cli.rs:175-209` | FN-12 | `--interactive` 缺 `yes/no/none` 别名；非法值文案不同 |
| `src/win.rs:494-533` / `tests/rm_links.rs` | FN-13 | 尾斜杠 junction 只删链接（安全）；Git rm 会清目标，需文档+测试锁定 |
| `src/main.rs:126-145, 168-172, 198-203, 257-276, 303, 424-435` | ENG-5 | 操作数分类/`fast` 条件/`Plan` 构造分散，待 `Target` 单入口重构 |
| `scripts/bench.py:118-159` / `.github/workflows/ci.yml` | ENG-1, ENG-4 | 语料/统计盲区；CI 未测 MSRV/探针/基准冒烟 |

### C. 本轮工作说明

- 未修改 `src/`、`tests/`、`scripts/`、`Cargo.toml`、`.cargo/config.toml`、CI 或既有文档；只新增/更新本报告文件。
- 临时探针文件与 `%TEMP%` 自建语料均已清理（包括通过 `cmd rmdir` 清理 junction）。
- 已有 `REVIEW_REPORT.md`、`FIX_PLAN.md` 保持原样；目录中其他未跟踪文件 `REVIEW_REPORT_v3.md`、`docs/rrm_bench_history.svg` 不是本次审查产生的原始产物，本次仅只读核验 v3 内容并整合到本报告，**未改动 v3 文件**。

### D. v3 逐条核验与整合对照表

> 规则：v3 未实测的估算/推断只在其符合代码事实时作为“建议/实验/观察项”采纳，不当作已确认缺陷；实测推翻的断言明确纠正。

| v3 编号 | 核验结论 | 依据/修正 | 本报告位置 |
|---|---|---|---|
| PERF-01 TTY `-r` 单线程 | **采纳** | 代码条件属实；v3 的收益倍数只是以 `-j 1` 代理估算，未在 TTY 实测 | PF-5 |
| PERF-02 `-v` 单线程 | **采纳** | 归档 `-rv`≈`-j 1` 属实（13:07 归档 6,213≈5,968 ms） | PF-5 |
| PERF-03 文件操作数多次打开 | **采纳** | 静态计数一致（默认 5 次；目录批次后 7 次；非递归 2 次） | PF-3、ENG-5 |
| PERF-04 高延迟卷被排除目录并行 | **采纳** | `is_solid` 对 UNC/WSL/可移动/未知卷返回 false；并补充多根只看首根 | PF-4、FN-3 |
| PERF-05 调速冷启动 | **采纳（收益未证实）** | “1.25 s/45%”为推断，需 `RRM_PACE` 对照 | PF-8 |
| PERF-06 `FILE_DELETE_ON_CLOSE` | **采纳为实验** | 只能 A/B，需保证 share-delete 测试不回归 | §2.3 |
| PERF-07 `tree_size` 单线程/句柄/ DELETE | **采纳并补充** | 另补充 ACL 只读子目录误报（功能问题） | PF-6、FN-5 |
| PERF-08 `notify_all` 惊群 | **采纳** | 代码属实；v3 “1–3%”估计不采纳为事实 | PF-2 |
| PERF-09 64 KiB 分配/每条目堆分配 | **采纳；影响估计不采信** | 机制属实；v3 “<0.5%–2%”无测量，与本轮 dirs4000 相对退化矛盾，按 PF-1 实测方向论证 | PF-1 |
| PERF-10 Node 预拼路径/只增不减 | **采纳** | 代码属实 | PF-7 |
| PERF-11 超大平铺目录整表枚举 | **采纳（低优先）** | 代码属实，收益需实测 | PF-9 |
| PERF-12 过滤驱动/系统层诊断 | **采纳为诊断建议** | 归档数据与高负载漂移一致；但“最大杠杆在代码之外”不能普适（dirs4000 有用户态空间） | §1.4、ENG-1 |
| FUNC-01 多根重叠/重复假错误（“高”） | **不采纳为已确认缺陷** | 本轮 11 次实测（小树/380/3,100 文件）全部退出 0 无错误；保留理论观察与防御性去重建议 | 观察项 |
| FUNC-02 顺序引擎不传失败 | **部分采纳 + 修正** | 级联报错与拒绝 descend 后追问父目录**实测成立**；“拒绝文件后 GNU 不再问/退出 0”被 Git rm 实测**证伪**（Git rm 仍问父目录并失败退出 1） | FN-2 |
| FUNC-03 空目录 `-i` 双问 | **采纳** | 实测 rrm 问 2 次、Git rm 问 1 次 | FN-10 |
| FUNC-04 `--one-file-system` 跳过父目录多报错 | **部分采纳** | 代码路径会多报父目录 `Directory not empty`；GNU 退出码（v3 称 1）本轮未跨卷实测，待门控差分 | FN-4 |
| FUNC-05 错误文案映射/语言混杂 | **采纳（部分示例实测）** | raw 32、空操作数中文实测确认；补全映射代码建议采纳，具体映射表需差分锁定 | FN-9 |
| FUNC-06 交互应答只认 y/yes | **采纳** | 实测 `yeah` Git rm 删除、rrm 保留 | FN-11 |
| FUNC-07 `--interactive` 别名/报错文案 | **采纳** | 实测 Git rm 接受 yes/no/none、rrm 拒绝；`--preserve-root` 文案已核对 rrm 侧 | FN-12 |
| FUNC-08 多根批次错误顺序 | **采纳（低）** | 代码按路径排序属实；与 GNU 顺序差异未逐字比对 | FN-9 |
| FUNC-09 尾斜杠链接差异 | **采纳并修正细节** | 实测 rrm 保留目标删链接；Git rm 删除目标内容且 junction 仍在、退出 0（非 v3 所说 rmdir 失败） | FN-13 |
| SEC-01 `user_sid` 未对齐 UB | **采纳** | 代码属实，旧 S-4 从未落卡；补充 `ERROR_INSUFFICIENT_BUFFER` 重试 | SEC-3 |
| SEC-02 `FILE_OPEN_FOR_BACKUP_INTENT` | **降级为条件性加固** | 风险成立但需令牌已启用备份/还原特权；顶层 `CreateFileW` 的 `BACKUP_SEMANTICS` 必须保留，单删两处未必消除且需实测 | SEC-8 |
| SEC-03 `quote()` 缺 Unicode Cf | **采纳** | 代码只判 `is_control()`（Cc）属实 | SEC-5 |
| SEC-04 回收站 verbose 绕过 `quote()` | **采纳** | 代码属实 | SEC-4 |
| SEC-05 提权中间路径 TOCTOU | **采纳** | 与 SEC-2 同一问题；采纳其“提权时比较最终路径”的低改动方案（仅作过渡） | SEC-2 |
| SEC-06 `--preserve-root` 只保护卷根 | **采纳为可选建议** | 非缺陷，GNU 同行为；列为 `--preserve-root=system` 可选加固 | §4 可选加固 |
| SEC-07 `tree_size` 句柄/共享冲突 | **采纳并合并** | 与 PF-6/FN-5 同源 | PF-6、FN-5 |
| SEC-08 `nt_open_relative` debug 断言 | **采纳（低）** | 代码属实，现实输入 ≤255 单元不可触发 | SEC-7 |
| SEC-09 CI 浮动标签/供应链 | **采纳（低）** | 与 ENG-4 合并 | ENG-4 |
| ENG-01 文档漂移 | **采纳** | MSRV/430KB/`FindFirstFileExW` 注释/性能环境均属实 | ENG-3 |
| ENG-02 测试缺口 | **采纳并扩充** | 补充本轮新确认用例；FUNC-01 重叠根不作阻塞项 | ENG-2 |
| ENG-03 CI 改进 | **采纳** | 并入 ENG-4 | ENG-4 |
| ENG-04 操作数分类逻辑分散 | **采纳** | 与 PF-3 同根因，列前置重构 | ENG-5、PF-3 |
| ENG-05 历史文档归档 | **采纳为可选** | 不影响正确性 | 观察项、ENG-5 |
| ENG-06 `RRM_STATS` + 基准增强 | **采纳并扩充** | 作为先决任务；补齐 dirs4000/node_modules/CPU/严格退出码等 | ENG-1 |

**v3 中未采纳的结论要点**：① 多根重叠“高危虚假报错”证据不足（11 次未复现）；② “拒绝文件后 GNU 不再追问祖先/退出 0”与实测相反；③ `list()` 64 KiB 影响“<0.5%–2%”与“下一轮收益不在引擎内部”与本轮目录密集实测不一致；④ v3 性能 8.5 分偏乐观，本报告维持 8.2。

---

*报告完。*
