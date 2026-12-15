# AI-First 参数化 3D CAD 引擎与软件架构设计文档（`cad-engine`）

- **文档状态**：待用户审阅确认
- **日期**：2026-12-15
- **项目工作目录（暂定）**：`C:\Users\joysa\.gemini\antigravity\scratch\cad-engine`
- **选定技术路线**：方案 B（Rust 核心引擎 + C++ FFI 接入 OCCT / `libslvs` + 原生 MCP + Tauri v2 / Three.js 轻量视口 + 无头 `wgpu` 离屏渲染）

---

## 1. 意图与背景（Intent & Why）

本项目旨在构建一套 **AI 优先（AI-first）的工业级参数化 3D 机械 CAD 引擎与软件**，作为 SolidWorks 在“AI 驱动设计、创建与迭代修改图纸”场景下的高性能替代方案。

当前使用 AI 控制 SolidWorks 存在根本性的架构瓶颈：
1. **启动与调度极重**：SolidWorks 强耦合庞大桌面 GUI，启动慢、内存占用高，无法作为轻量化、低延迟服务被 AI 并发或高频调用。
2. **单线程重建卡顿**：参数修改与装配重建阻塞 UI 线程，AI 多轮“尝试—校验—修正”闭环延迟极高。
3. **自动化接口脆且拓扑命名易碎**：COM / VBA 接口在无头环境下不稳定；且 AI 修改上游尺寸时，下游面/边引用极易因序号漂移而批量报错，缺乏面向 AI 的结构化错误诊断与视觉自检通路。

**核心设计目标**：
- 提供 **SolidWorks 级别的 3D B-Rep 实体建模与装配体能力**；
- 通过 **原生内置 MCP（Model Context Protocol）Server** 让 AI 以原子事务、语义拓扑定位、增量重建和离屏视觉自检高速稳定地建模与改图；
- 采用**“先做形态 C（无头引擎 + MCP + 轻量交互视口），再平滑演进到形态 A（完整交互桌面 CAD 软件）”**的两阶段演进策略，并从第一天起以严格的内核/前端解耦确保 Phase 2 无需推翻重写。

---

## 2. 工作规模与阶段演进（Sizing & Phased Strategy）

本项目属于**大型多子系统工程项目**，涉及 C++/Rust 跨语言内核桥接、2D 约束求解、拓扑持久命名（TNP）、DAG 增量重建、3D 装配体配合求解、无头渲染以及桌面端 3D 交互视口。

### 分阶段策略
- **Phase 1（形态 C：无头核心引擎 + 原生 MCP + 轻量交互视口）**：拆分为 **5 个可独立验证的里程碑（M0–M4）** 推进，先打通 AI 全自动建模闭环与轻量交互验收，覆盖完整 SolidWorks 级 3D 实体建模与装配体能力。
- **Phase 2（形态 A：完整桌面 CAD 软件）**：在 Phase 1 稳定的 `cad-doc` 内核引擎之上，直接扩展 `apps/viewport`（Tauri v2 + React），补齐完整手绘 2D 草图工具、约束可视化拖拽、Ribbon/属性管理器面板与交互式装配体拖拽配合，内核代码零重写。

### C → A 解耦铁律
> **所有模型创建、参数修改、特征操作、装配配合、撤销/重做、拓扑查询与选择集同步，都必须经过 `cad-doc` 暴露的强类型 Command / Query Kernel API。**
> Phase 1 的 `cad-mcp`（MCP Server）与 Phase 2 的桌面端完整 GUI 调用的是**完全同一套**命令与查询接口；MCP 层与 UI 层严禁包含任何几何计算、约束组装、TNP 追踪或特征树调度逻辑。

---

## 3. 目标、非目标与反目标（Goals, Non-Goals, Anti-Goals）

### 3.1 目标（Phase 1 / V1）

1. **SolidWorks 级核心 3D B-Rep 建模能力**
   - **基准系统**：基准面（三基准面、偏置、角度、三点、点法向、过线面角、曲面切面）、基准轴、基准点、局部坐标系。
   - **完整 2D 参数化约束草图**：
     - 实体：点、直线、构造线（辅助线）、圆、圆弧（三点/圆心起点终点/切弧）、矩形（角点/中心）、腰形槽（直槽/弧槽）、正多边形、B 样条曲线（控制点/插值点）、文本轮廓（后续按需扩展）、外部 3D 边/点投影引用（`ConvertEntities`）。
     - 约束：重合、水平、垂直、平行、互相垂直、相切、同心、等长/等半径、中点、对称、点在线上/圆上、固定；尺寸约束（两点距离、点线距、平行线距、水平/竖直尺寸、角度、半径、直径）。
     - 求解诊断：输出自由度 `dof`、欠约束/全约束/过约束状态及冲突约束 ID 列表；支持草图自动闭合轮廓环（外环 + 内孔环）提取。
   - **核心实体特征**：
     - 拉伸增料 / 拉伸切除（盲孔给定深度、贯通、双向贯通、成形到下一面、成形到指定面/顶点、两侧对称、双向独立深度、拔模角度、薄壁拉伸）；
     - 旋转增料 / 旋转切除（支持角度与双向旋转）；
     - 扫描增料 / 扫描切除（单轮廓 + 路径曲线 + 可选引导线，支持保持法向/随路径扭转）；
     - 放样增料 / 放样切除（多截面轮廓 + 起始/终止相切约束 + 引导线/中心线）；
     - 圆角（定半径、变半径、面圆角、全圆角）；倒角（距离-距离、距离-角度、顶点倒角）；
     - 抽壳（等壁厚、多面开口移除、向内/向外）；
     - 拔模（中性面拔模、分型线拔模）；
     - 筋（Rib：垂直/平行草图面、两侧对称/单侧厚度、带拔模）；
     - 异型孔向导（直孔、沉头孔、埋头孔、锥形孔 + 螺纹规格元数据标签，供模型属性与导出使用）；
     - 阵列与镜像（线性阵列单向/双向含实例跳过、圆周阵列含等间距/总角度、草图驱动点阵列、平面镜像特征或实体）；
     - 显式多实体管理与布尔运算（并 `Fuse`、差 `Cut`、交 `Common`、多实体分割 `Split`）。
   - **导入模型基础直接编辑**：针对外部导入的 STEP 实体（无历史树），支持选面新建草图增减料、偏置/移动面（`OffsetFace`）、删除面并自动修补（`DeleteFace` / `BRepAlgoAPI_Defeaturing`）、边倒角与圆角。

2. **特征历史树（DAG）与拓扑持久命名（TNP）**
   - 有序参数化特征树，支持回滚条（Rollback Bar）、特征压缩/解压（Suppress/Unsuppress）、依赖检查与安全重排序、全局参数表与数学表达式求值。
   - 基于 **OCCT 演进历史（`Generated`/`Modified`/`IsDeleted`）+ 分裂路径消歧 + 解析几何签名** 的持久 TNP 引用（`TopoRef`），确保修改上游参数后下游圆角、倒角、草图附着面不崩塌。
   - 基于输入哈希的 DAG 脏标记传播、增量重建与特征快照 LRU 缓存。

3. **装配体与配合求解器**
   - 支持多实体零件与多层级子装配体；零件定义（`PartDef`）与实例节点（`AssemblyNode`）分离，共享不可变 B-Rep 与显示网格。
   - 7 种核心 3D 刚体配合：`Fixed`（固定）、`Coincident`（重合/贴合与对齐方向）、`Concentric`（同轴）、`Parallel`（平行）、`Perpendicular`（垂直）、`Distance`（距离）、`Angle`（角度）。
   - 输出各实例剩余自由度 `dof` 与过约束冲突列表；支持广相 BVH + OCCT 精确干涉体积检测、最小间隙测量与装配体质量属性（体积、表面积、包围盒、质心、惯性张量）。

4. **文件与工业格式互操作**
   - 自有工程文件 `.scadproj`（可读可版本控制 JSON 模型定义 + 可选二进制 `.brep`/网格缓存边车）。
   - **STEP AP214 / AP242** 导入与导出（经 OCCT XCAF 保留装配层级、零件名称、实例名称与基础颜色属性）。
   - **STL**（ASCII/Binary，可配弦高/角度公差）与 **glTF 2.0 / GLB** 导出。

5. **AI 优先原生 MCP Server（`rmcp`）**
   - 同时支持 **`stdio`**（本地 Agent 零配置直连）和 **Streamable HTTP**。
   - 提供原子批量事务（`tx_apply` 出错自动回滚）、拓扑语义自检（`inspect_topology`）、声明式语义选择器自动钉死为持久化 `TopoRef`、无头 `wgpu` 离屏多视角/剖视/带 TNP 标注 PNG 截图（`render_view`）、以及读取视口中人工点选的实体 ID（`viewport_get_selection`）。

6. **轻量交互视口（形态 C）**
   - Tauri v2 + React + TypeScript + Three.js（WebGL2/WebGPU），通过 WebSocket 接收引擎增量二进制网格推送。
   - 支持真实 B-Rep 边线渲染、GPU Color-ID 精确点选面/边/实例并回显 TNP ID、查看特征树与全局参数、实时滑块/数值微调参数、拖动回滚条以及交互式剖切平面。

### 3.2 非目标（V1 明确不做）
- **2D 工程图出图与标注**：不生成三视图、剖视图、HLR 消隐投影、尺寸公差标注及 DXF / DWG 导出（用户已明确暂不需要）。
- **SolidWorks 私有二进制格式原生读写**：不逆向解析 `.SLDPRT` / `.SLDASM` / `.SLDDRW`，统一通过 STEP 与 SolidWorks 互操作。
- **专项工艺与仿真模块**：钣金折弯与展开、焊件型材库、A 级自由曲面（Class-A Surfacing）、FEA/CFD 仿真、CAM 刀路生成、离线光线追踪照片级渲染。
- **Phase 1 不做重度手工桌面编辑器**：完整 2D 鼠标交互绘图工具栏、约束图标可视化编辑、Ribbon 菜单、交互拖放装配约束留在 **Phase 2（形态 A）** 实现。
- **多人云端实时协同 / 多租户 SaaS 平台**。

### 3.3 反目标（必须规避的失败形态）
- **“伪参数化 / 脆性拓扑引用”**：直接用 OCCT `TopExp_Explorer` 遍历下标（如 `Face #12`）作为下游引用，导致改一个尺寸整棵树报错崩塌。
- **“对 AI 不友好的原始异常输出”**：只返回 `"Standard_ConstructionError"` 或布尔失败而不指出是哪个特征、哪条引用失效、哪些约束冲突或如何修复。
- **“引擎绑定 GUI 事件循环”**：MCP 查询或离屏渲染依赖打开前端窗口或阻塞在 GUI 主线程（重蹈 SolidWorks 卡顿覆辙）。
- **“全量暴力重算”**：改一个倒角半径却从特征 1 重新计算整棵树和整个装配体。
- **“跨 FFI 未捕获异常导致进程崩掉”**：C++ OCCT 异常或空指针直接跨越 `cxx` 边界触发 Rust abort，导致 MCP 会话丢失。

---

## 4. 约束与开发环境（Constraints & Environment）

### 4.1 目标平台与工具链前置（M0 必做）
- **目标平台**：Windows 10 / 11 x86_64 优先；所有核心 Rust Crate 与 C++ shim 代码保持跨平台（Linux / macOS）可移植性，不硬编码 Win32 API 到业务层。
- **本机现状与前置安装**：当前环境已安装 Miniconda（Python）、Node.js 与 Git；在 M0 阶段需安装：
  1. Rust 工具链（`rustup`，默认 `x86_64-pc-windows-msvc`）；
  2. Visual Studio 2022 Build Tools（包含 MSVC v143 C++ 工具集与 Windows SDK）；
  3. CMake >= 3.24 与 Ninja；
  4. LLVM / `libclang`（仅在需要 `bindgen` 生成特定 C 绑定时必需；若 `libslvs` 采用 `cc` 直接编译 C++ 源码则可省去）；
  5. **预编译 OpenCASCADE (OCCT) 7.8+ SDK**：通过环境变量 `OCCT_DIR` 指向预编译包（优先选用官方预编译包、conda-forge `occt` 或 vcpkg 预构建二进制），动态链接 `.dll` 并配置开发环境 `PATH` / 打包复制脚本，避免从零编译 OCCT 的数小时等待。

### 4.2 开源协议约束与求解器选型（已确认）
- **OpenCASCADE (OCCT)**：**LGPL-2.1-only with OCCT Exception**。采用动态链接（`.dll` / `.so`）既能大幅加快 Rust/C++ 增量编译速度，也符合合规要求。
- **`libslvs`（SolveSpace 约束求解器）**：**GPL-3.0-or-later**。
  - **已确认策略**：用户已明确本项目用于**团队内部使用**，不涉及对外闭源商业分发，因此 **V1 确认直接采用 `libslvs`** 作为 `SketchSolver`（2D 草图）与 `AssemblySolver`（3D 装配配合）的唯一求解后端，避免在 M1/M4 重复造轮子。
  - **模块化隔离**：仍在 `cad-sketch` 与 `cad-assembly` 中保留 `SketchSolver` / `AssemblySolver` trait 抽象边界，保证良好的可测试性与未来可替换性（如后续扩展自定义求解器或替代后端，上层特征树、TNP、MCP 与 UI 零改动）。

### 4.3 单位、坐标系与几何容差规范（默认设计决策）
- **内核内部统一单位**：长度固定为 **毫米 (`mm`)**，角度固定为 **弧度 (`rad`)**，质量单位默认 **千克 (`kg`)**（默认密度按材料表配置，缺省钢 `7.85e-6 kg/mm³`）。
- **MCP 与 UI 外部表示单位**：为了贴合机械工程直觉与减少 AI 换算错误，MCP JSON Schema 与 UI 默认使用 **毫米 (`mm`)** 与 **角度 (`deg`)**，并在 Schema 描述中显式注明单位；`cad-doc` 边界层统一完成 `deg ↔ rad` 转换。
- **坐标系约定**：右手笛卡尔坐标系，基准默认 `XY` 为水平面（Top）、`XZ` 为前视面（Front）、`YZ` 为右视面（Right），`+Z` 朝上（与 Three.js 渲染端相机控制通过统一视图矩阵对齐）。
- **几何容差**：OCCT 默认线性容差 `1e-6 mm`（内部 `Precision::Confusion()` 为 `1e-7` 量级，工程缝合/布尔校验按 `1e-5 ~ 1e-6 mm` 控制），角度容差 `1e-9 rad`。

---

## 5. 方案对比与选型（Approaches）

在架构定型前，首先排除了**“从零自研 B-Rep 内核或使用早期纯 Rust 内核（如 Truck / Fornjot）”**：B-Rep 中的变半径圆角曲面裁切、自交抽壳、复杂引导线扫掠/放样与工业级 STEP 兼容需要极其深厚的数值几何积累，早期纯 Rust 内核无法支撑“SolidWorks 级建模能力”目标。

在确立以 **OCCT（B-Rep）+ `libslvs`（约束求解）** 作为底层数值底座后，评估了以下三种工程架构：

| 维度 | 方案 A：Python 引擎编排 + OCP/libslvs + Web/Tauri | **方案 B：Rust 核心引擎 + C++ FFI (OCCT/libslvs) + Tauri/wgpu（已选）** | 方案 C：全栈 C++20 + Qt 桌面架构 |
| :--- | :--- | :--- | :--- |
| **核心优势** | 零本机编译启动，开发原型最快 | 最高并发调度与内存控制、编译期强类型协议、单一原生二进制、大装配上限极高，无痛演进为完整桌面 CAD | 无跨语言 FFI 摩擦，直接访问 OCCT 全部 C++ API |
| **主要代价** | GIL 与跨进程/多线程调度在千级零件大装配体下存在上限 | 前期需搭 MSVC/CMake/Rust 工具链并维护薄 C++ `cxx` 桥接层 | UI 与 MCP 生态开发效率显著低于 Rust + Web 技术栈，内存安全心智负担高 |
| **最终结论** | 未选（偏重快速原型） | **用户选定**：兼顾工业级稳定性、极高运行性能与 C→A 长期演进上限 | 未选（周期过长） |

---

## 6. 整体架构与 Rust Workspace 划分（Architecture & Workspace Layout）

### 6.1 仓库目录结构

```text
cad-engine/
├── Cargo.toml                  # Rust workspace 清单
├── cpp/
│   └── occt-shim/              # 精简 C++20 桥接层（通过 cxx 暴露给 Rust，封装 OCCT & 异常拦截）
│       ├── CMakeLists.txt
│       ├── include/
│       │   ├── shim_common.hpp
│       │   ├── shim_brep.hpp
│       │   ├── shim_history.hpp
│       │   ├── shim_mesh.hpp
│       │   └── shim_step.hpp
│       └── src/
├── crates/
│   ├── cad-types/              # 全局 ID、单位、TNP TopoRef、错误码、诊断结构、Serde/JsonSchema
│   ├── cad-kernel-occt/        # cxx FFI 桥接 + 安全 Rust B-Rep 原语/布尔/特征/XCAF/Mesh 封装
│   ├── cad-sketch/             # 2D 参数化草图模型、SketchSolver trait、libslvs 后端、闭合环提取器
│   ├── cad-tnp/                # 拓扑持久命名引擎（OriginTag + OCCT History 传播 + 分裂消歧 + 几何签名）
│   ├── cad-feature/            # 特征 DAG、全局参数/表达式求值器、增量重建、LRU 快照缓存
│   ├── cad-assembly/           # 装配树、共享实例化、AssemblySolver trait、BVH+OCCT 干涉/间隙/质量属性
│   ├── cad-doc/                # 文档聚合根、统一 Command/Query API、tx_apply 事务、Undo/Redo、.scadproj I/O
│   ├── cad-render/             # 无头 wgpu 离屏渲染器（供 MCP render_view 输出 PNG 与 TNP 标注叠加层）
│   ├── cad-mcp/                # 官方 rmcp SDK MCP 服务（stdio + Streamable HTTP）+ axum WebSocket 视口同步
│   └── cad-cli/                # 主程序入口（serve / export / render / inspect）
├── apps/
│   └── viewport/               # Tauri v2 + React + TypeScript + Three.js 轻量交互视口（Phase 2 演进为形态 A）
├── tests/                      # 集成测试、TNP 稳定性回归集、黄金 STEP 校验集
└── docs/
    └── superpowers/specs/      # 架构与模块设计文档
```

### 6.2 Crate 单向依赖图（DAG）

```text
                          ┌──────────────┐
                          │   cad-cli    │
                          └──────┬───────┘
                 ┌───────────────┼───────────────┐
                 ▼               ▼               ▼
          ┌────────────┐  ┌────────────┐  ┌────────────┐
          │  cad-mcp   │  │ cad-render │  │ apps/      │
          │(rmcp+ws)   │  │ (headless  │  │ viewport   │
          └─────┬──────┘  │  wgpu)     │  │ (Tauri/TS) │
                │         └─────┬──────┘  └─────┬──────┘
                └───────────────┼───────────────┘
                                ▼
                         ┌────────────┐
                         │  cad-doc   │ ◄── 唯一 Command/Query 边界（C → A 铁律）
                         └─────┬──────┘
                 ┌─────────────┼─────────────┐
                 ▼             ▼             ▼
          ┌─────────────┐ ┌───────────┐ ┌────────────┐
          │cad-assembly │ │cad-feature│ │ cad-sketch │
          └──────┬──────┘ └─────┬─────┘ └──────┬─────┘
                 │              │              │
                 │        ┌─────▼─────┐        │
                 │        │  cad-tnp  │        │
                 │        └─────┬─────┘        │
                 └──────────────┼──────────────┘
                                ▼
                       ┌─────────────────┐
                       │ cad-kernel-occt │ ◄── cxx FFI ──► cpp/occt-shim (OCCT DLL)
                       └────────┬────────┘
                                ▼
                         ┌────────────┐
                         │ cad-types  │
                         └────────────┘
```

### 6.3 并发与线程安全模型（多文档隔离并发）
- **多文档注册表与每文档 Actor（`DocRegistry` + `DocActor`）**：
  - `cad-doc` 维护全局 `DocRegistry`（`doc_id -> DocActorHandle`），支持同时打开并运行多个相互完全隔离的工程文档与 AI 会话；
  - **跨文档真正并行**：不同 `doc_id` 之间的写事务、特征树重建、草图求解、网格剖分与离屏渲染在工作线程池上互不阻塞、真正并行执行；
  - **单文档内写事务串行化**：每个 `doc_id` 对应独立的 `DocActor` 串行执行写事务（`Command` / `tx_apply`），保证该文档内部 `FeatureTree`、`AssemblyTree`、TNP 映射、`ActiveSelection` 与 `Undo` 栈的严格因果顺序；只读查询（`Query`、网格读取、属性查询）基于不可变版本快照（`Arc<EvaluatedDocSnapshot>`）无锁并发访问。
- **OCCT 线程隔离规则**：OCCT 并非所有全局静态状态（如部分内部共享缓存与信号处理）都无锁安全。因此设计采用 **专用后台内核线程池（`rayon` / 固定大小 Worker 池）**，遵循两项原则：
  1. 单个 `TopoDS_Shape` 在同一时刻仅在一个工作线程上被构建或修改；
  2. 多文档、多零件独立特征重建、不同零件的 `BRepMesh_IncrementalMesh` 网格剖分以及 `cad-render` 离屏渲染均在彼此独立的 OCCT Shape 实例上并行执行（**跨文档/跨零件并行，单零件内按 DAG 拓扑序调度**；同一零件内无依赖的草图求解可与前置几何校验并行）。
- **C++ shim 内存所有权**：OCCT 的 `TopoDS_Shape` 底层按值持有 `Handle(TopoDS_TShape)` 引用计数指针，C++ 侧通过 `cxx::UniquePtr<OcctShape>` 包装，在 Rust `Drop` 时安全释放引用计数；**禁止任何线程间共享可变原生 OCCT 构建器对象**。

---

## 7. 核心子系统详细设计（Detailed Subsystem Design）

### 7.1 B-Rep 内核桥接（`cpp/occt-shim` + `cad-kernel-occt`）

**为何自建精简 `cxx` shim 而非直接依赖社区 `opencascade-rs`**：
开源的 `opencascade-rs` 侧重基础形状构造，缺少工业级参数化 CAD 与 AI 控制最关键的能力：`BRepBuilderAPI_MakeShape::Generated / Modified / IsDeleted` 拓扑历史追踪、变半径圆角（`BRepFilletAPI_MakeFillet` 曲线法则）、`BRepOffsetAPI_MakeThickSolid` 抽壳、XCAF STEP 装配树与颜色属性、以及统一的跨 FFI C++ 异常捕获。自建只包含所需子集的薄 `cxx` shim 体积可控（约 20~30 个模块文件）、接口干净且完全受控。

#### 关键设计要点
1. **FFI 异常隔离红线**：
   - 每个 `extern "C"` / `cxx` 导出函数内部必须采用统一宏包裹：
     ```cpp
     try {
         OCC_CATCH_SIGNALS
         // OCCT 操作
     } catch (const Standard_Failure& e) {
         return ErrResult(KernelErrorCode::OcctFailure, e.GetMessageString());
     } catch (const std::exception& e) {
         return ErrResult(KernelErrorCode::StdException, e.what());
     } catch (...) {
         return ErrResult(KernelErrorCode::UnknownCppException, "unknown C++ error");
     }
     ```
   - 任何 OCCT 构建失败都必须先检查 `.IsDone()` 与 `BRepCheck_Analyzer` 有效性，转化为结构化 `KernelError`，绝不允许 C++ 异常跨越 FFI 边界。
2. **历史记录标准化提取（`HistoryReport`）**：
   - 每个返回新形体的操作（布尔、拉伸、旋转、扫掠、放样、圆角、倒角、抽壳、拔模、偏置/删面）除了输出 `OcctShape`，还同步对输入拓扑索引（使用 `TopTools_IndexedMapOfShape` 为输入和输出的 Face/Edge/Vertex 建立 0-based 确定性下标）调用 OCCT 的 `Modified(S)`、`Generated(S)` 与 `IsDeleted(S)`，返回紧凑的 Rust Vec 映射表（`Vec<HistoryEntry>`），供 `cad-tnp` 消费，避免在 Rust 侧反复跨 FFI 查询单条面/边历史。
3. **带拓扑段表的网格剖分（`TessellatedMesh`）**：
   - 对结果形体调用 `BRepMesh_IncrementalMesh`（支持按零件包围盒尺寸自适应弦高公差与角度偏转），同时输出：
     - 连续顶点位置 `positions: Vec<f32>`、法线 `normals: Vec<f32>`、三角索引 `indices: Vec<u32>`；
     - **面分段表 `face_ranges: Vec<FaceMeshRange>`**：记录每个 `FaceIndex` 对应的三角索引范围 `[start_tri, tri_count)`；
     - **真实 B-Rep 边折线 `edge_polylines: Vec<EdgePolyline>`**：从每条 `TopoDS_Edge` 上的离散点（`BRep_Tool::PolygonOnTriangulation` 或 `GCPnts_UniformDeflection`）直接提取精确边线，关联 `EdgeIndex`。
   - 同一份 `TessellatedMesh` 同时服务于 `cad-render`（无头截图）、`apps/viewport`（WebGL 渲染 + GPU Color-ID 面/边拾取）以及 glTF/STL 导出，避免重复剖分。

---

### 7.2 2D 参数化草图与约束求解（`cad-sketch`）

#### 1. 草图数据模型
- **附着载体（Sketch Support）**：绑定到一个基准面或零件上的某个平面 `TopoRef`（通过 TNP 持久解析），并记录局部原点与参考方向（默认继承平面局部 UV 或绑定另一条持久边作为 X/Y 方向基准，避免参考面旋转导致草图意外翻转）。
- **草图实体（`SketchEntity`）**：
  - `Point { id, x, y, construction }`
  - `Line { id, start_pt, end_pt, construction }`
  - `Circle { id, center_pt, radius, construction }`
  - `Arc { id, center_pt, start_pt, end_pt, ccw, construction }`
  - `Spline { id, control_pts, degree, closed, construction }`（内部求解锚定控制点与起止端点，支持与直线/圆弧 G1 相切）
  - `ExternalRef { id, target: TopoRef, projected_kind }`（将 3D 边/顶点投影到草图平面并作为固定参考实体参与约束，随上游 3D 更新自动重投影）
  - 高级宏原语（在提交时展开为基本实体 + 标准约束，便于 AI 一次调用绘制）：`RectangleCorner`、`RectangleCenter`、`SlotStraight`、`Polygon`。
- **草图约束（`SketchConstraint`）**：
  - 几何约束：`Coincident`、`Horizontal`、`Vertical`、`Parallel`、`Perpendicular`、`Tangent`、`Concentric`、`Equal`、`Midpoint`、`Symmetric`、`PointOnEntity`、`Fix`。
  - 尺寸约束（支持引用全局参数或数学表达式）：`Distance`、`DistanceX`、`DistanceY`、`PointLineDistance`、`Angle`、`Radius`、`Diameter`。

#### 2. `SketchSolver` Trait 与诊断反馈
```rust
pub trait SketchSolver: Send + Sync {
    fn solve(&self, sketch: &SketchDoc, params: &ParamEnv) -> SketchSolveReport;
}
```
- 默认实现 `SlvsSketchSolver` 将草图实体与约束映射为 `libslvs` 2D 工作平面（Workplane）组；求解后回写所有实体的求解坐标，并返回：
  - `status`: `FullyConstrained` | `UnderConstrained` | `OverConstrained` | `Inconsistent` | `Failed`；
  - `dof`: 剩余自由度整数；
  - `conflicting_constraints: Vec<ConstraintId>`：直接映射自 `libslvs` 的冲突约束列表，让 AI 在出现过约束时可以精准定位并删改哪一条约束，而不是盲目重试。

#### 3. 自动闭合轮廓环提取器（Profile Extractor）
SolidWorks 中拉伸/旋转经常基于“带交点的草图区域”或“内外嵌套环”自动提取闭合轮廓。`cad-sketch` 在求解完成后：
1. 过滤掉 `construction == true` 的构造线；
2. 对剩余实线执行 2D 平面求交切分（Planar Arrangement），构建半边结构（Half-Edge DCEL）提取所有最小闭合环与嵌套包含关系（外环 + 孔洞内环）；
3. 为每个闭合轮廓生成基于**组成源实体稳定 ID 与局部子段排序**的规范化 `ProfileId`，使草图尺寸微调（不改变拓扑结构时）保持 `ProfileId` 稳定，从而保证拉伸特征引用同一草图轮廓时不丢失。

---

### 7.3 特征历史树（DAG）与拓扑持久命名 TNP（`cad-tnp` + `cad-feature`）

**TNP 是整个项目能否支撑 AI 稳定改图的生命线。** 绝不能仅靠几何坐标最近邻匹配，必须采用 **起源标签 + OCCT 拓扑演进传播 + 分裂路径消歧 + 几何签名回退** 四层机制。

#### 1. `TopoName` 与 `TopoRef` 设计
```rust
pub struct TopoRef {
    pub part_id: PartId,
    pub stable_id: TopoName,          // 持久拓扑名称（序列化保存于工程文件中）
    pub fallback_hint: Option<GeomSignature>, // 次级几何签名（法向/轴向/质心/类型），用于外部导入体或局部歧义消解
    pub selector_origin: Option<String>,      // 若由 AI 语义选择器初次解析，保留原始意图字符串便于报错诊断
}

pub struct TopoName {
    pub origin_feature: FeatureId,
    pub role: TopoRole,               // 如 BaseProfileSide(SketchEntityId), TopCap, BottomCap, Fillet(EdgeNameHash), Chamfer, Imported(Index)
    pub history_ops: Vec<HistoryStep>,// 经由哪些下游特征演变/分裂而来
    pub disambiguator: u32,           // 同一派生路径下基于几何序的确定性下标
}
```

#### 2. 演化传播与分裂消歧规则
- **起源命名（Generation）**：每个特征创建新拓扑时，赋予确定性 `TopoRole`：
  - 拉伸：`TopCap`（端盖顶面）、`BottomCap`（端盖底面）、`SideFace(sketch_entity_id, seg_idx)`（由草图某条边挤出的侧面）、`SideEdge`（侧棱）等；
  - 旋转：按草图线段与旋转起点/终点端面命名；
  - 圆角/倒角：基于被倒圆/倒角边的 `TopoName` 哈希生成 `FilletFace(edge_name_hash)`，从而支持“修改草图尺寸 → 边位置改变 → 依然找到同一条边重新倒圆角”；
  - 阵列：携带 `(pattern_feature_id, instance_tuple, source_topo_name)`。
- **演进追踪（Propagation）**：下游任何特征执行 OCCT 建模后，`cad-tnp` 读取 `HistoryReport`：
  - **1→1 `Modified`**：直接继承原 `TopoName`；
  - **1→N 分裂（Split）**：例如中间切了一道槽把一个顶面一分为二。两片子面在 `TopoName.history_ops` 中追加当前切割特征信息 `(cut_feature_id, Split)`，并**按局部特征坐标系下质心/UV 字典序**分配确定的 `disambiguator`（0, 1, ...），同时记录各自几何签名。这样即使后续调整槽宽（只要两片仍存在），`disambiguator` 依然稳定指向左半片或右半片。
  - **N→1 合并（Merge）**：记录合并后主源 `TopoName` 与次源列表。
  - **外部导入体（STEP）**：由于无前置特征历史，首次导入时以 `(import_feature_id, Imported(stable_hash_of_geom_signature))` 命名，结合曲面类型、面积与相对质心位置建立初始可追踪身份，后续在此基础上做的所有直接编辑全部接入同一套历史传播系统。
- **严格失败语义（Fail-Loud）**：若上游修改导致某个特征引用的面/边在 `IsDeleted` 中消失且无合法 `Modified` 继承（例如一个孔把整条要倒圆角的边完全切掉了），系统**禁止静默猜错相邻边**，而是直接返回结构化错误：
  `BrokenReference { feature_id, param_name, missing_ref, reason, candidate_alternatives: Vec<TopoRefCandidate> }`，并将该特征及其下游强依赖特征标记为 `Error` 状态。

#### 3. AI 语义选择器自动钉死（Semantic Selector Pinning）
AI 在新建特征时，既可以直接传入用户在视口点选或 `inspect_topology` 返回的精确 `TopoRef`，也可以传入声明式语义选择器，例如：
- `face(feature="base_block", normal="+Z", rank="max")`
- `edges(adjacent_faces=["face_a", "face_b"], kind="line")`
- `edges(feature="boss_1", dihedral="convex", z_range=[10.0, 10.0])`
引擎在命令首次执行时解析出命中的精确 `TopoRef`，并将 **`TopoRef` 持久化写入特征参数**（同时保留 `selector_origin`）。这样后续修改参数时，模型严格依赖 TNP 持久命名而非重新跑脆弱的几何边界查询。

#### 4. 特征树（DAG）与增量重建引擎
- **特征节点属性**：`id`、`name`、`kind`、`params`（数值/表达式/引用）、`suppressed: bool`、`dependencies: Vec<FeatureId>`、`content_hash: u64`。
- **回滚条（Rollback Cursor）**：控制特征树只求值到指定特征节点为止；回滚点之后的特征保留定义但暂不参与几何构建，方便 AI 或用户分步排查问题。
- **表达式求值器**：支持全局参数引用（如 `wall_thickness * 2 + clearance`）、基础函数（`sin`, `cos`, `tan`, `sqrt`, `abs`, `min`, `max`, `pi`）及隐式循环依赖检测。
- **增量重建与缓存**：任意参数/特征修改后，计算影响范围的最小脏子集（Dirty Subgraph），未受影响的上游特征直接命中 **内存 LRU 快照缓存（存储 `(OcctShape, TopoMap, TessellatedMesh)`）**；若从中间修改某特征参数，直接从其前驱快照恢复并仅重算受影响下游。

---

### 7.4 装配体与配合求解（`cad-assembly`）

1. **数据结构与实例化（V1 默认刚性子装配语义）**
   - `PartDef`：独立的零件特征树文档及其求值产物（不可变 `Arc<EvaluatedPart>`，包含 B-Rep 与 `TessellatedMesh`）。
   - `AssemblyDoc`：树状层级结构，节点为 `ComponentInstance { id, name, target: PartOrSubAssemblyId, transform: SE3, grounded: bool, suppressed: bool }`。
   - 多处引用同一个标准件（如 20 个 M4 螺栓）时，20 个实例共享同一份 `PartDef` B-Rep 与 GPU 网格缓冲，内存与剖分时间仅一份。
   - **子装配体求解语义（设计默认决策）**：V1 中所有子装配体均采用**刚性（Rigid）求解语义**——即子装配体自底向上在其自身定义内部独立完成配合求解与缓存，对上级父装配体呈现为一个整体刚体单元（共享求值后的子装配变换与 BVH 包围体）。需要跨层级驱动子装配体内局部关节的**柔性子装配体（Flexible Sub-assembly）** 留作 M4 之后的扩展特性，不纳入 V1。
2. **配合（Mates）与 `AssemblySolver`**
   - 7 种核心配合类型：`Fixed`、`Coincident`（含 `Mate` 反向贴合 / `Aligned` 同向对齐）、`Concentric`（含锁旋转选项）、`Parallel`、`Perpendicular`、`Distance`、`Angle`。
   - 每个配合引用两个 `(InstancePath, TopoRef)`，由 `cad-tnp` 从对应零件实例中提取出目标几何体的解析基准（平面原点+法向、圆柱/圆锥轴线点+方向、直线/点坐标），经实例当前变换后送入 `AssemblySolver`（Phase 1 默认 `SlvsAssemblySolver`，利用 `libslvs` 的 3D 刚体组与四元数法向系统统一求解）。
   - 求解报告输出：每个实例的剩余平移/旋转自由度（如 `0 DOF` 完全定义、`1 Rot DOF` 绕轴可转）以及冲突配合 ID 列表。
3. **工程分析**
   - **干涉检查**：先通过装配体 BVH 树做 AABB 粗筛（毫秒级过滤不相交零件对），再对候选对调用 OCCT `BRepAlgoAPI_Common` 计算精确交集实体与干涉体积（并过滤掉仅微小接触面的误报）。
   - **最小间隙测量**：基于 `BRepExtrema_DistShapeShape` 计算任意两实例或两拓扑元素间的精确最短距离及最近点坐标。
   - **质量属性**：基于 OCCT `GProp_GProps`（`BRepGProp::VolumeProperties`）计算精确体积、表面积、质心、包围盒与惯性张量。

---

### 7.5 文档模型、事务协议与原生 MCP（`cad-doc` + `cad-mcp`）

#### 1. 工程文件格式（`.scadproj`）
采用**目录或单包 JSON + 可选缓存边车**结构（支持以目录工作区保存，方便 Git 版本控制与 diff）：
- `project.json`：文档版本、单位元数据、全局参数表、零件库（各零件的特征树与草图 JSON 定义）、装配树与配合定义、持久 `TopoRef`、命名视图书签。
- `.cache/`（可选生成目录，可安全删除或 `.gitignore`）：按特征 `content_hash` 索引的二进制 `.brep` 与网格缓存，用于秒级冷启动重开大工程。

#### 2. 统一 Command / Query 内核边界与原子事务
`cad-doc` 对外暴露基于 `doc_id` 隔离的唯一业务 API（内部由 `DocRegistry` 路由至对应 `DocActor`）：
- `create_doc(...) / open_doc(...) / close_doc(doc_id) / list_docs()`
- `execute(doc_id, cmd: DocCommand) -> Result<CommandOutcome, DocError>`
- `execute_tx(doc_id, cmds: Vec<DocCommand>) -> Result<TxOutcome, TxError>`（原子批量事务：任意一步草图不收敛、几何内核失败或 TNP 断链，立即整体回滚到事务前状态，并返回失败步索引、错误类型、出错特征/约束 ID 及修复建议）
- `query(doc_id, q: DocQuery) -> QueryResult`
- 每个 `doc_id` 独立维护自己的 `Undo / Redo` 命令历史栈与 `ActiveSelection`，不同并行会话之间零干扰。

#### 3. 进程归属模型与原生 MCP Server（`cad-mcp`）
为支撑多 AI 会话并发与视口实时联动而不产生端口争抢或状态脑裂，采用 **Engine Daemon + 轻量 `stdio` Proxy** 架构：
- **核心守护进程（`cad-cli daemon`）**：后台单实例托管 `DocRegistry` 与全部文档快照，统一监听可配置本地端口（默认 `127.0.0.1:8765`），同时提供 **Streamable HTTP MCP（`/mcp`）** 与 **WebSocket 视口同步通道（`/ws`）**。
- **`stdio` MCP（`cad-cli serve --stdio`）**：供 Claude Desktop / Cursor / 本地 Agent CLI 零配置启动。默认以 **轻量 `stdio → HTTP` 代理模式** 运行——启动时探测本地 Engine Daemon，若已运行则直接复用挂载，若未启动则自动拉起 Daemon；从而保证多个 `stdio` AI 客户端、HTTP 客户端与 `apps/viewport` 共享同一个 `DocRegistry`（同时提供 `--isolated` 参数供需要纯无头单进程隔离的 CI/批处理脚本使用）。
- 基于官方 Rust SDK **`rmcp`** 构建 MCP 协议层，每个 MCP 连接上下文自动维护其默认 `session_doc_id`（由该会话调用 `doc_create` / `doc_open` 时绑定）。

**核心粗粒度 MCP 工具集（按 AI 效率优化，支持 `doc_id` 并发隔离路由）**：

| 分类 | 工具名 | 核心能力 |
| :--- | :--- | :--- |
| 文档与事务 | `doc_list` / `doc_create` / `doc_open` / `doc_save` / `doc_close` / `doc_export` | 列出当前打开会话；新建/打开（返回唯一 `doc_id` 并绑定当前会话默认文档）/保存/关闭 `.scadproj`；导出 STEP / STL / GLB；导入 STEP |
| 原子批处理 | `tx_apply` | 在指定 `doc_id` 的单个原子事务内执行一序列建模/改图/装配指令，失败自动回滚并诊断 |
| 参数与视图 | `param_set` / `rollback_set` | 批量创建或更新全局参数/表达式；移动指定 `doc_id` 的特征回滚条 |
| 2D 草图 | `sketch_upsert` | 一次性创建或全量/增量更新草图实体与约束，立即返回求解状态、`dof`、冲突约束与闭合 `ProfileId` |
| 3D 特征 | `feature_add` / `feature_edit` / `feature_delete` / `feature_suppress` / `feature_reorder` | 添加/修改/删除/压缩/重排特征，支持传入精确 `TopoRef` 或自动钉死的语义选择器 |
| 装配体 | `assembly_add_instance` / `assembly_mate_upsert` / `assembly_analyze` | 添加实例化零件、配置配合、查询 DOF / 冲突 / 精确干涉与最小间隙 |
| 自检与测量 | `inspect_tree` / `inspect_topology` / `measure` | 获取特征树与错误详情；列出特征关联面/边的 `TopoRef` 及几何属性（法向/面积/半径/中心）；测量距离/角度/质量属性 |
| 视觉与交互 | `render_view` / `viewport_get_selection` | 无头 `wgpu` 离屏渲染指定 `doc_id` 的视角（等轴测/前/顶/右/自定义相机/剖视图 + 可选面边 TNP ID 文本标签）返回 PNG；读取用户当前在视口里为该 `doc_id` 点选的拓扑 `TopoRef` |

> **多会话路由约定**：除 `doc_list`、`doc_create`、`doc_open` 外，其余所有工具均显式接收可选参数 `doc_id`；未传时自动路由到当前 MCP 会话最近创建/打开的 `session_doc_id`（若当前会话尚未绑定任何文档则返回明确错误）。不同并发 Agent 通过各自不同的 `doc_id` 完全隔离工作，互不污染特征树、撤销栈或选区。

> **MCP 视觉反馈闭环亮点**：AI 每次调完 `tx_apply` 或 `feature_add` 后，可调用 `render_view(preset="iso", overlay_tnp_labels=true)` 拿到一张带高亮边线与面/边短编号标注的高清 PNG，直接通过多模态视觉确认有没有“切穿”、“圆角漏选”或“方向反了”，同时如果用户想亲自指着某个圆角边让 AI 改尺寸，用户在视口切到对应文档并点一下边，AI 调 `viewport_get_selection` 就能拿到精确 `TopoRef`。

---

### 7.6 无头渲染与轻量交互视口（`cad-render` + `apps/viewport`）

#### 架构决策（设计默认决策）
采用 **渲染职责分离架构**：
1. **`cad-render`（纯 Rust 无头 `wgpu`）**：专门在无任何桌面窗口的 headless 环境下执行离屏渲染（Offscreen RenderTarget → PNG 字节流），服务 MCP `render_view` 与 CLI 自动化出图。支持 B-Rep 真实边线抗锯齿叠加、半透明剖切、实体高亮与 TNP 编号标签绘制。
2. **`apps/viewport`（Tauri v2 + React + TypeScript + Three.js）**：作为轻量交互桌面窗口，通过本地 WebSocket 连接后台引擎：
   - **为何选 Tauri + Three.js 而不把原生 `wgpu` 子窗口强塞进 WebView2**：Windows 上 WebView2 与原生 `wgpu` SwapChain 子窗口叠放长期存在 DPI 缩放撕裂、透明叠层穿透与菜单遮挡问题；将 `wgpu` 专注用于无头后端截图、让交互视口使用成熟的 Three.js（支持 WebGPU/WebGL2 + GPU Instancing + 离屏 Color-ID 拾取缓冲区），工程风险极低、交互响应快，且 React UI 天然适合在 **Phase 2（形态 A）** 原地扩展为完整的 Ribbon、特征属性页、草图交互画布与可选内置 AI 对话框。

#### 视口数据同步与精确拾取协议（支持多文档切换）
- **多文档订阅切换**：`apps/viewport` 通过 WebSocket 连接本地 Engine Daemon 后，可拉取打开文档列表并发送 `subscribe(doc_id)` 随时切换观察任意正在运行的工程或 AI 会话（支持多标签页快速切换）。引擎仅向前端推送当前订阅 `doc_id` 的增量变更。
- **增量二进制帧**：每次所订阅 `doc_id` 的模型更新时，只重发 `dirty` 零件的新 `TessellatedMesh` 二进制块（顶点 + 法线 + 三角索引 + `face_id` 属性 + B-Rep 边折线），装配体实例仅更新轻量 `4x4` 变换矩阵数组。
- **GPU Color-ID 精确拾取**：视口在辅助拾取渲染通道将 `(InstanceId, FaceIndex / EdgeIndex)` 编码进 32-bit 颜色缓冲。用户鼠标悬停或点击某个面/边时，前端通过 `(doc_id, instance_id, sub_index)` 向引擎查询对应的持久 `TopoRef` 与几何信息（半径、法向、面积）并写入该 `doc_id` 专属的 `ActiveSelection`，既在 UI 状态栏显示人类可读名称，也让该文档对应的 AI 会话能直接通过 `viewport_get_selection` 读取，绝不串扰其他并行工程。

---

## 8. 决策归属表（用户已定 vs. 本次设计默认决策）

### 8.1 用户已明确的决策
| 决策项 | 内容 |
| :--- | :--- |
| 产品核心定位 | AI 优先的 CAD 建模软件，通过 MCP 根据用户要求设计、创建和修改模型，解决 SolidWorks 卡顿痛点 |
| 建模能力标准 | SolidWorks 级别的 3D B-Rep 实体建模、2D 参数化草图、特征树+TNP、装配体配合求解 |
| V1 排除范围 | 暂不需要 2D 工程图与 DXF / DWG 导出 |
| 交付演进路线 | 先做形态 C（无头引擎 + MCP + 轻量交互视口），后续再演进为形态 A（完整桌面 CAD 软件） |
| 技术栈路线 | **方案 B**：Rust 核心引擎 + C++ FFI 接入 OCCT / `libslvs` + 原生 MCP + Tauri/wgpu 视口 |
| 分发方式与求解器授权 | **团队内部使用**，不涉及闭源商业对外分发；V1 确认直接启用 **`libslvs`（GPL-3.0）** 作为 2D 草图与 3D 配合求解器 |
| 会话与并发模型 | V1 支持**多工程 / 多 AI 会话并行隔离**（引擎侧按 `doc_id` 隔离状态与并发求解） |

### 8.2 本次设计的默认决策（待用户审阅确认）
| 默认决策项 | 选择方案 | 原因与可调性 |
| :--- | :--- | :--- |
| V1 专项模块取舍 | 暂缓钣金折弯、焊件型材、A 级曲面、FEA/CAM | 聚焦核心机加工/结构件/装配体能力，避免一期边界失控；可在 M4 后按插件特征增量扩展 |
| 项目暂定名称与目录 | `cad-engine`，路径 `...\scratch\cad-engine` | 符合当前无工作区默认目录规范，随时可重命名 |
| 单位约定 | 内核统一 `mm`/`rad`；MCP 与 UI 默认 `mm`/`deg` | 符合机械工程习惯，消除 AI 弧度换算误差 |
| OCCT 链接方式 | 预编译 OCCT 7.8+ 动态链接（`.dll`） | 避开数小时源码全量编译，且满足 LGPL-2.1 合规要求 |
| 求解器 Trait 隔离 | 保留 `SketchSolver` / `AssemblySolver` trait 抽象边界 | 虽已确认使用 `libslvs`，保留 trait 仍利于单元测试 mock 与未来扩展自定义求解器 |
| 进程归属与路由模式 | Engine Daemon + `stdio` Proxy 代理模式，MCP 按 `doc_id`（含会话默认绑定）路由 | 解决多 `stdio` 客户端与视口争抢端口/状态脑裂问题，同时保持 AI 调用简洁 |
| 渲染职责分离 | 无头 `wgpu` 专职 MCP 离屏截图 + Tauri/React/Three.js 负责交互视口 | 规避 WebView2 嵌入原生 SwapChain 的 Windows UI 兼容陷阱，并平滑支撑 Phase 2 |
| 子装配体求解语义 | V1 默认所有子装配体为刚性（Rigid）单元，自底向上独立求解并共享缓存 | 符合 SolidWorks 默认行为且大幅简化 M4 求解与缓存模型；柔性子装配体留待后续扩展 |
| 工程文件格式 | `.scadproj`（JSON 模型定义 + 可选 `.cache/` 二进制缓存边车） | 人类可读、支持 Git Diff 与 AI 检查，同时保持秒级冷启动 |

---

## 9. 留给实现者决定的细节（What's Left to the Builder）

以下实现细节不影响架构边界，留待制定详细开发计划（`writing-plans`）与实现阶段敲定：
1. Windows 上预编译 OCCT 7.8+ SDK 的具体获取方式（OCCT 官方安装包 vs `conda-forge` `occt` 包 vs `vcpkg` 二进制缓存）及 CMake 探测脚本细节。
2. `libslvs` 接入形式（使用社区 `slvs` crate 还是在构建脚本中用 `cc` crate 直接编译 vendored SolveSpace 求解器 C++ 源码以省去 `libclang` 依赖）。
3. 表达式求值器 crate（如 `meval` / `evalexpr` / 手写安全递归下降解析器）与内部索引容器 crate 选型。
4. Three.js 具体视觉风格（PBR / MatCap 材质、轮廓描边着色器、剖切面封口渲染）与 UI 主题配色细节。
5. 单元测试、TNP 拓扑压力测试与黄金 STEP 几何校验集的组织方式。

---

## 10. 里程碑路线图（Milestones M0–M4）

### M0：工具链打通与最小垂直贯通（Toolchain & Vertical Spike）
- 完成 Windows 下 Rust + MSVC + CMake + OCCT 动态库 + `libslvs` 编译链接验证；
- 跑通 `cpp/occt-shim` 创建带倒圆角长方体、提取 `HistoryReport` 与 `TessellatedMesh`、导出 STEP；
- 跑通 `rmcp` 最小服务器响应 `stdio` 与 Streamable HTTP 调用。
- **验收标准**：一条 CLI/MCP 命令能在几十毫秒内通过 Rust → OCCT 创建实体并导出有效 `.step` 文件。

### M1：核心参数化引擎 MVP + 多会话无头 MCP 闭环
- 实现基准面、`cad-sketch`（核心 2D 实体与约束 + `libslvs` + 闭合环提取）、`cad-feature`（拉伸、旋转、圆角、倒角、显式布尔）、`cad-tnp` V1（OriginTag + History 传播 + 几何签名 + 语义选择器钉死）；
- 实现 `cad-doc` 多文档 `DocRegistry` 隔离并发、事务回滚、`.scadproj` 序列化、STEP/STL/GLB 导出；
- 实现 `cad-render` 无头 `wgpu` 离屏截图与 `cad-mcp` Daemon/`stdio` Proxy 模式（支持 `doc_id` 并发路由与隔离）。
- **验收标准**：两个并发 AI MCP 会话可同时在不同 `doc_id` 上从零建出带孔、凸台与圆角的机械零件，互不串扰；修改上游尺寸后下游圆角不漂移，并能通过 `render_view` 获取带 TNP 标注的 PNG 视觉自检。

### M2：轻量交互视口（形态 C 完整交付）
- 构建 `apps/viewport`（Tauri v2 + React + TypeScript + Three.js）并打通与 Engine Daemon 的 WebSocket 按 `doc_id` 订阅增量二进制网格流；
- 实现打开文档列表/多标签切换、真实 B-Rep 边线渲染、GPU Color-ID 面/边精确点选与对应 `doc_id` 的 `viewport_get_selection` MCP 对接；
- 补齐只读/微调面板（特征树、回滚条、全局参数编辑、交互剖切面）。
- **验收标准**：AI 在终端通过 MCP 连续修改零件时，桌面视口 100ms 内流畅同步刷新并可自由切换观察不同 `doc_id` 工程；用户在视口点击一条边后，对应文档的 AI 会话立即拿到精确 `TopoRef` 并为其添加倒角。

### M3：SolidWorks 级特征完备度与基础直接编辑
- 补全 2D 样条与外部投影实体；
- 补全扫掠（含引导线）、放样（含引导线）、抽壳、拔模、筋、异型孔向导、线性/圆周/点阵列、镜像；
- 完善表达式参数求值器、LRU 增量快照缓存；
- 实现导入 STEP 实体的基础直接编辑（选面建草图、偏置/移动面、删面修补、直接圆角/倒角）。
- **验收标准**：能复现典型复杂机械件（带加强筋外壳、多孔法兰盘、变截面扫掠管件）且修改上游参数能正确增量重算或给出精准 `BrokenReference` 诊断。

### M4：装配体、配合求解与工程分析
- 实现 `cad-assembly` 多层级子装配体与共享实例化；
- 实现 7 种 3D 刚体配合与 `libslvs` 3D 求解，输出 DOF 与过约束冲突诊断；
- 实现 BVH 粗筛 + OCCT 精确干涉体积检查、最小间隙测量、质量属性统计以及 XCAF STEP 装配体导入导出；
- 在视口与 MCP 中全面支持实例选择（`(instance_path, TopoRef)`）与装配体分析可视化。
- **验收标准**：AI 可组装包含多个实例化标准件与子装配体的机械组件，完成同轴/贴合/距离配合约束、检测并消除干涉，最终导出可在 SolidWorks 中正确保持层级与名称打开的 STEP 装配体。
