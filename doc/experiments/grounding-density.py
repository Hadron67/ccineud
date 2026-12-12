#!/usr/bin/env python3
"""接地网络：对角近似 vs 全局稠密互阻网络 的性能对比

数据由 ccineud-core 的例子产生（见 modules/core/examples/grounding_bench.rs）：

    cargo run --release --example grounding_bench -- 50 100 200 400 800 > raw.csv

可重复跑多次，脚本按 (n, model) 取 numeric_us 最小的一行作为代表，避免
单次测量的调度噪声。

用法: python3 grounding-density.py raw.csv [输出前缀]
输出: <前缀>.out 与 <前缀>.png（默认 grounding-density）
"""
import sys
import os

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

FIELDS = [
    "n", "model", "x_ac", "blocks", "skipped", "k_nnz", "fill_nnz",
    "compile_us", "numeric_us", "solve_us", "load_us", "step_us", "redo_us",
    "refactorizations", "step_refactors", "load_current",
]
INTS = {"n", "x_ac", "blocks", "skipped", "k_nnz", "fill_nnz",
        "refactorizations", "step_refactors"}


def parse(path):
    rows = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("n,"):
                continue
            parts = line.split(",")
            if len(parts) != len(FIELDS):
                continue
            row = {}
            for name, raw in zip(FIELDS, parts):
                row[name] = int(raw) if name in INTS else (
                    raw if name == "model" else float(raw)
                )
            rows.append(row)
    return rows


def representative(rows):
    best = {}
    for row in rows:
        key = (row["n"], row["model"])
        old = best.get(key)
        if old is None or row["numeric_us"] < old["numeric_us"]:
            best[key] = row
    return best


def table(best):
    lines = []
    lines.append(
        f"{'n':>5} {'model':>6} {'x_ac':>6} {'K nnz':>10} {'fill nnz':>10} "
        f"{'compile ms':>10} {'numeric ms':>10} {'solve us':>9} {'step ms':>9} {'redo ms':>9}"
    )
    for n in sorted({key[0] for key in best}):
        for model in ("star", "dense"):
            row = best[(n, model)]
            lines.append(
                f"{n:5d} {model:>6} {row['x_ac']:6d} {row['k_nnz']:10d} {row['fill_nnz']:10d} "
                f"{row['compile_us'] / 1e3:10.2f} {row['numeric_us'] / 1e3:10.2f} "
                f"{row['solve_us']:9.1f} {row['step_us'] / 1e3:9.2f} {row['redo_us'] / 1e3:9.2f}"
            )
    return lines


def ratios(best):
    lines = ["", "dense / star:"]
    lines.append(
        f"{'n':>5} {'K':>7} {'fill':>7} {'compile':>8} {'numeric':>9} "
        f"{'solve':>7} {'step':>7} {'redo':>9}"
    )
    for n in sorted({key[0] for key in best}):
        star = best[(n, "star")]
        dense = best[(n, "dense")]
        lines.append(
            f"{n:5d} {dense['k_nnz'] / star['k_nnz']:7.1f} "
            f"{dense['fill_nnz'] / star['fill_nnz']:7.1f} "
            f"{dense['compile_us'] / star['compile_us']:8.1f} "
            f"{dense['numeric_us'] / star['numeric_us']:9.1f} "
            f"{dense['solve_us'] / star['solve_us']:7.1f} "
            f"{dense['step_us'] / star['step_us']:7.1f} "
            f"{dense['redo_us'] / star['redo_us']:9.1f}"
        )
    return lines


def plot(best, prefix):
    ns = sorted({key[0] for key in best})
    fig, axes = plt.subplots(2, 2, figsize=(11, 8))

    def draw(ax, field, scale, title, ylabel):
        for model, style in (("star", "o-"), ("dense", "s-")):
            values = [best[(n, model)][field] / scale for n in ns]
            ax.loglog(ns, values, style, label=model)
        ax.set_title(title)
        ax.set_xlabel("grounding electrodes n")
        ax.set_ylabel(ylabel)
        ax.set_xticks(ns)
        ax.set_xticklabels([str(n) for n in ns])
        ax.minorticks_off()
        ax.set_xlim(ns[0] * 0.75, ns[-1] * 1.5)
        ax.grid(True, which="major", alpha=0.3)
        ax.legend()

    draw(axes[0][0], "fill_nnz", 1.0, "symbolic fill of K", "LU nnz")
    draw(axes[0][1], "numeric_us", 1e3, "numeric factorisation", "ms")
    draw(axes[1][0], "solve_us", 1e3, "one AC triangular solve", "ms")
    draw(axes[1][1], "redo_us", 1e3, "one grounding edit (station move)", "ms")
    fig.suptitle("grounding network: diagonal vs dense mutual resistance")
    fig.tight_layout()
    fig.savefig(prefix + ".png", dpi=150)


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 1
    path = sys.argv[1]
    prefix = sys.argv[2] if len(sys.argv) > 2 else os.path.join(
        os.path.dirname(path) or ".", "grounding-density"
    )
    rows = parse(path)
    best = representative(rows)
    lines = table(best) + ratios(best)
    text = "\n".join(lines)
    print(text)
    with open(prefix + ".out", "w") as f:
        f.write(text + "\n")
    plot(best, prefix)
    print(f"\nwrote {prefix}.out and {prefix}.png")
    return 0


if __name__ == "__main__":
    sys.exit(main())
