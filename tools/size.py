#!/usr/bin/env python3
import argparse
import subprocess
import sys


def sections(path):
    out = subprocess.check_output(["readelf", "-S", path], text=True)
    sizes = {}
    for line in out.splitlines():
        tok = line.split()
        for i, t in enumerate(tok):
            if t.startswith(".") and i + 4 < len(tok):
                try:
                    sizes[t] = int(tok[i + 4], 16)
                except ValueError:
                    pass
                break
    return sizes


def main():
    ap = argparse.ArgumentParser(description="NanoWatch flash/RAM budget check")
    ap.add_argument("elf")
    ap.add_argument("--max-flash", type=int, default=16384)
    ap.add_argument("--max-ram", type=int, default=8192)
    a = ap.parse_args()

    s = sections(a.elf)
    vec = s.get(".vector_table", 1024)
    flash = vec + s.get(".text", 0) + s.get(".rodata", 0) + s.get(".data", 0)
    ram = s.get(".data", 0) + s.get(".bss", 0)

    print("{:<16}{:>8}".format("section", "bytes"))
    for k in [".vector_table", ".text", ".rodata", ".data", ".bss"]:
        print("{:<16}{:>8}".format(k, s.get(k, 0)))
    print("-" * 24)
    print("{:<16}{:>8}  (budget {})".format("flash", flash, a.max_flash))
    print("{:<16}{:>8}  (budget {})".format("static RAM", ram, a.max_ram))
    ok = flash <= a.max_flash and ram <= a.max_ram
    print("status:", "OK" if ok else "OVER BUDGET")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
