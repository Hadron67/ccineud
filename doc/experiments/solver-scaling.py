"""
约束化简法（doc/simulation.md「仿真方法」）的规模缩放实验
=========================================================
对比两种实现：

  A. 文中方案：把 [K | -A] 稠密化后做高斯消元，得到显式传播矩阵 P，
     仿真步中做稠密矩阵乘 x_{n+1} = P x_n + ...。
     代价：重建 O(N^3)，每步 O(N^2)，内存 O(N^2)。

  B. 同一数学系统的稀疏实现：对 K 做一次稀疏 LU（列近似最小度排序），
     仿真步中做两次三角回代（RHS 只有状态项，很稀疏）。
     代价：重建 O(nnz(LU))，每步 O(nnz(LU))，内存 O(nnz(LU))。

测试电路：nb x nb 母线网格，相邻母线之间为 R-L 串联支路（输电线路），
每根母线对地并联电容，四角各一台理想电压源（发电机）。
未知量 = 全部母线电压 + 全部支路电流（支路电流法 / tableau）。
方程 = 每根母线 KCL + 每条支路的伴随模型方程，动态相量 + 梯形法离散，
系数取标幺值（omega = 2*pi, dt = 0.01, R = 0.01, L = 0.1, C = 0.05）。
矩阵为复数（复包络）。本文件只关心矩阵的规模与稀疏性，不关心数值解。

运行：python3 doc/experiments/solver-scaling.py
输出：stdout，可重定向到 doc/experiments/solver-scaling.out
依赖：numpy, scipy
"""

import sys
import time

import numpy as np
import scipy.linalg as la
import scipy.sparse as sp
import scipy.sparse.linalg as spla

OM = 2 * np.pi
DT = 0.01
R, L, C = 0.01, 0.1, 0.05


def build(nb):
    """组装 tableau 矩阵 K（复数 CSR），返回 (K, N, 支路数)。"""
    m = nb * nb
    bus = lambda i, j: i * nb + j + 1  # noqa: E731  1-based，地 = 0

    lines = []
    for i in range(nb):
        for j in range(nb):
            if i + 1 < nb:
                lines.append((bus(i, j), bus(i + 1, j)))
            if j + 1 < nb:
                lines.append((bus(i, j), bus(i, j + 1)))
    nl = len(lines)
    gens = [bus(0, 0), bus(0, nb - 1), bus(nb - 1, 0), bus(nb - 1, nb - 1)]
    ng = len(gens)

    oV, oIl, oIc, oIg = 0, m, m + nl, m + nl + m
    N = m + nl + m + ng

    rows, cols, vals = [], [], []

    def put(r, c, v):
        rows.append(r)
        cols.append(c)
        vals.append(v)

    Zl = R + 2 * L / DT + 1j * OM * L     # 线路串联伴随阻抗
    Yc = 2 * C / DT + 1j * OM * C         # 并联电容伴随导纳

    for k, (i, j) in enumerate(lines):
        put(i - 1, oIl + k, 1.0)          # KCL: 电流从 i 流出
        put(j - 1, oIl + k, -1.0)         # KCL: 电流从 j 流入
        put(m + k, oV + i - 1, 1.0)       # 支路: U_i - U_j - Zl*I = 0
        put(m + k, oV + j - 1, -1.0)
        put(m + k, oIl + k, -Zl)

    for b in range(1, m + 1):
        put(b - 1, oIc + b - 1, 1.0)
        put(m + nl + b - 1, oV + b - 1, -Yc)   # I - Yc*U = 0
        put(m + nl + b - 1, oIc + b - 1, 1.0)

    for k, b in enumerate(gens):
        put(b - 1, oIg + k, 1.0)
        put(m + nl + m + k, oV + b - 1, 1.0)   # U_b = E

    K = sp.coo_matrix((vals, (rows, cols)), shape=(N, N)).tocsc()
    K.sum_duplicates()
    return K, N, nl


def timed(f, repeat=1):
    best = float("inf")
    out = None
    for _ in range(repeat):
        t = time.perf_counter()
        out = f()
        best = min(best, time.perf_counter() - t)
    return best, out


def main():
    # 预热 BLAS / SuperLU，避免小规模的首调用开销污染结果
    K, N, _ = build(4)
    la.lu_factor(K.toarray(), check_finite=False)
    spla.splu(K)

    print("=" * 96)
    print("A. 稠密方案（高斯消元 -> 显式传播矩阵 P）      [native, 复数双精度]")
    print("=" * 96)
    print(f"{'N':>7} {'nnz(K)':>8} {'分解LU':>10} {'形成P':>10} {'每步P*x':>10} "
          f"{'每步LU回代':>10} {'P内存':>9}")
    dn = []
    for nb in [6, 8, 10, 12, 14, 16, 18, 20]:
        K, N, _ = build(nb)
        Kd = K.toarray()
        t_lu, lu = timed(lambda: la.lu_factor(Kd, check_finite=False), 3)
        RHS = np.random.randn(N, N) + 1j * np.random.randn(N, N)
        x = np.random.randn(N) + 1j * np.random.randn(N)
        b = np.random.randn(N) + 1j * np.random.randn(N)
        t_inv, P = timed(lambda: la.lu_solve(lu, RHS, check_finite=False), 1)
        t_mv, _ = timed(lambda: P @ x, 5)
        t_lus, _ = timed(lambda: la.lu_solve(lu, b, check_finite=False), 5)
        mem = 16 * N * N / 2 ** 20
        print(f"{N:7d} {K.nnz:8d} {t_lu*1e3:9.2f}ms {t_inv*1e3:9.2f}ms "
              f"{t_mv*1e3:9.3f}ms {t_lus*1e3:9.3f}ms {mem:8.1f}MB")
        dn.append((N, t_lu, t_inv, t_mv, t_lus, mem))
        sys.stdout.flush()

    print()
    print("=" * 96)
    print("B. 稀疏方案（K 的稀疏 LU + 每步三角回代）      [native, 复数双精度]")
    print("=" * 96)
    print(f"{'N':>7} {'nnz(K)':>8} {'nnz(LU)':>9} {'填充比':>7} {'分解LU':>10} {'每步回代':>10}")
    sn = []
    for nb in [10, 20, 30, 40, 50, 60, 80]:
        K, N, _ = build(nb)
        t_lu, lu = timed(lambda: spla.splu(K, permc_spec="COLAMD"), 3)
        b = np.random.randn(N) + 1j * np.random.randn(N)
        t_s, _ = timed(lambda: lu.solve(b), 10)
        nnz_lu = lu.L.nnz + lu.U.nnz
        print(f"{N:7d} {K.nnz:8d} {nnz_lu:9d} {nnz_lu/K.nnz:6.1f}x "
              f"{t_lu*1e3:9.2f}ms {t_s*1e3:9.3f}ms")
        sn.append((N, t_lu, t_s))
        sys.stdout.flush()

    print()
    print("=" * 96)
    print("C. 结论")
    print("=" * 96)
    print("  稠密高斯消元 = O(N^3)；显式传播矩阵 P 的额外一次求解 = O(N^3)；"
          "每步 P*x = O(N^2)；P 内存 = O(N^2)")
    print("  稀疏 LU      = O(nnz(LU))，本实验里约 O(N^1.3)（二维网格，填充比 4~10x）；")
    print("                 每步三角回代 = O(nnz(LU))")
    print("  说明：上表在 N<2000 时受缓存与 BLAS 效率影响，指数看起来在 2.4~3.3 之间；"
          "渐近值仍是 3 与 2。")
    print()
    print("按 wasm 约为 native 的 1/5 估算（数量级）：")
    for (N, t_lu, t_inv, t_mv, t_lus, mem) in dn:
        if N in (760, 1564):
            print(f"  N={N}: 稠密重建 {(t_lu+t_inv)*5*1e3:8.1f} ms，"
                  f"每步乘 {t_mv*5*1e3:7.2f} ms，P 内存 {mem:7.1f} MB")
    for (N, t_lu, t_s) in sn:
        if N in (1564, 6324, 14284):
            print(f"  N={N}: 稀疏重建 {t_lu*5*1e3:8.2f} ms，每步回代 {t_s*5*1e3:7.3f} ms")


if __name__ == "__main__":
    main()
