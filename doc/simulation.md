# 仿真方法文档

本文记录ccineud的特性文档。不应包含任何代码上的实现细节，后者应写在`implementations.md`中

## 数学模型
本节讨论仿真用到的数学模型

### 直-交分解与动态相量
考虑参数化
$$a(t) = A_{\rm dc}(t) + \mathrm{Re}(A_{\mathrm ac}(t) e^{j\phi(t)}), \qquad \phi'(t) = \omega(t)$$
其中$a$为电流或电压，$A_{\rm dc}$为直流分量（实数），$A_{\rm ac}$交流分量的包络线，$\omega$为一选定的参考频率。注意该参数化存在规范变换
$$\omega' = \omega + \omega_s , \qquad \phi' = \phi + \phi_s , \qquad \dot\phi_s = \omega_s, \qquad A_{\rm ac}' = A_{\rm ac} e^{-j\phi_s}$$
这使得可以在仿真过程中随时更新参考频率$\omega$，让时间步长不再受额定频率的限制，转而由包络线最快的动态决定。

显然，只要方程是线性的，我们就令$A_{\rm dc}$和$A_{\rm ac}$分别满足方程，对于后者要做替换
$$\frac{\mathrm d}{\mathrm dt} \to \frac{\mathrm d}{\mathrm dt} + j\omega$$
这样$a(t)$就满足方程了。比如，对于电容有
$$I_{\rm dc} = C\dot U_{\rm dc}, \qquad I_{\rm ac} = C\left(\dot U_{\rm ac} + j\omega U_{\rm ac}\right)$$
这是因为线性电路对于每个频率分量是独立的，因此在线性电路中直流和交流分量可处理为两个独立的通道。原则上可以引入任意个频率分量，但更多频率分量没有必要。

仿真时每隔一段时间就将参考频率更新为所有电流电压交流成分的频率的平均值，其中绝对频率为$\omega+\mathrm{Im}(\dot A_{\rm ac} / A_{\rm ac})$。

相角$\phi$应始终维护
$$\phi(t) = \int_0^t\omega(t)\mathrm dt \implies \phi_{n + 1} = \phi_n + \omega_n\Delta t_n$$
因为仿真过程中会更新$\omega$和时间步长。在改变参考频率时，直接改$\omega$即可，不需要修改其他任何量。

### 功率
电功率可表示为
$$\begin{align*}
    P & = ui = \left[U_{\rm dc} + \frac{U_{\rm ac}e^{j\phi} + U_{\rm ac}^\ast e^{-j\phi}}{2}\right]\left[I_{\rm dc} + \frac{I_{\rm ac}e^{j\phi} + I_{\rm ac}^\ast e^{-j\phi}}{2}\right]\\
    & = U_{\rm dc}I_{\rm dc} + \frac12\mathrm{Re}(U_{\rm ac}I_{\rm ac}^\ast) + \mathrm{Re}\left[(U_{\rm ac}I_{\rm dc} + U_{\rm dc}I_{\rm ac})e^{j\phi}\right] + \frac12\mathrm{Re}(UI e^{j2\phi})
\end{align*}$$
前面两项为直流分量，后面两项为交流分量。

### 三相
三相分别作为三条独立线路进行仿真。

### 电阻-互感网络
互感网络给电阻、电感、完全耦合变压器、输电线的互感部分提供了统一的模型。这种网络有n对输入输出，每对的输入输出电流都相等。设这些输入输出之间的电压为$\vec u$，电流为$\vec i$，则
$$\vec u = \mathbf R\vec i + \mathbf L\dot{\vec i}$$
其中$\mathbf R$为电阻，为对角阵；$\mathbf L$为电感矩阵。仿真开始前先对$\mathbf L$做静态分析。对增广矩阵$[\mathbf L, \mathbf 1]$做高斯消元得上三角阵。左边为0的行给出电压间的代数约束，其余每行各给出一个状态量和电流约束。以两端完全耦合变压器$\mathbf L = L_m\vec N\vec N^T, \mathbf R = 0$为例
$$\left(\begin{array}{cc|cc}
    N_1^2 & N_1N_2 & 1 & 0\\
    N_1 N_2 & N_2^2 & 0 & 1
\end{array}\right) \implies \left(\begin{array}{cc|cc}
    1 & \frac{N_2}{N_1} & \frac{1}{N_1^2} & 0\\
    0 & 0 & -\frac{N_2}{N_1} & 1
\end{array}\right)$$
第二行给出电压的变比约束$(N_2 / N_1)u_1 = u_2$，第一行给出
$$\dot i_1 + \frac{N_2}{N_1}\dot i_2 = \frac{u_1}{N_1^2 L_m}$$
因此有状态量$s$及其运动方程
$$s = i_1 + \frac{N_2}{N_1}i_2, \qquad \dot s = \frac{u_1}{N_1^2 L_m}$$
这其实就是磁通$\phi_m$和磁势平衡。

在实际计算中为了尽量避免浮点数误差影响分析，输入参数取$l_0$和$\mathbf L_0$，令$\mathbf L = l_0\mathbf L_0$，高斯消元只对$\mathbf L_0$计算。这样对于完全耦合变压器，如果变比$N_2 / N_1$为整数，则消元过程中增广矩阵左边只会出现整数。

如果某个状态量直接等于某个电流（比如$\mathbf L$可逆），则直接以电流为状态量，不另外引入状态量和电流约束。

### 电容网络
电容网络为多端口网络。任选一个端口为参考端口，其余为输入端口，设输入端口相对于参考端口的电压为$\vec u$，输入电流为$\vec i$，那么
$$\vec i = \mathbf C\dot{\vec u}$$

### 电阻网络
对于只由电阻构成的网络，选一个端子为参考端，设$\vec u$为其他端子相对于该参考端的电压，$\vec i$为输入电流，则
$$\vec u = \mathbf R\vec i$$

### 接地
大地不是理想等电位面：相距较远的两个接地点之间，返回电流要流经土壤，因此存在电位差。工频下这一段土壤表现为纯电阻——土壤的弛豫时间$\varepsilon\rho$（$\rho$为土壤电阻率）只有纳秒量级，所以对地电容、接地引线电感只在雷击、操作过电压等暂态问题中才有意义。

接地可描述为将接地点都接入同一个电阻网络，将参考端子悬空并设为电压参考点。

均匀土壤中半球形接地极（半径$a$）的自电阻约为$\rho/(2\pi a)$，相距$d_{ij}$的两极互电阻约为$\rho/(2\pi d_{ij})$。互电阻随距离衰减很慢，所以一般来说不能把各接地点看成各自独立地接到同一个零电位上。对$\mathbf R_g$可取近似：忽略互电阻，只保留自电阻：$\mathbf R = \mathrm{diag}(\vec R)$，等效于所有接地点各自经一个电阻接到同一个电压参考点。这一档已经能给出零序电流分配和地电位升，且与下文的参考点方案直接兼容。

注意接地与电压参考点是两回事。本文显式区分两者，「接地」一律指接到上面说的接地网络。电压参考点一定不会接地，因为连通岛中只能有一个参考点，这个参考点已选为接地网络的悬空端子。

### 发电机
发电机采用经典二阶模型
$$J\dot\Omega = T_m(\Omega) - T_e(\Omega) - T_D(\Omega)$$
其中
$$\begin{align*}
    T_m & = \mathrm{min}\left(\frac{P_m}{\Omega}, T_{m, \mathrm{max}}\right) - k_g(\Omega - \omega_{\rm ref}),\\
    T_e & = \frac{P_e}{\Omega},\\
    T_D & = D\Omega .
\end{align*}$$
$P_m$为机械功率，常数。$T_{m, \mathrm{max}}$为最大转矩，用于避免$\Omega$过小时的发散。$k_g$设和$\omega_{\rm ref}$为调速器相关量。转子极对数为$p$，则电角速度$\omega_e = p\Omega$，电相位$\phi_e = \int_0^t\omega_e\mathrm{d}t$。电动势和电压可表示为
$$\begin{align*}
    u &= -e = \frac{\mathrm d}{\mathrm dt}(\Phi\sin\phi_e) = \omega_e\Phi\cos\phi_e = \mathrm{Re}(\omega_e \Phi e^{j\phi_e})
\end{align*}$$
因此电压相量为$U = \omega_e \Phi e^{j\delta}$，其中$\delta = \phi_e - \phi$，$\dot\delta = p\Omega - \omega$，$\Phi$为常量。三相的另外两相其相位分别取$\delta \pm \frac23\pi$。

电磁转矩为
$$\begin{align*}
    T_e & = \frac{P_e}{\Omega} = \frac{1}{\Omega}ui = p\Phi \frac{e^{j\phi_e} + e^{-j\phi_e}}{2}\frac{Ie^{j\phi} + I^\ast e^{-j\phi}}{2}\\
    & = \frac12 p\Phi\mathrm{Re}\left[(Ie^{j2\phi} + I^\ast)e^{j\delta}\right]
\end{align*}$$
忽略瞬态相
$$T_e \approx \frac12 p\Phi\mathrm{Re}(I^\ast e^{j\delta})$$
三相时，还需要加上另外两相
$$T_e \approx \frac12 p\Phi\mathrm{Re}(I_A^\ast e^{j\delta} + I_B^\ast e^{j(\delta + (2/3)\pi)} + I_C^\ast e^{j(\delta - (2/3)\pi)})$$
当三相对称时，瞬态项相互抵消，上式变为精确等式。

发电机状态量为$\Omega, \delta$。

在仿真中使用交错格式，即先用
$$\delta_{n + 1}^{(0)} = \delta_n + (p\Omega_n - \omega)\Delta t$$
得到的电动势求解电气部分，这样电气部分就完全是线性的了。然后再带回摆动方程更新$(\Omega, \delta)$。这样迭代0-2次。

### 断路器
由于电路中有电感，其电流不能突变，所以不能将断路器处理为理想开关。

处理为理想开关串小电阻，然后并联小电容。

### 输电线
考虑n相无漏电导电报方程
$$\frac{\partial\vec u}{\partial x} = -\mathbf R\vec i - \mathbf L\frac{\partial\vec i}{\partial t}, \qquad \frac{\partial\vec i}{\partial x} = -\mathbf C\frac{\partial\vec u}{\partial t}$$

截取一段，可以发现相当于n相$\Pi$型网络，中间为电阻-互感网络，两端为参考端口接地的电容网络。这里的接地指接到上面「接地」一节提到的接地网络上。

### 原语
我们将仿真中使用的原语总结如下：
* 电容
* 电阻
* 电阻-互感网络
* 发电机
* 理想开关
* 电阻网络
* 电容网络

### 其他特性
下面为计划加入的特性，但第一版先不实现：
* 告警与保护跳闸
* 设备额定工作条件，超出后会损坏
* 直流输电
* 新能源电站

## 仿真方法

发电机以电动势为$E$的理想电压源参与电气部分，其转子状态 $(\Omega, \delta)$ 不进入线性系统，而是在电气部分求解之后由摆动方程更新（见「发电机」一节）。对于这部分电气网络，不采用通常电路仿真的导纳矩阵方法，而采用支路电流法写出线性系统然后 LU 分解求解。方程可以写为
$$\mathbf K \vec x_{n + 1} = \vec b(\vec x_n, \vec z_n)$$
其中 $\vec x_{n+1}$ 为下一时刻的待求量，$\vec z$为需要的其他源项，比如发电机，恒流负荷等。$\vec x$ 的结构为
$$\vec x = (\vec U_{\rm nodes} \quad \vec I_{\rm branches} \quad \vec S)^T$$
$\vec U_{\rm nodes}$ 和 $\vec I_{\rm branches}$ 分别为所有节点电压和支路电流，$\vec S$为状态量。$\vec b$ 中保存了上一步完整的支路电流和节点电压，因为有些离散格式，比如梯形法，需要用到上一步的电压和电流数据，而不只是状态量。$\vec b$ 只有 L/C 支路行、变压器行和源行非零；KCL 行和电阻支路行恒为 0，因为所有激励都以支路变量的形式进入方程。

正因为 $\vec b$ 保存了上一步的完整电气解，所以电容不再需要单独保存状态量，互感网络可以在需要的时候直接将电流当状态量。这样避免了引入额外的状态量：线性系统内需要单独求解的状态量只有变压器的$\Phi_m$。发电机的 $(\Omega, \delta)$ 在系统外更新，算出$E$后通过$\vec z$进入线性系统。

生成$K$时需要保证$K$为方阵，所以每个元件引入的未知量个数需要等于它引入的方程个数。容易验证这是满足的：

|元件 |新增未知量|新增方程|备注|
|:--:|:------:|:-----:|:--:|
|非参考节点|电压|KCL||
|参考节点|无（电压恒为0）|无|每个连通岛一个参考节点|
|电阻/导线|电流|欧姆定律||
|电容|电流|电容方程|状态量（电压）为两端节点电压差，可从上一步的 $\vec x$ 取出|
|电阻-互感网络|n个电流，$\mathrm{rnk}(\mathbf L)$个状态|$(n - \mathrm{rnk}(\mathbf L))$个电压约束，$\mathrm{rnk}(\mathbf{L})$个状态-电压方程，$\mathrm{rnk}(\mathbf L)$个状态-电流约束|同时描述电感，变压器。状态可能直接取为电流|
|恒压源/发电机|电流|电压约束 $U_a - U_b = U_E$|发电机的$U_E$由$\delta^{(0)}$ 给出|
|恒流源|电压|电流约束 $I = I_0$||

注意参考点是代数上的规范选择，与物理上的「接地」是两回事，见「参考点与接地」。参考节点不能列KCL方程，因为其电流守恒已经自动满足了（将整个除了参考节点外的电路视为一个复合节点然后用广义KCL）。同样，任何包含参考点的复合节点也不需要列KCL，比如接地网络就不需要，而输电线网络则需要。

方阵只是必要条件，还需要保证 $K$ 非奇异。若按「参考点与接地」把大地作为普通节点，则含大地节点的岛以大地节点为参考点，不含大地节点的浮地岛任选一个节点作参考点。此外还要检查电路图是否存在下面几点，如果有就报错：
* 不允许理想电压源回路和零阻抗回路；
* 变压器 $L_m$ 必须有限，否则 $\Phi_m$ 没有对应方程；

断路器不是基本元件，可由电容、理想开关，小电阻表示。

LU 分解使用通常的两步：
* 符号分解：按非零模式选一个填充最少的消元顺序，得到 `SymbolicLu`（消元顺序、L/U 的非零模式、工作区）。只与网络结构有关。
* 数值分解：填入当前数值做分解。

因此：

|变化|需要重做|
|:--:|:------:|
|拓扑（断路器、增删元件）|符号分解 + 数值分解|
|R、L、C、$\Delta t$、$\omega$、积分格式切换|只重做数值分解（复用 `SymbolicLu`）|
|源、负荷、上一步状态|只重算 $\vec b$|

$R$、$L$、$C$、$\Delta t$、$\omega$ 都出现在 $K$ 的系数里（$2L/\Delta t$、$j\omega L$、$2C/\Delta t$、$j\omega C$、$R$），所以它们改变时必须重做数值分解。仿真步中只需要用分解好的 L/U 做三角回代。部分主元的行交换会改变填充模式，所以符号阶段算出的模式只是一个上界；若要严格复用，可使用静态主元或固定消元顺序。

数值格式选择隐式欧拉和梯形法的混合：平时用梯形法，改变电路（如开合断路器）后的一段时间用隐式欧拉，因为梯形法在电路突变时有非物理振荡，但它精度更高。积分格式切换会改变 $K$ 的系数（$2/\Delta t \leftrightarrow 1/\Delta t$），切换点需要重做一次数值分解。
