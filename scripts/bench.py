#!/usr/bin/env python3
"""rrm 基准脚本：重建语料 -> 计时 -> 中位数/MAD -> JSON + Markdown。

只清理 %TEMP%/rrm-bench-work 下自建的语料目录。用法：
  python scripts/bench.py --quick
  python scripts/bench.py --trials 5 --baseline bench-results/<old>.json
  python scripts/bench.py --trials 5 --ab-exe C:/old/rrm.exe --stats

约定：
- 任一被测命令退出码非 0 立即失败（避免把失败/提前返回误记成“更快”）。
- 每个用例默认 3 次，记录中位数、最小值、MAD（中位绝对偏差）与子进程 CPU 时间。
- 除 many/flat/只读外，包含目录密集 dirs、node_modules 风格、深层树、大量文件操作数，
  以及 `--recycle`（需 RRM_BENCH_RECYCLE=1 门控，避免污染回收站）。
- `--ab-exe` 让当前构建与旧二进制在同一次运行里 A/B 交替（每次计时前重建语料），
  输出 delta_pct；`--stats` 打开 RRM_STATS=1 并记录 stderr 的 stats 行。
- 每次运行记录 Defender 实时保护、活动电源计划与采样系统 CPU 忙碌率，便于解释漂移。
"""
import argparse
import ctypes
import datetime
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RRM = os.path.join(ROOT, "target", "release", "rrm.exe")
WORK = os.path.join(os.environ.get("TEMP", os.environ.get("TMP", ".")), "rrm-bench-work")
GIT_RM = r"C:\Program Files\Git\usr\bin\rm.exe"

if os.name == "nt":
    from ctypes import wintypes

    class _FILETIME(ctypes.Structure):
        _fields_ = [("low", wintypes.DWORD), ("high", wintypes.DWORD)]

    _k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _k32.OpenProcess.restype = wintypes.HANDLE
    _k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    _k32.GetProcessTimes.argtypes = [
        wintypes.HANDLE,
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
    ]
    _k32.GetProcessTimes.restype = wintypes.BOOL
    _k32.GetSystemTimes.argtypes = [
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
    ]
    _k32.GetSystemTimes.restype = wintypes.BOOL
    _k32.CloseHandle.argtypes = [wintypes.HANDLE]
    _k32.CloseHandle.restype = wintypes.BOOL


def force_rm(path):
    if not os.path.exists(path):
        return
    for dp, dns, fns in os.walk(path, topdown=False):
        for fn in fns:
            p = os.path.join(dp, fn)
            try:
                os.chmod(p, 0o666)
                os.remove(p)
            except OSError:
                pass
        for dn in dns:
            p = os.path.join(dp, dn)
            try:
                os.chmod(p, 0o777)
                os.rmdir(p)
            except OSError:
                pass
    try:
        os.chmod(path, 0o777)
        os.rmdir(path)
    except OSError:
        pass


WORKERS = min(8, os.cpu_count() or 4)


def write_one(job):
    dp, f, readonly = job
    fp = os.path.join(dp, "f%05d.txt" % f)
    with open(fp, "wb") as fh:
        fh.write(b"x")
    if readonly:
        os.chmod(fp, 0o444)


def write_file_job(job):
    fp, payload = job
    with open(fp, "wb") as fh:
        fh.write(payload)


def make_tree(base, dirs, per, readonly=False):
    # 逐文件 Python 创建在开启实时扫描的机器上约 4 ms/个；并行创建只影响
    # 不计时的语料准备阶段（rrm 计时仍只包 subprocess 子进程生命周期）。
    paths = []
    for d in range(dirs):
        dp = os.path.join(base, "d%04d" % d)
        os.makedirs(dp, exist_ok=True)
        paths.append(dp)
    jobs = ((paths[d], f, readonly) for d in range(dirs) for f in range(per))
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        for _ in pool.map(write_one, jobs):
            pass


def make_node_modules(base, packages, modules):
    """node_modules 风格：大量包目录、每目录少量文件、2–3 层深。"""
    jobs = []
    for i in range(packages):
        pkg = os.path.join(base, "pkg%04d" % i)
        os.makedirs(pkg, exist_ok=True)
        jobs.append((os.path.join(pkg, "index.js"), b"module.exports={};\n"))
        jobs.append((os.path.join(pkg, "package.json"), b'{"name":"pkg"}\n'))
        for j in range(modules):
            sub = os.path.join(pkg, "lib" if j % 2 == 0 else "dist", "m%02d" % j)
            os.makedirs(sub, exist_ok=True)
            for name in ("a.js", "b.js", "c.txt"):
                jobs.append((os.path.join(sub, name), b"x" * 32))
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        for _ in pool.map(write_file_job, jobs):
            pass


def make_deep(base, depth):
    """单链深层目录树（深 10–18 层，避免超过传统 MAX_PATH 的语料准备限制）。"""
    jobs = []
    cur = base
    for i in range(depth):
        cur = os.path.join(cur, "level%03d" % i)
        os.makedirs(cur, exist_ok=True)
        for j in range(2):
            jobs.append((os.path.join(cur, "f%d.txt" % j), b"x"))
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        for _ in pool.map(write_file_job, jobs):
            pass


def run_once(
    args,
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    cwd=None,
    extra_env=None,
):
    env = None
    if extra_env:
        env = os.environ.copy()
        env.update(extra_env)
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        args, stdin=stdin, stdout=stdout, stderr=subprocess.PIPE, cwd=cwd, env=env
    )
    # 进程退出后 pid 可能被回收；在它活着时先开查询句柄，再等待结束读 CPU 时间。
    cpu_handle = None
    if os.name == "nt":
        cpu_handle = _k32.OpenProcess(0x1000, False, proc.pid)
    _, err = proc.communicate()
    dt = time.perf_counter() - t0
    cpu = None
    if cpu_handle:
        try:
            creation, exit_, kernel, user = (
                _FILETIME(),
                _FILETIME(),
                _FILETIME(),
                _FILETIME(),
            )
            if _k32.GetProcessTimes(
                cpu_handle,
                ctypes.byref(creation),
                ctypes.byref(exit_),
                ctypes.byref(kernel),
                ctypes.byref(user),
            ):
                ticks = ((kernel.high << 32) | kernel.low) + (
                    (user.high << 32) | user.low
                )
                cpu = ticks / 1e7
        finally:
            _k32.CloseHandle(cpu_handle)
    return dt, proc.returncode, (err or b"").decode("utf-8", "replace")[-2000:], cpu


def extract_stats(err):
    return [line.strip() for line in err.splitlines() if "rrm stats:" in line]


def prepare_args(args_fn, target):
    prepared = args_fn(target)
    if (
        isinstance(prepared, tuple)
        and len(prepared) == 2
        and isinstance(prepared[0], (list, tuple))
    ):
        return list(prepared[0]), prepared[1]
    return list(prepared), None


def summarize(times, cpus, codes):
    med = statistics.median(times)
    mad = statistics.median([abs(t - med) for t in times])
    out = {
        "median_ms": round(med * 1000, 1),
        "min_ms": round(min(times) * 1000, 1),
        "mad_ms": round(mad * 1000, 1),
        "runs_ms": [round(t * 1000, 1) for t in times],
        "codes": codes,
    }
    if cpus:
        out["cpu_median_ms"] = round(statistics.median(cpus) * 1000, 1)
    return out


def bench(name, setup, args_fn, trials, ab_exe=None, extra_env=None):
    cur = {"times": [], "cpus": [], "codes": [], "stats": None}
    base = {"times": [], "cpus": [], "codes": [], "stats": None}
    for trial in range(trials):
        if ab_exe:
            order = (
                [("current", None), ("baseline", ab_exe)]
                if trial % 2 == 0
                else [("baseline", ab_exe), ("current", None)]
            )
        else:
            order = [("current", None)]
        for label, exe in order:
            target = setup()
            args, cwd = prepare_args(args_fn, target)
            if exe is not None:
                args[0] = exe
            dt, code, err, cpu = run_once(args, cwd=cwd, extra_env=extra_env)
            if code != 0:
                force_rm(target)
                raise RuntimeError(f"{name} [{label}]: exit {code}: {err.strip()}")
            slot = cur if label == "current" else base
            slot["times"].append(dt)
            slot["codes"].append(code)
            if cpu is not None:
                slot["cpus"].append(cpu)
            if slot["stats"] is None:
                slot["stats"] = extract_stats(err)
            force_rm(target)
    result = {"name": name, **summarize(cur["times"], cur["cpus"], cur["codes"])}
    if cur["stats"]:
        result["stats"] = cur["stats"]
    if ab_exe:
        b = summarize(base["times"], base["cpus"], base["codes"])
        result.update(
            {
                "baseline_median_ms": b["median_ms"],
                "baseline_min_ms": b["min_ms"],
                "baseline_mad_ms": b["mad_ms"],
                "baseline_runs_ms": b["runs_ms"],
                "delta_pct": round(
                    (result["median_ms"] - b["median_ms"]) / b["median_ms"] * 100.0, 1
                ),
            }
        )
        if base["stats"]:
            result["baseline_stats"] = base["stats"]
    return result


def file_sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def git_head():
    try:
        return (
            subprocess.check_output(
                ["git", "-C", ROOT, "rev-parse", "HEAD"], stderr=subprocess.DEVNULL
            )
            .decode()
            .strip()
        )
    except Exception:
        return None


def query_defender():
    if os.name != "nt":
        return None
    try:
        proc = subprocess.run(
            [
                "powershell",
                "-NoProfile",
                "-Command",
                "Get-MpComputerStatus | Select-Object AntivirusEnabled,RealTimeProtectionEnabled | ConvertTo-Json -Compress",
            ],
            capture_output=True,
            timeout=10,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            return json.loads(proc.stdout.decode("utf-8", "replace"))
    except Exception:
        pass
    return None


def active_power_plan():
    if os.name != "nt":
        return None
    try:
        proc = subprocess.run(
            ["powercfg", "/getactivescheme"], capture_output=True, timeout=5
        )
        if proc.returncode == 0:
            return proc.stdout.decode("mbcs", "replace").strip()
    except Exception:
        pass
    return None


def system_load_percent():
    if os.name != "nt":
        return None
    try:
        def sample():
            idle, kernel, user = _FILETIME(), _FILETIME(), _FILETIME()
            if not _k32.GetSystemTimes(
                ctypes.byref(idle), ctypes.byref(kernel), ctypes.byref(user)
            ):
                raise OSError("GetSystemTimes failed")
            ticks = lambda ft: (ft.high << 32) | ft.low
            return ticks(idle), ticks(kernel) + ticks(user)

        i1, t1 = sample()
        time.sleep(0.2)
        i2, t2 = sample()
        dt = t2 - t1
        if dt <= 0:
            return None
        busy = dt - (i2 - i1)
        return round(max(0.0, min(100.0, busy / dt * 100.0)), 1)
    except Exception:
        return None


def main():
    global WORKERS
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--quick", action="store_true", help="较小语料的快速冒烟（4,000 文件等）"
    )
    ap.add_argument("--trials", type=int, default=3)
    ap.add_argument("--workers", type=int, default=WORKERS, help="语料并行创建线程数")
    ap.add_argument("--baseline", help="对比的旧 JSON 文件")
    ap.add_argument("--ab-exe", help="A/B 交替对比的旧 rrm.exe（与原版同机交替计时）")
    ap.add_argument("--stats", action="store_true", help="打开 RRM_STATS=1 并记录 stats 行")
    ap.add_argument("--only", help="只跑名称包含该子串的用例（冒烟调试用）")
    args = ap.parse_args()
    WORKERS = max(1, args.workers)
    if not os.path.exists(RRM):
        sys.exit("missing %s; run cargo build --release first" % RRM)
    ab_exe = os.path.abspath(args.ab_exe) if args.ab_exe else None
    if ab_exe and not os.path.exists(ab_exe):
        sys.exit("missing --ab-exe %s" % ab_exe)
    dirs, per = (20, 200) if args.quick else (100, 200)
    dir_dirs, dir_per = (1000, 2) if args.quick else (4000, 2)
    nm_packages, nm_modules = (120, 3) if args.quick else (800, 3)
    deep_depth = 10 if args.quick else 18
    ops_count = 400 if args.quick else 2000
    ops_names = ["o%04d.o" % i for i in range(ops_count)]
    os.makedirs(WORK, exist_ok=True)
    extra_env = {"RRM_STATS": "1"} if args.stats else None
    results = []

    def setup_many():
        p = os.path.join(WORK, "many")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, dirs, per)
        return p

    def setup_flat():
        p = os.path.join(WORK, "flat")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, 1, dirs * per)
        return p

    def setup_dirs():
        p = os.path.join(WORK, "dirs")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, dir_dirs, dir_per)
        return p

    def setup_ro():
        p = os.path.join(WORK, "ro")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, 20, 100, readonly=True)
        return p

    def setup_ro_norm():
        p = os.path.join(WORK, "ro_norm")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, 20, 100)
        return p

    def setup_nm():
        p = os.path.join(WORK, "node_modules")
        force_rm(p)
        os.makedirs(p)
        make_node_modules(p, nm_packages, nm_modules)
        return p

    def setup_deep():
        p = os.path.join(WORK, "deep")
        force_rm(p)
        os.makedirs(p)
        make_deep(p, deep_depth)
        return p

    def setup_operands():
        p = os.path.join(WORK, "operands")
        force_rm(p)
        os.makedirs(p)
        jobs = ((os.path.join(p, name), b"x") for name in ops_names)
        with ThreadPoolExecutor(max_workers=WORKERS) as pool:
            for _ in pool.map(write_file_job, jobs):
                pass
        return p

    def setup_recycle():
        p = os.path.join(WORK, "recycle_tree")
        force_rm(p)
        os.makedirs(p)
        make_tree(p, 120 if args.quick else 500, 3)
        return p

    def cmd_rd(t):
        return ["cmd", "/c", "rd", "/s", "/q", t]

    def operands_args(t):
        return [RRM, "-f", *ops_names], t

    cases = [
        ("many rrm -rf", setup_many, lambda t: [RRM, "-rf", t], True),
        ("many rrm -rf -j 1", setup_many, lambda t: [RRM, "-rf", "-j", "1", t], True),
        ("many rrm -rf -j 4", setup_many, lambda t: [RRM, "-rf", "-j", "4", t], True),
        ("many rrm -r (stdin=null)", setup_many, lambda t: [RRM, "-r", t], True),
        ("many rrm -rv (stdout=null)", setup_many, lambda t: [RRM, "-r", "-v", t], True),
        ("many cmd rd", setup_many, cmd_rd, False),
        ("flat rrm -rf", setup_flat, lambda t: [RRM, "-rf", t], True),
        ("dirs rrm -rf", setup_dirs, lambda t: [RRM, "-rf", t], True),
        ("dirs rrm -rf -j 1", setup_dirs, lambda t: [RRM, "-rf", "-j", "1", t], True),
        ("dirs cmd rd", setup_dirs, cmd_rd, False),
        ("ro-normal rrm -rf", setup_ro_norm, lambda t: [RRM, "-rf", t], True),
        ("ro-all rrm -rf", setup_ro, lambda t: [RRM, "-rf", t], True),
        ("node_modules rrm -rf", setup_nm, lambda t: [RRM, "-rf", t], True),
        ("node_modules rrm -rf -j 1", setup_nm, lambda t: [RRM, "-rf", "-j", "1", t], True),
        ("deep rrm -rf", setup_deep, lambda t: [RRM, "-rf", t], True),
        ("operands rrm -f", setup_operands, operands_args, True),
        ("operands rrm -f -j 1", setup_operands, operands_args, True),
    ]
    if os.path.exists(GIT_RM):
        cases.append(
            (
                "operands git rm -f",
                setup_operands,
                lambda t: ([GIT_RM, "-f", *ops_names], t),
                False,
            )
        )
    if os.environ.get("RRM_BENCH_RECYCLE") == "1":
        cases.append(
            (
                "recycle rrm -r --recycle",
                setup_recycle,
                lambda t: ([RRM, "--recycle", "-r", t], None),
                False,
            )
        )
    if args.only:
        needle = args.only.lower()
        cases = [c for c in cases if needle in c[0].lower()]
        if not cases:
            sys.exit("no benchmark case matches --only %r" % args.only)

    for name, setup, fn, ab_ok in cases:
        r = bench(
            name,
            setup,
            fn,
            args.trials,
            ab_exe=ab_exe if ab_ok else None,
            extra_env=extra_env,
        )
        results.append(r)
        cpu_text = " cpu=%.1fms" % r["cpu_median_ms"] if "cpu_median_ms" in r else ""
        ab_text = (
            "  vs base %.1fms (%+.1f%%)"
            % (r["baseline_median_ms"], r["delta_pct"])
            if "baseline_median_ms" in r
            else ""
        )
        print(
            "%-28s %8.1f ms  min=%7.1f  mad=%6.1f%s  %s%s"
            % (
                name,
                r["median_ms"],
                r["min_ms"],
                r["mad_ms"],
                cpu_text,
                r["runs_ms"],
                ab_text,
            )
        )
    out_dir = os.path.join(ROOT, "bench-results")
    os.makedirs(out_dir, exist_ok=True)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%d-%H%M%S")
    out_path = os.path.join(out_dir, "%s.json" % stamp)
    meta = {
        "quick": args.quick,
        "dirs": dirs,
        "per": per,
        "dir_dirs": dir_dirs,
        "dir_per": dir_per,
        "node_modules_packages": nm_packages,
        "node_modules_modules": nm_modules,
        "deep_depth": deep_depth,
        "operands": ops_count,
        "trials": args.trials,
        "python": sys.version.split()[0],
        "platform": platform.platform(),
        "cpu_count": os.cpu_count(),
        "defender": query_defender(),
        "power_plan": active_power_plan(),
        "system_load_percent": system_load_percent(),
        "ab_exe": ab_exe,
        "stats_enabled": bool(args.stats),
        "git_head": git_head(),
        "rrm_sha256": file_sha256(RRM),
        "utc": stamp,
    }
    with open(out_path, "w", encoding="utf-8", newline="\n") as fh:
        json.dump({"meta": meta, "results": results}, fh, indent=2)
    print("saved", out_path)
    if args.baseline:
        old = {
            r["name"]: r["median_ms"]
            for r in json.load(open(args.baseline, encoding="utf-8"))["results"]
        }
        for r in results:
            if r["name"] in old:
                d = (r["median_ms"] - old[r["name"]]) / old[r["name"]] * 100
                print("  vs baseline %-28s %+6.1f%%" % (r["name"], d))
    force_rm(WORK)


if __name__ == "__main__":
    main()
