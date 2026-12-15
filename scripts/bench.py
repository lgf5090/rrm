#!/usr/bin/env python3
"""rrm 基准脚本：重建语料 -> 计时 -> 中位数/MAD -> JSON + Markdown。

只清理 %TEMP%/rrm-bench-work 下自建的语料目录。用法：
  python scripts/bench.py --quick
  python scripts/bench.py --trials 5 --baseline bench-results/<old>.json

约定：
- 任一被测命令退出码非 0 立即失败（避免把失败/提前返回误记成“更快”）。
- 每个用例默认 3 次，记录中位数、最小值、MAD（中位绝对偏差）与子进程 CPU 时间。
- 除 many/flat/只读外，包含目录密集语料（dirs：quick 1,000 目录×2 文件；完整 4,000×2）。
- 多 trial 时语料在每次计时前重建，计时只包被测子进程。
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


def run_once(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
    t0 = time.perf_counter()
    proc = subprocess.Popen(args, stdin=stdin, stdout=stdout, stderr=subprocess.PIPE)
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
    return dt, proc.returncode, (err or b"").decode("utf-8", "replace")[-500:], cpu


def bench(name, setup, args_fn, trials):
    times = []
    cpus = []
    codes = []
    for _ in range(trials):
        target = setup()
        dt, code, err, cpu = run_once(args_fn(target))
        codes.append(code)
        if code != 0:
            force_rm(target)
            raise RuntimeError(f"{name}: exit {code}: {err.strip()}")
        times.append(dt)
        if cpu is not None:
            cpus.append(cpu)
        force_rm(target)
    med = statistics.median(times)
    mad = statistics.median([abs(t - med) for t in times])
    result = {
        "name": name,
        "median_ms": round(med * 1000, 1),
        "min_ms": round(min(times) * 1000, 1),
        "mad_ms": round(mad * 1000, 1),
        "runs_ms": [round(t * 1000, 1) for t in times],
        "codes": codes,
    }
    if cpus:
        result["cpu_median_ms"] = round(statistics.median(cpus) * 1000, 1)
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


def main():
    global WORKERS
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--quick", action="store_true", help="4,000 文件 + 2,000 目录文件的快速冒烟"
    )
    ap.add_argument("--trials", type=int, default=3)
    ap.add_argument("--workers", type=int, default=WORKERS, help="语料并行创建线程数")
    ap.add_argument("--baseline", help="对比的旧 JSON 文件")
    args = ap.parse_args()
    WORKERS = max(1, args.workers)
    if not os.path.exists(RRM):
        sys.exit("missing %s; run cargo build --release first" % RRM)
    dirs, per = (20, 200) if args.quick else (100, 200)
    dir_dirs, dir_per = (1000, 2) if args.quick else (4000, 2)
    os.makedirs(WORK, exist_ok=True)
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

    def cmd_rd(t):
        return ["cmd", "/c", "rd", "/s", "/q", t]

    cases = [
        ("many rrm -rf", setup_many, lambda t: [RRM, "-rf", t]),
        ("many rrm -rf -j 1", setup_many, lambda t: [RRM, "-rf", "-j", "1", t]),
        ("many rrm -rf -j 4", setup_many, lambda t: [RRM, "-rf", "-j", "4", t]),
        ("many rrm -r (stdin=null)", setup_many, lambda t: [RRM, "-r", t]),
        ("many rrm -rv (stdout=null)", setup_many, lambda t: [RRM, "-r", "-v", t]),
        ("many cmd rd", setup_many, cmd_rd),
        ("flat rrm -rf", setup_flat, lambda t: [RRM, "-rf", t]),
        ("dirs rrm -rf", setup_dirs, lambda t: [RRM, "-rf", t]),
        ("dirs rrm -rf -j 1", setup_dirs, lambda t: [RRM, "-rf", "-j", "1", t]),
        ("dirs cmd rd", setup_dirs, cmd_rd),
        ("ro-normal rrm -rf", setup_ro_norm, lambda t: [RRM, "-rf", t]),
        ("ro-all rrm -rf", setup_ro, lambda t: [RRM, "-rf", t]),
    ]
    for name, setup, fn in cases:
        r = bench(name, setup, fn, args.trials)
        results.append(r)
        cpu_text = " cpu=%.1fms" % r["cpu_median_ms"] if "cpu_median_ms" in r else ""
        print(
            "%-28s %8.1f ms  min=%7.1f  mad=%6.1f%s  %s"
            % (
                name,
                r["median_ms"],
                r["min_ms"],
                r["mad_ms"],
                cpu_text,
                r["runs_ms"],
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
        "trials": args.trials,
        "python": sys.version.split()[0],
        "platform": platform.platform(),
        "cpu_count": os.cpu_count(),
        "git_head": git_head(),
        "rrm_sha256": file_sha256(RRM),
        "utc": stamp,
    }
    with open(out_path, "w", encoding="utf-8") as fh:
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
