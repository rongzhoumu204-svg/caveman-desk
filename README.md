# Caveman for Windows — 本地 Token 用量管理助手（v0.1.0 MVP）

一个原生 Windows x64 桌面程序：帮你**手动**查看、启动、停止本机的 Caveman 代理服务，展示官方 `caveman stats / learn` 报告与 Token 用量概览，并控制六个压缩模块与遥测开关。界面为简体中文、Apple 式极简浅色风。

核心原则只有一句：**打开窗口只检测，不替你动手。** 没有开机自启，没有后台守护，只有你点击「启动服务」它才启动，点击「停止服务」它才停止。

- 技术栈：Tauri 2（Rust 后端）+ 纯静态前端（HTML/CSS/JS，约 0 预编译步骤，跑在系统 WebView2 里）
- 交付物：便携 EXE（免安装、免管理员），位置见下方
- 仓库：<https://github.com/rongzhoumu204-svg/caveman-desk>

---

## 1. 交付物在哪

| 内容 | 路径 |
|---|---|
| 便携 EXE（双击即可运行，免安装） | `caveman-desk.exe`（约 7.1 MB，7,457,280 字节，2026-12-23 19:12 构建；SHA-256 `B53DCF9B68E402F882B38C26997E8879F24B4B7BFE17AE5386170403A571F854`） |
| 源码 | `src-tauri\src\main.rs`（后端约 1900 行）、`ui\`（界面）、`src-tauri\`（配置与图标）、`scripts\gen_icon.py` |
| 验收记录 | `验收记录.md` |
| 测试脚本与截图（开发期用，不属于应用） | 仅存于开发工作区 `qa\`，未随仓库发布 |

> 仓库里只推源码，不含 EXE、`node_modules`、`src-tauri\target` 等编译产物；EXE 可由下方第 8 节命令重新构建。NSIS 安装包当前未随交付提供（旧安装包已删除），需要时用 `npx tauri build` 生成。
> 构建产物路径：`src-tauri\target\release\caveman-desk.exe`；本机副本 `D:\工作软件\Caveman Desk\caveman-desk.exe`，带日期备份包 `D:\工作软件\Caveman Desk 备份_2026-12-23.zip`。

## 2. 直接运行

双击 `caveman-desk.exe` 即可。首次打开会停在「概览」页，显示本机 Caveman CLI 版本、服务状态（已停止 / 运行中 / 服务异常 / 未安装）和 Codex 接入情况，**不会启动任何进程**。

窗口右上角 × 默认是**隐藏到系统托盘**（不是退出）；要真正退出请用左下角托盘图标右键菜单里的「退出…」，或窗口内退出流程。

## 3. 运行依赖

| 依赖 | 说明 |
|---|---|
| Windows 10/11 x64 + WebView2 Runtime | Win11 自带；缺失时系统会提示安装 |
| Caveman CLI 5.1.0 | 应用**不会**替你装 CLI。缺失时界面显示「未安装」并给出安装说明（`npm install -g @caveman-ai/cli@latest`）。 |
| Node.js | 应用通过系统 Node 运行 `...\AppData\Roaming\npm\node_modules\@caveman-ai\cli\dist\index.js`（优先 `C:\Program Files\nodejs\node.exe`）。 |
| Codex CLI / 桌面客户端 | 可选。装了才展示 Codex 接入状态；本程序不会自动登录、不代为授权。 |

查看 CLI 是否就绪，可在终端跑 `caveman --version` 或 `caveman doctor codex`。

## 4. 界面与功能

导航分三页（左侧栏）：

### 概览
- **Caveman 本地服务**：服务状态大标题、`127.0.0.1:8787` 状态、最近检测时间；主按钮「启动服务 / 停止服务」；状态不对时出现在右侧的 `启动服务`/`重新检测`；「服务详情」可展开看端点、端口、进程 PID、模式（record / compress）、归属、健康、运行记录、启动来源等。
- **Codex 接入**：把三件事**分开**显示，防止把配置存在误当成流量走通：
  - 配置接入（是否 wired、版本、配置路径 `~/.codex/config.toml`）
  - 运行状态（代理健康、路由、hooks、MCP 恢复、核心、共享运行时）
  - 流量证据（近 30 天代理记录里的 Codex 请求数、最近一次时间）
  - 只有记录到真实请求时才显示「有请求记录」；没有任何记录时如实说明「接入配置存在 ≠ 流量已走通」。
- **用量概览**：请求数、Token（输入+输出）、节省 Token（估算）、API 等价费用（估算）四个指标；数据来自 `caveman stats --days 30 --json`，并明确标注 `basis=inferred`、UTC→本地时间、估算与说明。遇到 `api_equivalent_*` 为 null、0 请求、全部失败、全部未计量等情况分别给出对应口径说明，不把估算当账单。

### 用量报告
- 顶部两个标签页：**用量统计**（`caveman-stats.html`）/ **消耗分析**（`caveman-learn.html`），报告在 `sandbox="allow-scripts"` 的 iframe 里隔离展示。
- 统计报告支持周期切换：近 7 天 / 近 30 天 / 全部时间；点「刷新报告」会真实调用 CLI（`stats --days N --out ...`）后更新界面并显示新的生成时间、大小与来源路径。
- 显示生成时间、数据覆盖（以报告内 UTC 窗口为准）、大小、来源文件路径。
- 「用系统浏览器打开」直接打开 `%USERPROFILE%\.caveman\reports\` 下的对应 HTML。
- 报告文件不存在时给出空状态与生成入口，不伪造内容。

### 模块设置
- 六个压缩模块各自一个开关（**读取 `caveman status --json` 的真实值**，切换时调用 `caveman on/off <id> --yes`，成功后再**回读**确认，失败自动恢复 UI 状态并提示错误）：
  - 精简输出 `output`、输入压缩 `input`、减少重复消耗 `waste-fixes`、模型路由 `routing`、脚本输出优化 `scripts`、浏览内容压缩 `browse`。
  - `routing` 需要登录 Caveman 账号才生效：未登录且未开启时提示需先执行 `caveman login`（本应用不代登录）。
  - `scripts` 由 Codex 侧的脚本改写能力驱动，未接入 Codex 时显示 `codex: n/a`。
- **遥测**：匿名使用遥测开关（`caveman telemetry on|off`），显示当前状态与来源，切换后回读失败也恢复。
- **诊断**：「生成并复制诊断信息（已脱敏）」会运行一轮只读探测，生成中文诊断文本并写入剪贴板（同时在页面展示预览）。文本包含 CLI 路径（用户目录替换为 `%USERPROFILE%`）、服务、Codex 接入、模块、遥测、用量、报告信息；**不包含** `shutdown_token / instance_token`、账号凭据或会话内容。

### 托盘
- 托盘图标菜单：状态行（不可点）、`打开主窗口`、`启动服务`、`停止服务`、`退出…`；左键点击托盘图标显示主窗口。
- 服务运行时关闭窗口 → 隐藏到托盘，服务**保持运行**；从托盘「退出…」时，若服务由本应用启动，会先询问：选择「保留后台服务，仅退出」或「安全停止后退出」。

## 5. 手动边界（重要）

- **不写任何自启动**：不写注册表 Run 项、不写启动文件夹、不建计划任务、不注册 Windows 服务。
- **不自动安装**：CLI 缺失只展示安装说明，不自动执行 `npm install`。
- **不信任 hooks**：Caveman 为 Codex 写入的 `hooks.json` 会如实报告为「hooks 未信任」，本应用不会替你去 Codex 里点信任（那需要 Codex 侧确认）。
- **不做会让 runtime 自启的修复**：`caveman doctor --fix` 等命令本应用**不会**调用。
- 启动/停止只做两件事：切换本机 8787 端口的代理服务、切换 `~/.codex/config.toml` 里的 Caveman 接入块；两步之间只作用于这两个目标。

## 6. 启动 / 停止时到底做了什么

### 启动服务（点击按钮后，操作期间按钮禁用并显示「启动中…」）
1. 前置检查：未安装 / 已在运行 / 端口被非 Caveman 程序占用，分别直接给出提示（端口冲突**不会**动占用方进程）。
2. 备份 `%USERPROFILE%\.codex\config.toml` 与 `hooks.json`（若存在）到 `%LOCALAPPDATA%\CavemanDesk\backups\codex-<yyyyMMdd-HHmmss-fff>\`。
3. 如果 Codex 当前**未接入**（`doctor codex` 显示未 wired）：执行 `caveman setup --agent-native codex` 把接入配置写回去（该命令在部分版本上会顺带把 compress 模式的代理拉起来）。
4. 健康探测 `GET http://127.0.0.1:8787/health/live`（最长等 5 秒；若代理还没起，则用 `CAVEMAN_MODE=compress` 以独立无窗口进程启动 CLI 的 `start`，并把输出写到 `%LOCALAPPDATA%\CavemanDesk\logs\start.log`，再等最长 15 秒）。**启动子进程前会读取 Windows 系统代理设置**（`HKCU\...\Internet Settings` 的 `ProxyEnable` / `ProxyServer`，直接调用 `advapi32` 读取注册表，不执行外部命令）；若系统代理已开启，就把该地址作为 `HTTPS_PROXY` / `HTTP_PROXY` 传给子进程（`NO_PROXY=localhost,127.0.0.1,::1` 保证本机回环直连），让原来直连出网的 Caveman 代理借道系统 VPN。系统代理未开启时不设置任何代理变量。
5. 健康通过后刷新状态并更新托盘；失败则执行 `caveman stop` 清理、尝试**回滚** Codex 配置并报告错误（附启动日志尾部）。

> 若本机已有一个 Caveman 代理在 8787 上运行，本应用识别后直接复用，不会启动第二个实例（A04）。

### 停止服务（点击后先弹确认框）
确认框写明两步：「解除 Codex 接入、恢复直连」→「停止本地代理并等待端口释放」。
1. 若 Codex 处于 wired 状态：先备份 `config.toml` / `hooks.json`，再执行 `caveman disable codex`（解除 Caveman 接入块、恢复直连）。**注意：`disable codex` 不会停止正在运行的代理**，所以下一步是必须的。
2. 若有 Caveman 监听在 8787：执行 `caveman stop`（使用 `~/.caveman/run/8787.json` 里的关闭令牌，经 HTTP 通知代理正常退出），最多等 9 秒确认端口释放。
3. 中途失败则**不**继续后续步骤，并报出明确错误；若第 2 步失败，界面会保持运行状态并提示「服务保持运行以免中断 Codex」。

### 备份与回滚
- 每次启动/停止改动 Codex 配置前都会新建一份时间戳备份，含 `config.toml`、`hooks.json`（存在时）与一份 `manifest.txt`。
- 命令失败时应用会自动根据备份还原（还原结果记在备份目录下的 `restore.log`）。
- 需要手动恢复时，把备份目录里的 `config.toml` / `hooks.json` 复制回 `%USERPROFILE%\.codex\` 即可。

## 7. 统计口径与说明

- 请求数 / Token / 节省 Token 等来自 Caveman 自己的代理记录（`caveman stats --json`，schema `caveman.stats.v1`），仅覆盖经过本地代理的请求；没有走过代理的请求不会出现。
- `basis: "inferred"` 表示节省量是估算；`api_equivalent_*` 为 `null` 表示当前窗口没有可用的公开单价，界面显示「—」和说明而不是 0。
- 「API 等价费用」是按公开 API 单价折算的估算，**不是** ChatGPT 订阅账单，也不代表实际扣费。
- 统计窗口内的 UTC 时间（`window.from / generated_at`）在界面标注并换算为本地时间展示。
- 桌面式 Codex 与 Codex CLI 在代理记录里无法区分来源（都记为 `agent=codex`），所以「流量证据」是合并后的记录。

## 8. 从源码构建

前置：
- Windows 10/11 x64，安装 Visual Studio 生成工具（MSVC C++）与 WebView2 Runtime
- Rust 工具链（`rustup`，stable-x86_64-pc-windows-msvc）
- Node.js 22+（带 npm）

```powershell
cd caveman-windows
npm install                     # 安装 @tauri-apps/cli
npx tauri build --no-bundle     # 产出便携 EXE：src-tauri\target\release\caveman-desk.exe
```

- 若需要重新生成图标：`python scripts\gen_icon.py` 先生成 `src-tauri\icons-source.png`，再执行 `npx tauri icon "src-tauri\icons-source.png"`。
- 前端是 `ui\` 下的静态文件，修改后重新 `npx tauri build --no-bundle` 即可（`frontendDist` 指向 `../ui`，无需前端打包器）。
- 想要安装包：`npx tauri build`（不带 `--no-bundle`）会自动下载 NSIS 工具并产出 `src-tauri\target\release\bundle\nsis\Caveman Desk_0.1.0_x64-setup.exe`；安装包与便携 EXE 用同一份 `src-tauri\target\release\caveman-desk.exe`，同时构建即可。安装包按「当前用户」安装，静默参数 `/S`（可加 `/D=<安装目录>`，须放在最后且不加引号），卸载 `uninstall.exe /S`。

### 性能与刷新策略（2026-12-18 修复）

此前每次刷新都会在窗口主线程串行跑 4 条 CLI（`status`、`doctor codex`、`telemetry`、`stats`），约 2.8 秒卡顿，且每 12 秒轮询一次。现已改为：

- 后端 `get_state` 等 Tauri 命令均为 `async` + `spawn_blocking`，CLI 不占 UI 主线程；
- 快照内部并行执行 4 条只读 CLI，并带 8 秒缓存（窗口切回、前端重复请求时直接命中，约 4–5 ms 返回）；
- 前端 4 秒内重复刷新合并；页面隐藏（最小化/托盘）时不轮询；报告只在文件修改时间变化时才重新加载 iframe；
- 实测启动/刷新时主线程停顿由秒级降到约 17–18 ms；完整检测仍在后台跑完（约 2.3–2.4 秒）。

诊断：若某次 CLI 调用异常（如偶发的无输出快速退出），会写入 `%LOCALAPPDATA%\CavemanDesk\logs\cli-debug.log`（参数、退出码、stderr），便于排查。

### 上游连通与系统代理（2026-12-23 修复）

问题：在需要靠系统代理（如本机 VPN 客户端 `127.0.0.1:7897`）才能访问 `chatgpt.com` 的机器上，Caveman 代理（Go 程序）默认直连出网，导致所有经过它的请求 5–20 秒后以 `cave_upstream_unreachable` 失败（0 成功、0 token），界面长期显示 0 用量。

修复：启动/接入 Codex 时（`spawn_supervisor` 与 `setup --agent-native codex`），自动读取 Windows 系统代理设置并以 `HTTPS_PROXY`/`HTTP_PROXY`（外加 `NO_PROXY=localhost,127.0.0.1,::1`）注入子进程环境；代理进程（`caveman-proxy.exe` 与 Node CLI 均继承环境）据此经系统 VPN 出网。同时在清理环境变量的黑名单里加入 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY/NO_PROXY`（含小写），避免父进程残留的代理变量污染。

- 不修改系统代理、不写注册表、不改 VPN 设置；系统代理未开启时退回原来的直连行为。
- 实测（2026-12-23）：修复前 `/models` 请求 12–20 秒超时 `cave_upstream_unreachable`；修复后 0.4–0.6 秒拿到上游响应，Codex CLI 发一条真实 `/responses` 请求返回 200 并记入 Token（input 109,281 / output 5，`measured`），界面「用量概览」与「流量证据」随之更新。
- 注意：在服务启动之前就已打开的 Codex 桌面版可能已经自动退回直连，改完/启动服务后需**重启一次 Codex 桌面版**。

## 9. 卸载与清理

- 便携版没有安装过程，直接删除 `caveman-desk.exe` 即可。
- 应用自身数据位于 `%LOCALAPPDATA%\CavemanDesk\`（`logs\start.log`、`backups\codex-*\`），可整体删除。
- 本程序**不会**删除或修改 Caveman 自己的数据（`%USERPROFILE%\.caveman\` 下的报告、运行记录、Caveman 配置）与你的 Codex 配置；如需彻底移除 Caveman 接入，请先在应用里「停止服务」（会自动解除 Codex 接入），再按需卸载 CLI（`npm uninstall -g @caveman-ai/cli`）。

## 10. 已知限制与未验证项

- **真人实机验收范围**：A01–A14 中除 A07 的关键部分外均已通过（详见 `验收记录.md`）。
- **真实成功流量已通过 CLI 端到端验证（2026-12-23）**：在本机系统代理（VPN）开启的情况下，Codex CLI 0.143.0 通过 `provider: caveman` 发出的 `/responses` 请求成功（HTTP 200、`input_tokens=109,281`、`output_tokens=5`、`measurement_status=measured`），并出现在应用「用量概览」与「流量证据」中。但这条请求的 `compression_tokens_before/after` 为 0（未产生压缩节省），「节省 Token > 0」仍需在更长的对话/工具输出场景确认；桌面式 Codex 客户端重启后是否经 8787 走通也待实际确认。
- **桌面式 Codex 客户端**未在测试机上安装，仅实测了 Codex CLI 0.143.0 的接入；桌面客户端复用同一份 `~/.codex/config.toml`，但未单独验证。
- 测试机 Codex CLI 0.143.0 低于 Caveman 测试版本 0.171.0，界面以提示形式如实显示，不阻断使用。
- 系统缩放仅在当前环境 DPI 下验证过布局，建议你在 125% / 150% 缩放下实际打开确认一次（窗口默认 1120×760、最小 980×660）。
- 报告里的「用系统浏览器打开」通过 `explorer.exe` 调用默认浏览器；只验证了文件能被打开，未在无默认浏览器的环境测试。
- 开发期出现过一次新版启动时 4 条 CLI 同时约 99 ms 内以退出码 5 结束（重启后恢复正常，未定位根因）；此后加了 `cli-debug.log` 记录，若再次遇到请把该日志转发给我。
- NSIS 安装包曾实测静默安装/启动/卸载通过，但图形向导逐步界面与 SmartScreen 未在真机点过；该安装包为性能修复前的旧构建，已删除，需要时用最新源码重新执行 `npx tauri build` 即可（包未做代码签名，SmartScreen 可能弹「未知发布者」）。
