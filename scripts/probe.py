#!/usr/bin/env python3
"""rrm 行为探针：全部在 %TEMP%/rrm-probe-* 下完成并清理，不触碰真实回收站/卷根。

用法：
  python scripts/probe.py            # 打印观察结果
  python scripts/probe.py --check    # 断言"修复后"的期望行为，全部通过退出 0
"""
import argparse
import os
import shutil
import struct
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
RRM = os.path.join(ROOT, "target", "release", "rrm.exe")
GIT_RM = r"C:\Program Files\Git\usr\bin\rm.exe"
BAD_OPS = ["...", "....", ". ", ".. ", "C:", "C:.", "C:.."]


def run(args, cwd=None, inp=None):
    r = subprocess.run(args, cwd=cwd, input=inp, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    return r.returncode, r.stdout.decode("utf-8", "replace"), r.stderr.decode("utf-8", "replace")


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


def pe_imports(path):
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    dd = opt + (112 if magic == 0x20B else 96)
    imp_rva = struct.unpack_from("<I", data, dd + 8)[0]
    secs = []
    so = opt + struct.unpack_from("<H", data, pe + 20)[0]
    for i in range(nsec):
        _name, vsize, va, rsize, raw = struct.unpack_from("<8sIIII", data, so + i * 40)
        secs.append((va, vsize, raw, rsize))

    def off(rva):
        for va, vs, raw, rs in secs:
            if va <= rva < va + max(vs, rs):
                return raw + rva - va
        raise ValueError(hex(rva))

    def cstr(o):
        return data[o:data.index(b"\x00", o)].decode("ascii", "replace")

    o = off(imp_rva)
    out = {}
    while True:
        oft, _ts, _fc, name_rva, ft = struct.unpack_from("<IIIII", data, o)
        if not name_rva:
            break
        dll = cstr(off(name_rva))
        funcs = []
        t = off(oft or ft)
        while True:
            val = struct.unpack_from("<Q", data, t)[0]
            if not val:
                break
            funcs.append("#%d" % (val & 0xFFFF) if val & (1 << 63) else cstr(off(val & 0x7FFFFFFF) + 2))
            t += 8
        out[dll] = funcs
        o += 20
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="断言修复后的期望行为")
    args = ap.parse_args()
    if not os.path.exists(RRM):
        sys.exit("missing %s; run cargo build --release first" % RRM)
    base = tempfile.mkdtemp(prefix="rrm-probe-")
    failures = []

    def check(label, cond, detail):
        print(("  OK   " if cond else "  FAIL ") + label + "  | " + detail)
        if args.check and not cond:
            failures.append(label)

    try:
        # 1) -f 与映射失败
        c1, _, e1 = run([RRM, "-f", ""])
        c2, _, e2 = run([RRM, "-f", "/definitely/not/here"])
        check("-f empty/unmappable -> 0", c1 == 0 and c2 == 0, "codes=%s,%s err=%r" % (c1, c2, (e1 + e2)[:60]))

        # 2) dot 护栏
        bad = []
        for op in BAD_OPS:
            cwd = os.path.join(base, "g")
            force_rm(cwd)
            os.makedirs(cwd)
            open(os.path.join(cwd, "keep.txt"), "w").write("k")
            c, _, e = run([RRM, "-r", "--", op], cwd=cwd)
            if not (c == 1 and "refusing" in e and os.path.exists(os.path.join(cwd, "keep.txt"))):
                bad.append((op, c))
        check("dot-guard refuses all 7 forms", not bad, "failed=%s" % bad)

        # 3) 只读目录：-r（非终端）与 -d -f
        t = os.path.join(base, "ro")
        os.makedirs(os.path.join(t, "d", "sub"))
        open(os.path.join(t, "d", "sub", "a.txt"), "w").write("x")
        os.chmod(os.path.join(t, "d", "sub"), 0o555)
        c, _, e = run([RRM, "-r", os.path.join(t, "d")])
        check("rrm -r removes readonly dir tree", c == 0 and not os.path.exists(os.path.join(t, "d")), "code=%s err=%r" % (c, e.strip()[:60]))
        force_rm(t)
        os.makedirs(os.path.join(t, "empty"))
        os.chmod(os.path.join(t, "empty"), 0o555)
        c, _, e = run([RRM, "-d", "-f", os.path.join(t, "empty")])
        check("rrm -d -f removes readonly empty dir", c == 0 and not os.path.exists(os.path.join(t, "empty")), "code=%s err=%r" % (c, e.strip()[:60]))
        force_rm(t)

        # 4) -I 计数
        t = os.path.join(base, "i")
        os.makedirs(t)
        files = []
        for i in range(3):
            f = os.path.join(t, "f%d.txt" % i)
            open(f, "w").write("x")
            files.append(f)
        c, _, e = run([RRM, "-I"] + files + ["/"], inp=b"n\n")
        check("-I counts unmappable operand", "remove 4 arguments" in e and all(os.path.exists(f) for f in files), "code=%s err=%r" % (c, e.strip()[:70]))
        force_rm(t)

        # 5) -i 空文件措辞
        t = os.path.join(base, "w")
        os.makedirs(t)
        f = os.path.join(t, "empty.txt")
        open(f, "w").close()
        _, _, e = run([RRM, "-i", f], inp=b"n\n")
        check("-i empty file wording", "remove regular empty file" in e, e.strip()[:70])
        force_rm(t)

        # 6) -rv 分隔符
        t = os.path.join(base, "s")
        os.makedirs(os.path.join(t, "build", "obj"))
        open(os.path.join(t, "build", "obj", "x.o"), "w").write("x")
        c, o, _ = run([RRM, "-rv", "build/"], cwd=t)
        check("-rv build/ keeps slash", "removed 'build/obj/x.o'" in o, o.strip()[:70])
        force_rm(t)

        # 7) 长选项带值
        c, _, e = run([RRM, "--force=yes"])
        check("--force=yes rejected", c != 0 and "doesn't allow an argument" in e, "code=%s err=%r" % (c, e.strip()[:60]))

        # 8) -d --recycle 非空（只在 --check 模式跑：修复前会把目录移进真实回收站）
        if args.check:
            t = os.path.join(base, "r")
            os.makedirs(os.path.join(t, "d"))
            open(os.path.join(t, "d", "x"), "w").write("x")
            c, _, e = run([RRM, "-d", "--recycle", os.path.join(t, "d")])
            check("-d --recycle non-empty refused", c == 1 and "Directory not empty" in e and os.path.exists(os.path.join(t, "d")), "code=%s err=%r" % (c, e.strip()[:60]))
            force_rm(t)
        else:
            print("  SKIP -d --recycle non-empty (use --check after T1.5)")

        # 9) 导入表
        imps = pe_imports(RRM)
        bad_dlls = [d for d in imps if d.upper() in ("SHELL32.DLL", "ADVAPI32.DLL", "VCRUNTIME140.DLL")]
        check("no static shell32/advapi32/vcruntime", not bad_dlls, "dlls=%s" % ", ".join(sorted(imps)))
    finally:
        force_rm(base)
    if args.check and failures:
        print("FAILED:", failures)
        sys.exit(1)


if __name__ == "__main__":
    main()
