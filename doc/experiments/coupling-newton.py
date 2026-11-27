#!/usr/bin/env python3
"""界面凝聚 + Newton  与  交错(固定点)耦合  的对比实验

模型(最小但结构完整):
  AC 通道: 发电机(内电势 E∠δ, 经 R_a+jX'd) -- 节点1 -- 线路 -- 节点2, 节点2 接 R 负荷 + VSC 受控电流源
  DC 通道: VSC 注入 -- 节点3(并联 C_dc) -- 平波电抗器 -- 节点4 -- R 负荷
  发电机: 经典二阶模型(Ω, δ)
  VSC:    直流电压外环 PI + 内环一阶惯性, 功率平衡 P_dc = P_ac - P_loss

两种耦合方式共用同一套 K、同一套器件方程、同一套梯形离散, 只差"界面怎么解":
  交错:    由 δ 预测 E -> 解网络 -> 回代器件 -> 刷新界面值, 重复 k+1 次
  界面凝聚: x = x0 + S·z, 在 z 上做 Newton, 收敛到与器件方程联立的全隐式解

用法: python3 coupling-newton.py   (输出 coupling-newton.out / .png)
"""
import numpy as np, time, os, sys

# ---------------------------------------------------------------- 参数
W0   = 2*np.pi*50
WREF = 1.0
H, D, KG, TMAX = 3.0, 0.05, 20.0, 5.0        # 惯性/阻尼/调差/转矩上限
PM0  = 0.60
RA, XD = 0.002, 0.20                          # 机端电阻 + 次暂态前的电抗(此处作 X'd 用)
RL, XL = 0.005, 0.10                          # 线路
RLD    = 2.0                                  # AC 负荷
CDC, BETA, KI, TAU_I = 2e-3, 1.25, 20.0, 1e-3 # 直流电容 / PI 比例 / PI 积分 / 内环惯性
PLOSS  = 0.01
RD, LD = 0.002, 0.005                         # 平波电抗器
RDL    = 1.0/0.30                             # DC 负荷
PM, UREF = PM0, 1.0                           # 可被扰动改写
VNOM   = 1.0
JG     = 2*H/W0
PHI    = 1.0
LA, LL = XD/W0, XL/W0
ZA, ZL = RA + 1j*XD, RL + 1j*XL

NAC, NDC = 8, 6                               # AC: [Ug,U1,U2,Ivs,Ia,Il,Ild,Is]
                                              # DC: [U3,U4,Isd,Ic,ILd,Idl]

# ---------------------------------------------------------------- 装配
def build_K(dt, deriv=True):
    """K 只依赖 R,L,C,Δt,ω 与拓扑 —— 与文档中的重分解触发表一致"""
    A = np.zeros((NAC, NAC), complex); Bd = np.zeros((NDC, NDC))
    s = 2.0/dt if deriv else 0.0
    A[0,0] = 1.0
    A[1,3], A[1,4] = 1.0, -1.0
    A[2,4], A[2,5] = 1.0, -1.0
    A[3,5], A[3,6], A[3,7] = 1.0, -1.0, -1.0
    A[4,0], A[4,1] = 1.0, -1.0; A[4,4] = -(ZA + s*LA)
    A[5,1], A[5,2] = 1.0, -1.0; A[5,5] = -(ZL + s*LL)
    A[6,2] = 1.0; A[6,6] = -RLD
    A[7,7] = 1.0
    Bd[0,2], Bd[0,3], Bd[0,4] = 1.0, -1.0, -1.0
    Bd[1,4], Bd[1,5] = 1.0, -1.0
    Bd[2,3] = 1.0; Bd[2,0] = -s*CDC
    Bd[3,0], Bd[3,1] = 1.0, -1.0; Bd[3,4] = -(RD + s*LD)
    Bd[4,1] = 1.0; Bd[4,5] = -RDL
    Bd[5,2] = 1.0
    return A, Bd

def Bmat():
    """b 对界面源 z 是仿射的: b = b0 + B z"""
    Ba = np.zeros((NAC, 2), complex); Bd = np.zeros((NDC, 1))
    Ba[0,0] = 1.0     # E   -> 电压源约束行
    Ba[7,1] = 1.0     # Is  -> 电流源约束行
    Bd[5,0] = 1.0     # Isd
    return Ba, Bd

def history(dt, xac_n, xdc_n):
    """梯形法的历史项, 对应文档中"b 保存上一步完整电气解" """
    b0a = np.zeros(NAC, complex); b0d = np.zeros(NDC)
    Ug,U1,U2,Ivs,Ia,Il,Ild,Is = xac_n
    U3,U4,Isd,Ic,ILd,Idl = xdc_n
    b0a[4] = -(2*LA/dt)*Ia - (Ug-U1) + ZA*Ia
    b0a[5] = -(2*LL/dt)*Il - (U1-U2) + ZL*Il
    b0d[2] = -(2*CDC/dt)*U3 - Ic
    b0d[3] = -(2*LD/dt)*ILd - (U3-U4) + RD*ILd
    return b0a, b0d

# ---------------------------------------------------------------- 器件方程
def Tem(d, Ia):   return 0.5*np.real(np.conj(Ia)*np.exp(1j*d))       # ½pΦRe(I*e^{jδ})
def Tmom(Om):     return min(PM/max(Om,1e-6), TMAX) - KG*(Om - WREF)
def Pref(xi, U3): return BETA*(UREF - U3) + xi

class Step:
    """一个时间步: 界面未知量 u = (δ, Ω, x_pi, P, ReIs, ImIs, Isd)"""
    def __init__(self, dt):
        self.dt = dt
        self.A, self.Bd = build_K(dt)
        self.Ba, self.Bd1 = Bmat()
        # 界面灵敏度 S = K^{-1}B:  每次重新分解后算一次, 之后每步复用
        self.Sa = np.linalg.solve(self.A, self.Ba)
        self.Sd = np.linalg.solve(self.Bd, self.Bd1)

    def z(self, u):
        d, Om, xi, P, Isr, Isi, Isd = u
        return Om*PHI*np.exp(1j*d), Isr + 1j*Isi, Isd

    def x_of(self, x0a, x0d, u):
        zE, zIs, zIsd = self.z(u)
        return x0a + self.Sa @ np.array([zE, zIs]), x0d + self.Sd.flatten()*zIsd

    def predict(self, un, xn):
        d, Om, xi, P = un[:4]; U3, Ia = xn[1][0], xn[0][4]
        return np.array([d + self.dt*(Om - WREF),
                         Om + self.dt/JG*(Tmom(Om) - Tem(d, Ia) - D*Om),
                         xi + self.dt*(UREF - U3), P, un[4], un[5], un[6]], float)

    def resid(self, u, un, xn, x0):
        d, Om, xi, P, Isr, Isi, Isd = u
        dn, Omn, xin, Pn = un[:4]
        xac, xdc = self.x_of(x0[0], x0[1], u)
        U3, U2, Ia = xdc[0], xac[2], xac[4]
        Iap, U3p = xn[0][4], xn[1][0]
        r = np.zeros(7)
        r[0] = d - dn - 0.5*self.dt*((Omn - WREF) + (Om - WREF))
        r[1] = JG*(Om - Omn) - 0.5*self.dt*((Tmom(Omn) - Tem(dn, Iap) - D*Omn)
                                           + (Tmom(Om) - Tem(d, Ia) - D*Om))
        r[2] = xi - xin - 0.5*self.dt*KI*((UREF - U3p) + (UREF - U3))
        r[3] = P - Pn - 0.5*self.dt*((Pref(xin, U3p) - Pn)/TAU_I + (Pref(xi, U3) - P)/TAU_I)
        r[4] = Isr - 2*P/VNOM
        r[5] = Isi
        r[6] = Isd - (P - PLOSS)/max(abs(U3), 1e-6)          # 唯一的强非线性
        return r

    def newton(self, un, xn, x0, tol=1e-11, kmax=25):
        u = self.predict(un, xn)
        for k in range(kmax):
            r = self.resid(u, un, xn, x0)
            if np.linalg.norm(r) < tol: return u, k, True
            J = np.zeros((7,7)); h = 1e-7
            for j in range(7):
                up = u.copy(); up[j] += h*(1+abs(u[j]))
                J[:,j] = (self.resid(up, un, xn, x0) - r)/(h*(1+abs(u[j])))
            try: du = np.linalg.solve(J, -r)
            except np.linalg.LinAlgError: return u, k, False
            lam = 1.0
            for _ in range(12):
                if np.linalg.norm(self.resid(u + lam*du, un, xn, x0)) < np.linalg.norm(r): break
                lam *= 0.5
            u = u + lam*du
            if not np.all(np.isfinite(u)): return u, k, False
        return u, kmax, False

    def device_solve(self, un, xn, xac, xdc):
        """交错格式里的器件更新: 网络解已知, 解 4 个器件方程"""
        dn, Omn, xin, Pn = un[:4]
        U3, Ia = xdc[0], xac[4]
        U3p, Iap = xn[1][0], xn[0][4]
        def F(v):
            d, Om, xi, P = v
            return np.array([
                d - dn - 0.5*self.dt*((Omn - WREF) + (Om - WREF)),
                JG*(Om - Omn) - 0.5*self.dt*((Tmom(Omn) - Tem(dn, Iap) - D*Omn)
                                             + (Tmom(Om) - Tem(d, Ia) - D*Om)),
                xi - xin - 0.5*self.dt*KI*((UREF - U3p) + (UREF - U3)),
                P - Pn - 0.5*self.dt*((Pref(xin, U3p) - Pn)/TAU_I + (Pref(xi, U3) - P)/TAU_I)])
        v = np.array(un[:4], float)
        for _ in range(40):
            f = F(v)
            if np.linalg.norm(f) < 1e-13: break
            J = np.zeros((4,4)); h = 1e-7
            for j in range(4):
                vp = v.copy(); vp[j] += h*(1+abs(v[j]))
                J[:,j] = (F(vp) - f)/(h*(1+abs(v[j])))
            v = v - np.linalg.solve(J, f)
        return v

# ---------------------------------------------------------------- 整定
def settle():
    dt = 1e-3
    A, Bd = build_K(dt, deriv=False); Ba, Bd1 = Bmat()
    U3eq = UREF; Pdceq = U3eq**2/RDL; Peq = Pdceq + PLOSS
    xi = Peq - BETA*(UREF - U3eq)
    d, Om, P = 0.30, 1.0, Peq
    x = None
    for _ in range(300):                       # z <-> x 自洽
        U2 = x[0][2] if x else 1.0; U3 = x[1][0] if x else U3eq
        zE, zIs, zIsd = Om*np.exp(1j*d), 2*P/VNOM, (P-PLOSS)/U3
        x = (np.linalg.solve(A, Ba @ np.array([zE, zIs])), np.linalg.solve(Bd, Bd1.flatten()*zIsd))
    st = Step(dt); u = np.array([d, Om, xi, P, zIs.real, zIs.imag, zIsd]); xg = x
    for _ in range(250):
        b0a, b0d = history(dt, xg[0], xg[1])
        x0 = (np.linalg.solve(st.A, b0a), np.linalg.solve(st.Bd, b0d))
        u, k, ok = st.newton(u, xg, x0)
        assert ok
        xg = st.x_of(x0[0], x0[1], u)
    return u, xg

U0, X0 = settle()
print(f"整定终态: δ={U0[0]:.6f} Ω={U0[1]:.6f} x_pi={U0[2]:.6f} P={U0[3]:.6f} "
      f"U_dc={X0[1][0]:.6f} |U2|={abs(X0[0][2]):.5f}")

# ---------------------------------------------------------------- 运行
T = 0.30
SCHED = [(0.05, 'PM', 0.62), (0.10, 'UREF', 1.05)]

def run(dt, scheme, keep=False):
    global PM, UREF
    PM, UREF = PM0, 1.0
    st = Step(dt)
    u = np.array(U0, float); x = (X0[0].copy(), X0[1].copy())
    n = int(round(T/dt)); tr = np.zeros((n+1, 4)); defect = 0.0; nb = 0; blown = False
    tr[0] = [u[0], u[1], x[1][0], u[3]]
    for i in range(n):
        t = i*dt
        for tt, key, val in SCHED:
            if t < tt <= t+dt: globals()[key] = val
        b0a, b0d = history(dt, x[0], x[1])
        x0 = (np.linalg.solve(st.A, b0a), np.linalg.solve(st.Bd, b0d)); nb += 1
        un, xn = u.copy(), (x[0].copy(), x[1].copy())
        if scheme == 'newton':
            u, k, ok = st.newton(un, xn, x0); nb += k     # 不计入 Newton, 保守计为一次回代
            x = st.x_of(x0[0], x0[1], u)
        else:
            u = st.predict(un, xn)
            for _ in range(scheme + 1):                   # 交错: k+1 次"解网络-更新器件"
                xa = st.x_of(x0[0], x0[1], u)
                v = st.device_solve(un, xn, xa[0], xa[1])
                u = np.array([v[0], v[1], v[2], v[3], 2*v[3], 0.0, (v[3]-PLOSS)/xa[1][0]])
                nb += 1
            x = st.x_of(x0[0], x0[1], u)
            defect = max(defect, abs((u[3]-PLOSS) - u[6]*x[1][0]))   # 功率平衡的违反量
        tr[i+1] = [u[0], u[1], x[1][0], u[3]]
        if not np.all(np.isfinite(tr[i+1])) or abs(x[1][0]) > 50:
            blown = True; n = i+1; break
    return tr, n, defect, nb, blown

def main():
    t0 = time.time()
    ref, nref, _, _, _ = run(2e-5, 'newton')
    print(f"参考解: Δt=2e-5, {nref} 步, {time.time()-t0:.1f}s")
    print(f"  终态 (δ, Ω, U_dc, P) = {np.round(ref[-1], 6)}")
    print(f"  稳态校验: U_dc={ref[-1,2]:.5f} (Uref={UREF})  P_dc={ref[-1,3]-PLOSS:.5f} "
          f"U_dc²/R={ref[-1,2]**2/RDL:.5f}")

    print(f"\n{'='*84}")
    print(f"实验 A: 交错的稳定域   (C_dc=2mF, 控制环 τ=C/β=1.6ms, 理论界 Δt<2C/β=3.2ms)")
    print(f"{'='*84}")
    print(f"表中为每步「功率平衡违反量」的最大值 |(P-P_loss) - I_dc·U_dc|; Newton 为 0(结构上满足)")
    print(f"  判读: 1e-3 量级 = 肉眼不可见; 1e-1 以上已失去物理意义; 表值越大即越接近发散。")
    print(f"\n{'Δt[ms]':>7} | " + " ".join(f"{'交错 k='+str(k):>13}" for k in (0,1,2))
          + f" | {'Newton |U_dc 误差|':>18}")
    rows = {}
    for dtms in [0.5, 1, 1.5, 2, 2.5, 3, 3.5, 4, 5, 8, 10, 20]:
        dt = dtms*1e-3; line = f"{dtms:7.2f} |"
        for k in (0, 1, 2):
            tr, n, defect, nb, blown = run(dt, k)
            rows[(dtms, k)] = (tr, defect, n, nb, blown)
            line += f" {(('%.2e' % defect) if not blown else '发散'):>13}"
        trn, nn, _, nbn, _ = run(dt, 'newton')
        idx = np.minimum(np.round(np.arange(len(trn))*dt/2e-5).astype(int), len(ref)-1)
        en = np.max(np.abs(trn[:,2] - ref[idx,2]))
        rows[(dtms, 'n')] = (trn, en, nn, nbn, False)
        print(line + f" | {en:18.2e}")

    print(f"\n{'='*84}")
    print(f"实验 B: 每步等价的线性回代次数")
    print(f"{'='*84}")
    print(f"  交错格式每迭代一次都要重组 b 再做一次回代; Newton 用界面灵敏度 S 时每步只需回代 1 次。")
    print(f"  「Newton 朴素」= 不预存 S、每次迭代用一次回代时的对比口径。")
    print(f"\n{'Δt[ms]':>7} | {'Newton+S':>9} {'Newton朴素':>11} {'交错 k=0':>9} {'k=1':>7} {'k=2':>7} | {'Newton 平均迭代':>15}")
    for dtms in [1, 5, 10, 20]:
        trn, _, nn, nbn, _ = rows[(dtms,'n')]
        avg = (nbn - (nn+1))/nn
        s = f"{dtms:7.2f} | {1.0:9.2f} {nbn/(nn+1):11.2f}"
        for k in (0,1,2):
            _,_,n_,nb_,_ = rows[(dtms,k)]
            s += f" {nb_/(n_+1):9.2f}" if k==0 else f" {nb_/(n_+1):7.2f}"
        print(s + f" | {avg:15.2f}")

    # ---------------- 图 ----------------
    os.environ.setdefault('MPLCONFIGDIR', '/tmp/mplcfg')
    import matplotlib; matplotlib.use('Agg')
    from matplotlib import font_manager
    for f in ('/System/Library/Fonts/Hiragino Sans GB.ttc',
              '/System/Library/Fonts/Supplemental/Arial Unicode.ttf'):
        if os.path.exists(f):
            font_manager.fontManager.addfont(f)
            matplotlib.rcParams['font.family'] = font_manager.FontProperties(fname=f).get_name()
            break
    matplotlib.rcParams['axes.unicode_minus'] = False
    import matplotlib.pyplot as plt

    fig, (ax1, ax2) = plt.subplots(1, 2, figsize=(11.5, 4.2))
    dtms = 10; dt = dtms*1e-3
    trn = rows[(dtms,'n')][0]
    ax1.plot(np.arange(len(trn))*dt*1e3, trn[:,2], 'k-', lw=2.2, label='Newton (收敛)')
    for k, ls in [(0,'--'), (1,':'), (2,'-.')]:
        tr = rows[(dtms,k)][0]
        ax1.plot(np.arange(len(tr))*dt*1e3, tr[:,2], ls, lw=1.4, label=f'交错 k={k}')
    ax1.axhline(UREF, color='gray', lw=0.8, ls='--')
    ax1.set_xlabel('t [ms]'); ax1.set_ylabel('$U_{dc}$ [pu]')
    ax1.set_title(f'直流电压: Δt = {dtms} ms'); ax1.legend(fontsize=8); ax1.grid(alpha=.3)
    ax1.set_ylim(-0.3, 2.3)

    dts = np.array([0.5, 1, 1.5, 2, 2.5, 3, 3.5, 4, 5, 8, 10, 20])
    for k, mk in [(0,'o'),(1,'s'),(2,'^')]:
        e = [rows[(d,k)][1] if not rows[(d,k)][4] else np.nan for d in dts]
        ax2.semilogy(dts, e, mk+'-', ms=4, label=f'交错 k={k}')
    ax2.semilogy(dts, [rows[(d,'n')][1] for d in dts], 'k*--', lw=1.8, ms=6,
                 label='Newton (仅离散误差, 无缺陷)')
    ax2.axvline(2*CDC/BETA*1e3, color='r', ls=':', label=r'$\Delta t = 2C_{dc}/\beta$')
    ax2.set_xlabel('$\\Delta t$ [ms]'); ax2.set_ylabel('每步耦合缺陷 (交错) / 离散误差 (Newton)')
    ax2.set_title('稳定域与收敛性'); ax2.legend(fontsize=8); ax2.grid(alpha=.3, which='both')
    plt.tight_layout(); plt.savefig('coupling-newton.png', dpi=130)
    print("\n图: coupling-newton.png")

if __name__ == '__main__':
    main()
