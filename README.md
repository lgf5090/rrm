# rrm

`rm` 相容的 Windows 删除工具：命令行语义对齐 Git Bash 里的 GNU `rm`，删除引擎移植自
[Arke](https://github.com/Koimsurai/Arke)（AGPL-3.0-only），另外提供“移入回收站”的快路径。

单文件、无第三方依赖、离线可编译；`.cargo/config.toml` 启用 `+crt-static` 静态链接 C 运行时，
不依赖 VC++ 运行库（`VCRUNTIME140.dll`）。当前版本约 470 KB。

## 为什么快

- **永久删除**：自己遍历目录树，目录列表一次带回属性、大小与重解析 tag（不对每个条目
  `stat`）；大文件夹的文件按自适应分片（16–256 个一份）分给多个线程、共用同一个父目录句柄；
  每个文件夹只是计数，最后一个删完的人用目录自己的句柄把父目录删掉，不递归、多深都不爆栈。
  线程数按“吞吐 + 每次删除的 CPU 成本”自适应：加线程只换来一点墙钟、CPU 却明显变贵时
  （被文件系统/实时杀软串行化了）自动退回。
- **回收站**：Windows 的回收站本质上是同一卷上的一次改名
  （`X:\dir\f` → `X:\$Recycle.Bin\<SID>\$R<随机><扩展名>` + 一条 `$I` 记录），
  这条路径**不逐个打开文件**；单个文件是 O(1) 改名，目录则需先做一次只读全量枚举来统计
  `$I` 里的大小（耗时随条目数增长，但仍比 `IFileOperation` 逐文件过引擎/杀软快得多）。

## 构建与安装

需要 Rust（edition 2024，1.88+）。

```bash
cargo build --release
# 产物：target/release/rrm.exe
```

把 `rrm.exe` 放进 `PATH` 下的任意目录即可；也可以复制/改名为 `rm.exe` 当作 `rm` 用
（见“与 GNU rm 的差异”）。

## 用法

```text
rrm [选项]... 文件...
```

```bash
rrm -rf build/                 # 永久删除目录树
rrm -rf --recycle old/         # 移入回收站（快路径）
rrm -i file.txt                # 逐项确认
rrm -I -r node_modules         # 一次确认后递归删除
rrm -d empty-dir               # 只删空目录
rrm -v -f a.txt b.txt          # 显示删了什么
rrm -j 1 -rf node_modules      # 最低 CPU（单线程）
rrm -- -weird-name             # "--" 之后的都当作路径
```

### 选项

| 选项 | 说明 |
|---|---|
| `-f, --force` | 忽略不存在的文件与参数，从不询问 |
| `-i` | 每次删除之前都询问 |
| `-I` | 删除超过三个文件、或递归删除之前询问一次 |
| `--interactive[=WHEN]` | `never`、`once`（等于 `-I`）、`always`（等于 `-i`）；不带 `WHEN` 时等于 `always` |
| `--one-file-system` | 递归时跳过挂载到其他卷的目录挂载点（提示并保留；同卷 junction/符号链接只删链接本身） |
| `--preserve-root[=all]` | 不删除卷根（默认）；`=all` 时也拒绝挂载点目录 |
| `--no-preserve-root` | 不特殊对待卷根 |
| `-d, --dir` | 删除空目录 |
| `-r, -R, --recursive` | 递归删除目录及其内容 |
| `-v, --verbose` | 说明正在做什么 |
| `-h, --help` | 显示帮助并退出 |
| `--version` | 显示版本并退出 |

rrm 扩展：

| 选项 | 说明 |
|---|---|
| `--recycle` | 不永久删除，改为移入回收站（目录需配合 `-r`） |
| `-j, --threads=N` | 递归删除的线程上限（1–32，默认 8，不超过核数；自适应会在此基础上降低） |
| `-q, --quiet` | 不显示进度行 |
| `--nice` | 让出 CPU/IO 优先级（后台模式）；默认不启用 |

短选项可以组合（`-rf`、`-rv`），选项与操作数可以任意穿插，`--` 之后一律当作路径。

## 路径写法

三种写法都支持，输出（`-v`、错误信息）会按你输入的那种风格回显。

| 来源 | 写法 | 映射到 |
|---|---|---|
| Windows | `C:\dir\x`、`C:/dir/x` | 原样 |
| Windows | `\\server\share\x`、`\\?\C:\x` | 原样（UNC / 长路径） |
| Git Bash | `/c/dir/x`、`/cygdrive/c/dir/x` | `C:\dir\x` |
| WSL | `/mnt/c/dir/x` | `C:\dir\x` |
| WSL | `/home/u/x`、`/tmp/x` | `\\wsl.localhost\<默认发行版>\home\u\x` |
| WSL | `\\wsl.localhost\Ubuntu\home\u\x` | 原样（UNC） |
| 任意 | 相对路径 | 相对当前目录 |

- `/home/...` 这类绝对 POSIX 路径只在**默认 WSL 发行版里确实存在**时才这样映射；
  可以用环境变量 `RRM_WSL_DISTRO=Ubuntu` 指定发行版（发行版名须非空、不是 `.`/`..`、
  不含 `\ / :`，非法值会被忽略并告警）。映射不了会报错并提示写法，不会去猜一个盘符。
- 在 Git Bash（环境变量 `MSYSTEM` 存在）里，裸 POSIX 路径默认**不再探测 WSL**，直接报错
  并提示写成 `/c/...` 或用 `cygpath -w` 转换；确实要映射 WSL 路径时显式设置
  `RRM_WSL_DISTRO` 即可。
- 与 `rm` 一样，`~` 由 shell 展开，rrm 自己不展开。

## 行为细节

### 询问

- `-i`：每个条目都问，递归时还会先问 `descend into directory 'x'?`。
- `-I`：只在“参数超过 3 个”或“递归”时问一次
  （`remove 3 arguments?` / `remove 1 argument recursively?`）；拒绝则一个都不删，退出码 0。
- **未加 `-f` 时的只读项**：只有 stdin 是终端时才会问
  `remove write-protected regular file 'x'?`；脚本里（stdin 不是终端）直接删，与 GNU rm 一致。
- `-f` 与 `-i` 同时出现时，后面的生效（`-if` 不问，`-fi` 问）。
- 读取 stdin 时 EOF 视为“不”。

### 输出

```text
removed 'a.txt'                 # -v，文件/链接
removed directory 'build'       # -v，目录
recycled 'old'                  # -v，--recycle
rrm: cannot remove 'x': No such file or directory
rrm: cannot remove 'x': Is a directory
rrm: cannot remove 'x': Directory not empty
rrm: refusing to remove '.' or '..' directory: skipping '.'
rrm: it is dangerous to operate recursively on 'C:\'
```

常见的 Win32 错误会翻译成 rm 的措辞（`No such file or directory`、`Permission denied`、
`Device or resource busy`、`Directory not empty`、`File name too long`、`Not a directory` 等），
其余保留系统原文并去掉 Rust 的 `(os error N)` 后缀。
路径映射与回收站失败原因默认输出英文（便于和 `rm` 对比及脚本处理）；设置环境变量
`RRM_LANG=zh`（或 `zh-CN` 等）可切回中文文案。
输出里的名字若含控制字符、单引号或 Unicode 格式字符（bidi 覆盖/隔离、零宽、行分隔符等），
会转义成 `$'...'` 形式（如 `$'a\nb'`、`$'a\xe2\x80\xaeb'`），避免终端注入/欺骗；
普通名字仍是 `'name'`。错误与提示前缀取 `argv[0]` 的文件名（把程序改名为 `rm.exe` 时显示 `rm:`）。

### 退出状态

| 码 | 含义 |
|---|---|
| 0 | 全部成功（含 `-f` 忽略的不存在文件、被拒绝的询问） |
| 1 | 有文件无法删除、参数不合法、拒绝了 `.` / `..` / 卷根 |
| 130 | 按 Ctrl+C 中断（已删的保留，后续不再处理） |

### 安全护栏

- `rm -r .`、`rm -r ..`、`rm -r a/.` 一律拒绝（按**操作数原文**判断，不做规范化）。
- `--preserve-root`（默认）：递归操作卷根（`C:\`）会被拒绝，需显式 `--no-preserve-root`；
  `--preserve-root=all` 时连挂载到其他卷的目录挂载点也一并拒绝。
- 链接、junction、挂载点只删链接本身，从不跟随（即使写成 `link\` 或 `link/`）；`--one-file-system` 时跳过挂到其他卷的挂载点（同卷 junction/目录符号链接照常只删链接）。
- 裸 `/`（以及 `//`、`///`）不会被猜成 WSL/Git Bash 根目录而是报错，降低 `rm -rf "$EMPTY/"` 一类空变量事故的风险。
- 路径统一转成 `\\?\` 形式再操作：超过 260 字符的长路径、行尾点/空格、`con`、`nul`
  这类名字都能处理。
- 威胁模型边界：树内条目全部用父句柄相对打开并复核重解析点；但操作数本身的**祖先路径**
  仍按普通 Win32 路径解析——若提权/共享目录中普通用户可替换某个祖先目录为 junction，
  应在受信目录中运行或先修正父目录 ACL（完整句柄链加固见审查报告）。
- 子目录相对打开/删链接不再申请 `FILE_OPEN_FOR_BACKUP_INTENT`；顶层 `CreateFileW` 仍必须
  带 `FILE_FLAG_BACKUP_SEMANTICS` 才能打开目录。若进程令牌已启用 `SeBackupPrivilege`/
  `SeRestorePrivilege`（备份类服务），Windows 的备份语义可能绕过显式 deny ACE；普通登录
  令牌默认不具备该组合。

## 回收站模式（`--recycle`）

```bash
rrm --recycle -r old/      # 整棵目录树一次改名进回收站
rrm --recycle -v f.txt
```

还原与平时一样：在资源管理器里右键“还原”，或打开回收站操作。

只有在“与 Windows 行为等价”时才走快路径，否则**该路径不会被动**，并说明原因
（绝不偷偷改成永久删除）：

- 本地固定 NTFS 卷（ReFS/Dev Drive 上的回收站行为尚未验证，暂不走快路径）；
- 当前用户的回收站文件夹已存在（至少删过一次东西让 Windows 建好它），
  且确实属于本人 / SYSTEM / Administrators、不是链接；
- 回收站里已有的 `$I` 记录都是版本 2（最多抽查 64 条）；
- 没有组策略禁用回收站或给它设上限；
- 该盘没有设置“不移动到回收站”（`NukeOnDelete`）；
- 单项不超过该盘回收站的 `MaxCapacity`；
- 不是链接或云占位符（OneDrive 之类交给资源管理器）；
- 改名成功（文件被占用会失败并报错，不会留下半条记录）。

已知取舍：没有实现“回收站超限时删除最旧项腾空间”，批次可能让回收站略微超过上限；
不满足条件时也不会回退到 `IFileOperation`，只报告原因。仅顶层条目检查链接/云占位符，
子树内按同卷整体改名处理（与资源管理器移动文件夹一致）。

## 性能与 CPU

- 删文件用“父目录句柄 + 名字”：目录只打开一次，之后每个条目只给最后一段名字
  （`NtOpenFile` 的 `RootDirectory` + `FileDispositionInformationEx`），不再把完整路径
  从盘符开始重新解析；目录枚举走同一个句柄（`NtQueryDirectoryFile`），子目录由父句柄按名字
  打开、最后用句柄删除；老文件系统不支持 Ex 或只读失败时，在同一句柄上清掉只读属性再重试，
  递归删除不再退回完整路径（避免祖先被替换成链接时跟随）。
- 默认 8 个线程上限（不超过核数），按 ≥250 ms 的窗口做非对称爬山：只要比见过的最好吞吐再快一点
  就加一档；连续两窗都没变快，才退回最好的档位；定住后每 8 个窗口允许 +1 试探一次。
  每次删除的 CPU 成本涨过 2 倍时不再加（实测 4 线程约 1.4×、8 线程约 1.9×）。
- 远程卷（UNC、`\\wsl.localhost`、映射网络盘）往返延迟高：文件分片/启动并行的阈值从 64 降到 16，
  小目录也尽早交给线程；`-j 1` 仍是硬单线程。
- `-j 1` 是硬单核，CPU 最低；`-j 8` 只是把上限抬高，实际并发仍受上面规则约束。
- 大量顶层文件操作数（如 `rrm -f *.o`、`xargs rrm -f`）在无询问、无 `-v` 时按窗口并行分类并删除：
  每个文件仍是“一次打开同时判型并删除”，同时保持 `-j 1` 串行与错误信息按操作数顺序输出。
- 递归删除时只有 `-i` 全程走顺序遍历询问；未加 `-f` 且 stdin 是终端时先走并行引擎，
  遇到第一个只读项再交回顺序引擎逐项询问（已删的保留）；脚本里 stdin 不是终端时
  `rrm -r` 与 `rrm -rf` 一样直接并行。
- `-v` 在无需询问时同样走并行引擎（记录成功删除的条目，结束后统一输出）；输出行集合与 GNU 一致，
  但跨目录/文件行顺序是完成顺序，不保证与 GNU 的 DFS 顺序逐行相同。
- 树内条目在遍历期间已经消失（`NotFound`）一律静默忽略，与 GNU 递归删除习惯一致。
- 超大平铺目录（默认超过 8192 条）边枚举边分批删除，避免整目录条目与名字同时驻留内存。
- 进度行只在 stderr 是终端且没加 `-q` 时出现。

参考数字（本机 i7-10875H + NVMe SSD，实时保护关闭；两组语料各自交替跑两次）：

| 场景 | 墙钟 | CPU |
|---|---|---|
| 2 万文件/1 目录，`rrm -rf`（默认） | 11.6 ~ 13.2 s | 18 ~ 20 s |
| 2 万文件/1 目录，`cmd rd /s /q` | 13.0 ~ 13.6 s | 12 ~ 13 s |
| 2 万文件/1 目录，`rrm -rf -j 1` | 14.2 ~ 16.0 s | 13 ~ 15 s |
| 1 万文件/25 目录，`rrm -rf`（默认） | 6.1 ~ 6.3 s | 8.9 ~ 10.3 s |
| 1 万文件/25 目录，`cmd rd /s /q` | 6.1 ~ 6.6 s | 5.8 ~ 6.3 s |
| 2 万文件/20 目录，`--recycle` | 约 1 s | 主要是 Windows 重算回收站 ACL |
| 2 万文件/20 目录，回收站引擎（`SHFileOperation`） | 约 14 s | |

读法：NTFS 的删除本身偏向卷级串行（MFT 位图、`$LogFile` 都要更新），线程能换回来的
墙钟只有几个百分点，代价是 CPU。要绝对快就用默认；想省电、或者不想和前台程序抢 CPU，
就用 `-j 1`（它比 `cmd rd` 慢一成左右）。

## 与 GNU rm 的差异

- 默认**永久删除**，与 `rm` 一致；回收站是额外开关 `--recycle`。
- 多了 `-h`（`rm` 只有 `--help`）、`-j`、`-q`、`--recycle`。
- `--one-file-system` 递归时跳过挂到其他卷的目录挂载点（提示并保留）；同卷 junction/目录符号链接照常只删链接。
- 写成 `link\` / `link/` 的目录链接或 junction：GNU `rm` 在 Windows 上会沿尾斜杠进入并清空目标，rrm 始终只删除链接本身（更安全，不跟随重解析点）。
- 不实现 `--help` 的 info/man 页跳转；帮助直接打印。
- 不实现 `--verbose` 之外的进度条、不实现 `--interactive=once` 的本地化文案。
- 询问的肯定回答按 GNU `rpmatch` 口径接受以 `y` / `Y` 开头的回答（如 `y`、`yes`、`yeah`），不读取 locale 的 yesexpr。

## 测试

```bash
cargo test                 # 单元测试 + 8 个集成测试套件
cargo test --release       # 同上（release 下 panic=abort，失败用例会留下沙盒）
cargo clippy --all-targets -- -D warnings
```

集成测试覆盖：

| 文件 | 内容 |
|---|---|
| `tests/rm_basic.rs` | 基本删除、`-f`、目录、`-d`、只读文件、多操作数部分失败 |
| `tests/rm_interactive.rs` | `-i` / `-I` / `--interactive` / EOF / `-f` 与 `-i` 顺序 |
| `tests/rm_links.rs` | junction 只删链接、悬空链接、`--one-file-system` |
| `tests/rm_paths.rs` | Windows / Git Bash / WSL 写法、长路径、行尾点/空格、Unicode、`--` |
| `tests/rm_guards.rs` | `.` / `..` / `a/.`、卷根、无参数、未知选项 |
| `tests/rm_recycle.rs` | 真实 `--recycle` 移入回收站并核对 v2 `$I` 记录（`RRM_TEST_RECYCLE=1` 才跑） |
| `tests/rm_engine.rs` | 大目录、300 个子目录、200 层深路径（带超时防死锁）、被占用文件 |
| `tests/rm_diff_gitbash.rs` | 与 `C:\Program Files\Git\usr\bin\rm.exe` 同树同命令对比退出码、剩余文件、错误类别 |

找不到 Git 的 `rm` 时，差分那组自动跳过。卷根护栏的真实删除测试默认跳过，
需要时用 `RRM_TEST_ROOT=1` 打开；真实回收站测试默认跳过，需要时用
`RRM_TEST_RECYCLE=1 cargo test --test rm_recycle` 打开（会往当前用户回收站真放一个文件）。

`RRM_TEST_TTY=1` 可在管道 stdin 下模拟交互终端（测试 TTY 只读交接/只读询问）。

## 基准与可观测性

```bash
cargo build --release
python scripts/bench.py --quick --trials 3
python scripts/bench.py --quick --only operands --ab-exe C:/old/rrm.exe --stats
RRM_STATS=1 target/release/rrm.exe -rf some_dir
```

`bench.py` 覆盖 many/flat/只读、目录密集 `dirs`、`node_modules` 风格、深层树、大量
文件操作数与（`RRM_BENCH_RECYCLE=1` 门控的）`--recycle`；每次计时前重建语料，任一
退出码非 0 立即失败；记录中位数/min/MAD、子进程 CPU、Defender 实时保护状态、电源计划、
采样系统 CPU 忙碌率与 git HEAD/二进制 SHA-256。`--baseline` 对比旧 JSON，`--ab-exe`
让当前构建与旧二进制在同一次运行里 A/B 交替（输出 `delta_pct`），`--stats` 把
`RRM_STATS=1` 计数器写入结果 JSON（`open_full/open_rel/list_calls/set_disp/fallback_path/
notfound/delete_pending/handoff` 与调速窗口 `pace t_ms=... allowed=... active=...`）。
设置 `RRM_PACE=fixed` 可关闭自适应调速、固定使用 `-j` 上限，作为对照实验用。

## 许可

删除引擎与回收站实现移植自 [Arke](https://github.com/Koimsurai/Arke)，其许可为
**AGPL-3.0-only**；本工具作为衍生作品同样按 AGPL-3.0-only 发布。自己使用没有额外义务；
对外分发（包括作为网络服务提供）需要一并提供源码。
