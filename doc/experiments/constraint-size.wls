(*
  「一步到位」约束化简的表达式规模试验
  ------------------------------------
  电路：m 节梯形网络，首端为恒压源 es，每节一个串联电阻 R，
        节点对地并联 L（第 1,3,5… 节）或 C（第 2,4,6… 节）。
  方程：动态相量 + 隐式欧拉（见 doc/simulation.md）：
        I_{n+1} = C/dt (U_{n+1} - U_n) + j om C U_{n+1}
        U_{n+1} = -L ((I_{n+1} - I_n)/dt + j om I_{n+1})
  方法：把 n 时刻的状态量当作符号参数，对 n+1 时刻的线性约束组做符号求解，
        统计每个未知量表达式的 LeafCount（叶子数，越小越简单）。

  运行：wolframscript -file experiments/constraint-size.wls
  输出：同目录 constraint-size.out
*)

ClearAll["Global`*"];

(* m 节梯形网络的支路表：{类型, 起点, 终点, 支路电流名, 参数名}，节点 0 为地 *)
Ladder[m_] := Module[{br},
  br = {{"V", 0, 1, "i0", "es"}};
  Do[
    AppendTo[br, {"R", i, i + 1, "ir" <> ToString[i], "r" <> ToString[i]}];
    If[OddQ[i],
      AppendTo[br, {"L", i + 1, 0, "il" <> ToString[(i + 1)/2],
                    "l" <> ToString[(i + 1)/2]}],
      AppendTo[br, {"C", i + 1, 0, "ic" <> ToString[i/2],
                    "c" <> ToString[i/2]}]],
    {i, 1, m}];
  br];

(* 组装 M x = 0；列顺序 = 支路电流、节点电压、状态量（状态量放最后，保持自由） *)
BuildSystem[nodes_, branches_] := Module[{cur, states, eqs, kcl, vars, all, bb, A},
  vv[0] = 0;
  cur = Symbol /@ branches[[All, 4]];
  states = Union@Flatten@Map[
     Switch[#[[1]],
       "L", {Symbol[#[[4]] <> "n"]},
       "C", {Symbol[#[[4]] <> "n"]},
       _, {}] &, branches];
  eqs = Map[
     Function[b,
      Switch[b[[1]],
       "R", vv[b[[2]]] - vv[b[[3]]] - Symbol[b[[5]]] Symbol[b[[4]]],
       "L", vv[b[[2]]] - vv[b[[3]]] +
            Symbol[b[[5]]] (Symbol[b[[4]]] - Symbol[b[[4]] <> "n"])/dt +
            I om Symbol[b[[5]]] Symbol[b[[4]]],
       "C", Symbol[b[[4]]] -
            (Symbol[b[[5]]]/dt + I om Symbol[b[[5]]]) (vv[b[[2]]] - vv[b[[3]]]) +
            Symbol[b[[5]]]/dt Symbol[b[[4]] <> "n"],
       "V", vv[b[[2]]] - vv[b[[3]]] - Symbol[b[[5]]]]],
     branches];
  kcl = Table[
     Sum[If[b[[2]] == k, Symbol[b[[4]]], 0] -
         If[b[[3]] == k, Symbol[b[[4]]], 0], {b, branches}],
     {k, nodes}];
  vars = Join[cur, Table[vv[k], {k, nodes}]];
  all = Join[vars, states];
  {bb, A} = CoefficientArrays[Join[kcl, eqs], all];
  {Normal[A], all, states}];

(* 解出 A_ns . x = -A_s . s，返回 {耗时, 各未知量的表达式} *)
SolveStep[{A_, vars_, states_}, rule_] := Module[{ns, An, As, t, xs},
  ns = Length[vars] - Length[states];
  An = A[[All, 1 ;; ns]] /. rule;
  As = A[[All, ns + 1 ;;]] /. rule;
  t = AbsoluteTiming[xs = LinearSolve[An, -As . states]][[1]];
  {t, Together /@ xs}];

(* 用随机数值核对符号解：把参数与状态量都代入数值后与直接数值求解比较 *)
CheckSolution[{A_, vars_, states_}, xs_, rule_] := Module[
  {ns, numRule, An, As, sval, pr},
  ns = Length[vars] - Length[states];
  numRule = Join[rule,
    Thread[{r1, r2, r3, r4, r5, l1, l2, l3, c1, c2, c3} ->
      RandomReal[{0.2, 3}, 11]],
    {dt -> 0.01, om -> 314.0, es -> 1.}];
  An = A[[All, 1 ;; ns]] /. numRule;
  As = A[[All, ns + 1 ;;]] /. numRule;
  sval = Thread[states -> RandomComplex[{-1 - I, 1 + I}, Length[states]]];
  pr = Join[numRule, sval];
  Max[Abs[LinearSolve[An, -As . (states /. pr)] - (xs /. pr)]]];

(* 科学计数法字符串，避免 ScientificForm 的排版换行 *)
FmtNum[x_] := Module[{e, m},
  If[x == 0., Return["0"]];
  e = Floor[Log10[Abs[x]]];
  m = x/10^e;
  ToString[NumberForm[m, {3, 2}]] <> "e" <> ToString[e]];

SeedRandom[42];
numRLC = Thread[{r1, r2, r3, r4, r5, l1, l2, l3, c1, c2, c3} ->
   RandomReal[{0.2, 3}, 11]];
variants = {
  {"all symbolic", {}},
  {"R,L,C numeric", numRLC},
  {"all numeric", Join[numRLC, {dt -> 0.01, om -> 314.0}]}};

report = {};
Do[
  sys = BuildSystem[m + 1, Ladder[m]];
  AppendTo[report,
    "m=" <> ToString[m] <> "  (nodes " <> ToString[m + 1] <> ", unknowns " <>
    ToString[Length[sys[[2]]] - Length[sys[[3]]]] <> ", states " <>
    ToString[Length[sys[[3]]]] <> ")"];
  Do[
    {label, rule} = v;
    {t, xs} = SolveStep[sys, rule];
    err = CheckSolution[sys, xs, rule];
    AppendTo[report,
      StringPadRight[label, 16] <>
      " solve=" <> ToString[NumberForm[t, {5, 3}]] <> " s" <>
      "   maxLeaf=" <> ToString[Max[LeafCount /@ xs]] <>
      "   totalLeaf=" <> ToString[Total[LeafCount /@ xs]] <>
      "   bytes=" <> ToString[Total[ByteCount /@ (ToString[#, InputForm] & /@ xs)]] <>
      "   check=" <> FmtNum[err]],
    {v, variants}];
  AppendTo[report, ""],
  {m, 2, 5}];

result = StringRiffle[report, "\n"];
Print[result];
outDir = If[$InputFileName === "", Directory[], DirectoryName[$InputFileName]];
Export[FileNameJoin[{outDir, "constraint-size.out"}], result, "Text"];
