#!/usr/bin/env python3
"""rrm 基准脚本：重建语料 -> 计时 -> 中位数 -> JSON + Markdown。

只清理 %TEMP%/rrm-bench-work 下自建的语料目录。用法：
  python scripts/bench.py --quick
  python scripts/bench.py --trials 3 --baseline bench-results/<old>.json
"""
import argparse
import datetime
import json
import os
import statistics
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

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
    # 不计时的语料准备阶段（rrm 计时仍只包 subprocess.run），可把整个脚本耗时降 2~3 倍。
    paths = []
    for d in range(dirs):
        dp = os.path.join(base, "d%03d" % d)
        os.makedirs(dp, exist_ok=True)
        paths.append(dp)
    jobs = ((paths[d], f, readonly) for d in range(dirs) for f in range(per))
    with ThreadPoolExecutor(max_workers=WORKERS) as pool:
        for _ in pool.map(write_one, jobs):
            pass


def make_deep(base, depth):
    rel = "/".join("depth_level_name_0123456789_abcdefghij" for _ in range(depth))
    target = os.path.join(base, rel.replace("/", os.sep))
    os.makedirs("\\\\?\\" + target, exist_ok=True)
    with open("\\\\?\\" + os.path.join(target, "leaf.txt"), "w") as fh:
        fh.write("x")
    return "\\\\?\\" + target


def run_once(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
    t0 = time.perf_counter()
    r = subprocess.run(args, stdin=stdin, stdout=stdout, stderr=subprocess.PIPE)
    return time.perf_counter() - t0, r.returncode


def bench(name, setup, args_fn, trials):
    times = []
    codes = []
    for _ in range(trials):
        target = setup()
        dt, code = run_once(args_fn(target))
        times.append(dt)
        codes.append(code)
        force_rm(target)
    med = statistics.median(times)
    return {
        "name": name,
        "median_ms": round(med * 1000, 1),
        "runs_ms": [round(t * 1000, 1) for t in times],
        "codes": codes,
    }


def main():
    global WORKERS
    ap = argparse.ArgumentParser()
    ap.add_argument("--quick", action="store_true", help="4,000 文件快速冒烟")
    ap.add_argument("--trials", type=int, default=2)
    ap.add_argument("--workers", type=int, default=WORKERS, help="语料并行创建线程数")
    ap.add_argument("--baseline", help="对比的旧 JSON 文件")
    args = ap.parse_args()
    WORKERS = max(1, args.workers)
    if not os.path.exists(RRM):
        sys.exit("missing %s; run cargo build --release first" % RRM)
    dirs, per = (20, 200) if args.quick else (100, 200)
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

    cases = [
        ("many rrm -rf", setup_many, lambda t: [RRM, "-rf", t]),
        ("many rrm -rf -j 1", setup_many, lambda t: [RRM, "-rf", "-j", "1", t]),
        ("many rrm -rf -j 8", setup_many, lambda t: [RRM, "-rf", "-j", "8", t]),
        ("many rrm -r (stdin=null)", setup_many, lambda t: [RRM, "-r", t]),
        ("many rrm -rv (stdout=null)", setup_many, lambda t: [RRM, "-r", "-v", t]),
        ("flat rrm -rf", setup_flat, lambda t: [RRM, "-rf", t]),
        ("ro-normal rrm -rf", setup_ro_norm, lambda t: [RRM, "-rf", t]),
        ("ro-all rrm -rf", setup_ro, lambda t: [RRM, "-rf", t]),
    ]
    for name, setup, fn in cases:
        r = bench(name, setup, fn, args.trials)
        results.append(r)
        print("%-28s %8.1f ms  %s" % (name, r["median_ms"], r["runs_ms"]))
    out_dir = os.path.join(ROOT, "bench-results")
    os.makedirs(out_dir, exist_ok=True)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%d-%H%M%S")
    out_path = os.path.join(out_dir, "%s.json" % stamp)
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump({"quick": args.quick, "dirs": dirs, "per": per, "results": results}, fh, indent=2)
    print("saved", out_path)
    if args.baseline:
        old = {r["name"]: r["median_ms"] for r in json.load(open(args.baseline, encoding="utf-8"))["results"]}
        for r in results:
            if r["name"] in old:
                d = (r["median_ms"] - old[r["name"]]) / old[r["name"]] * 100
                print("  vs baseline %-28s %+6.1f%%" % (r["name"], d))
    force_rm(WORK)


if __name__ == "__main__":
    main()
