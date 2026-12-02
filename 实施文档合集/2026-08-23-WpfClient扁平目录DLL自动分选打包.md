# WpfClient 扁平目录 DLL 自动分选打包

> 创建日期：2026-08-23
> 状态：部分取代（2026-09-23 更新，见下方"实施现状"）
>
> **实施现状（2026-09-23 核对）**：本文档的扁平分选兜底仍然生效于**获取程序集**（`usePublishFlow.ts` → `copyWpfAssemblyFile` 自愈补建 `clientPath/Domain`、`clientPath/UI`）和**发布前备份**（`backupAppconfig.ts` → `classifyWpfDlls` 交集）两条流程。
> 但**发布流程**（`newPublishWpfClient`、`publishWpfClient`）中的扁平分选兜底已删除，改为「旧包解压 → 按 `generateDirJson` 复制本次筛选结果 → 合并打包 → 归档/原子切换」方案，不再从 `clientPath` 顶层分选 DLL，也不再写 `clientPath`。本文档中"发布流程也改"的边界与"分选规则是唯一实现处"的约束，对发布流程部分已失效。

## 一、需求概述

WpfClient 当前获取 DLL 硬依赖 `clientPath` 下的 `Domain` 和 `UI` 两个子文件夹（发布流程复制这两个文件夹打包进 `Plugins.zip`；备份流程读取这两个文件夹生成备份清单；**生成发布文件流程**读取这两个文件夹按 dllMode 复制程序集并直接压缩二者为 `Plugins.zip`——2026-08-24 用户实测报错"Domain目录不存在"即源于此流程，`home/index.vue:2961`）。本次需求：当某个文件夹不存在时，改为读取 `clientPath` 顶层的扁平 DLL，按非 10.2 版 WpfClient 生成后事件同款规则自动分选（`SIE.Wpf.*` → UI、其余 `SIE.*` → Domain、第三方与壳程序集跳过），再照常打包/备份。

**分选规则来源**（用户提供：非 10.2 版 WpfClient 工程的生成后事件，权威来源）：

```bat
if not exist "$(TargetDir)Domain" md "$(TargetDir)Domain"
if not exist "$(TargetDir)UI" md "$(TargetDir)UI"
if not exist "$(TargetDir)Lib" md "$(TargetDir)Lib"
move /-y SIE*.dll "$(TargetDir)Domain\"
move /-y "$(TargetDir)Domain\SIE.Wpf*.dll" "$(TargetDir)"
move /-y SIE.Wpf*.dll "$(TargetDir)UI\"
move /-y *.dll "$(TargetDir)Lib\"
move /-y "$(TargetDir)Domain\SIE.dll" "$(TargetDir)"
move /-y "$(TargetDir)UI\SIE.Wpf.dll" "$(TargetDir)"
```

该脚本的分类语义：`SIE.Wpf*.dll`（除裸名 `SIE.Wpf.dll`）→ `UI/`；`SIE*.dll`（除裸名 `SIE.dll`、`SIE.Wpf.dll`）→ `Domain/`；其余全部 `*.dll` → `Lib/`；裸名 `SIE.dll`、`SIE.Wpf.dll` 留在顶层（壳程序集，属 `Main.zip`）。并非所有项目都配置了该事件（如华俊项目编译输出完全扁平），本方案即在工具侧复刻这套分类。规则映射（按去 `.dll` 后缀的程序集名 stem 顺序判定，大小写不敏感）：

1. stem 为裸名 `SIE` 或 `SIE.Wpf` → **跳过**（壳程序集，生成后事件将其留在顶层，属 Main.zip）
2. stem 以 `SIE.Wpf.` 开头 → **UI**
3. 否则 stem 含 `WEB` → **跳过**（用户拍板：Web 程序集归 WebClient 流程；生成后事件无此分支，但两个真实样本的 WpfClient 输出均无 `SIE.Web.*`，此分支为安全兜底）
4. 否则 stem 以 `SIE.` 开头 → **Domain**
5. 其余 → **跳过**（第三方 DLL，生成后事件将其移入 `Lib/`，不在 Plugins.zip 范围）

**双样本全量验证**（分选结果与人工维护的参照 Plugins.zip 吻合）：中恒（UI 38/38、Domain 100 vs 103 差异为 zip 累积残留、218 个第三方跳过）；华俊扁平 Release 396 个 DLL（UI 42 ⊇ 41、Domain 107 vs 109 差异为残留、247 个第三方跳过，其中含 6 个 Wpf 字样与 4 个 Web 字样的第三方，均被正确排除）。

> 弃用说明：此前曾按 PublicTool（`MainForm.cs:219-248`）的"含 WPF→ui、其余→domain"关键字规则，但其设计输入是 `Public_dll.txt` 人工清单，对全目录扫描会把第三方混入 Domain/UI（华俊样本实测：Domain 混入 237 个、UI 混入 `CefSharp.Wpf.dll` 等 6 个），故弃用。

**已确认的需求边界**（用户拍板）：
1. 发布、备份、**生成发布文件（获取程序集）**三条流程**都改**；
2. 兜底粒度为**按文件夹独立兜底**（Domain、UI 各自检查：文件夹存在则照旧整目录使用，缺失的才从顶层扁平 DLL 分选补齐）；
3. 分选规则**仅对非 10.2 版本生效**（`configItems.isNewVersion` 为 true 的项目不走扁平分选兜底；10.2 的 Plugins/Lib 结构由 `newPublishWpfClient` 流程负责）。

## 二、功能边界

### 包含范围

- **发布流程**（`publishWpfClient`，旧版非 10.2+ 路径）：`clientPath/Domain` 或 `clientPath/UI` 不存在时，从 `clientPath` 顶层读取全部 DLL，按名称规则分选后，将缺失桶的 DLL 复制进临时发布目录对应子目录，后续压缩/上传/版本号升级逻辑不变。
- **备份流程**（`backupAppconfig.ts` 的 `getWpfClientConfigType`）：生成目录文件夹缺失时，其 DLL 候选清单改为「顶层扁平 DLL 分选到该桶的结果」，五种 dllMode（全部 / TFS / Git / DLL名称 / 日期范围）的过滤逻辑不变，只是候选来源与扫描目录切换。
- **生成发布文件流程**（`home/index.vue` 的 `copyWpfAssemblyFile`，旧版"生成发布文件/获取程序集"入口，用户实测报错点）：**自愈式兜底**——缺失的 Domain/UI 文件夹直接在 `clientPath` 下按分选结果补建（等效补上缺失的生成后事件，但用 copy 不动顶层原文件），后续该流程的目录存在性检查、五种 dllMode 的复制（TFS 按文件取 `clientPath/{dir}/{file}`、全部/日期范围整目录复制、DLL名称按模式匹配）、以及 `Plugins.zip` 压缩（`compress_zip` 直接取 `clientPath/Domain`、`clientPath/UI`）**全部无需逐处改动**。
- 新增一个纯函数分选模块（TypeScript）+ 一个按精确文件名清单复制 DLL 的 Rust 命令，均带单测。

### 不包含范围

- **新版（isNewVersion，10.2+）流程 `newPublishWpfClient` 不改，分选规则对 10.2 项目不生效**——10.2 使用 Plugins/Lib 结构（非 Domain/UI），生成后事件规则不适用；两个流程的兜底均以 `configItems.isNewVersion !== true` 为前置守卫（发布流程虽仅由非 10.2 分支调用，仍显式校验防未来重构误用；10.2 项目若误配了 Domain/UI 生成目录也不触发分选，双保险）。
- **Lib 等其他生成目录不做兜底**——缺文件夹维持现状（copy_path 报错），避免范围膨胀。
- **不改配置界面**（`appconfigDialog.vue` 的生成目录多选框）——Domain/UI 选项语义不变，仍表示"要打包这两个桶"；兜底是运行时行为。
- **不改远端结构**——远端仍是 `Plugins.zip` 内含 `Domain/`、`UI/` 两个子目录，备份回滚（`backupRemoteServer` 解压 Plugins.zip 按 `cacheDir/Plugins/{Domain|UI}/文件` 取文件）无需感知本次变化。
- **不做 WEB 桶、不做 Lib 桶**——含 `WEB` 的名称与全部第三方 DLL **跳过不打包**（生成后事件中它们分别属 Web 程序集与 `Lib/`：`Lib.zip` 由现有 Lib 生成目录流程负责，Web 程序集由 WebClient 流程负责，均不混入 WpfClient 的包）。

## 三、核心实体定义

### `WpfDllClassifyResult`（新增类型，`src/utils/wpfDllClassify.ts`）

- **用途**：扁平 DLL 文件名列表按生成后事件同款规则分选后的结果。
- **关键属性**：
  - `Domain: string[]` — stem 以 `SIE.` 开头（非裸名、非 `SIE.Wpf.` 前缀、不含 `WEB`）的 DLL 文件名数组（含 `.dll` 后缀的完整文件名）
  - `UI: string[]` — stem 以 `SIE.Wpf.` 开头（非裸名 `SIE.Wpf`）的 DLL 文件名数组
  - `skipped: string[]` — 其余全部（第三方 DLL、含 `WEB` 的 Web 程序集、裸名 `SIE.dll`/`SIE.Wpf.dll` 壳程序集），仅用于日志统计与测试断言
- **关联关系**：由 `classifyWpfDlls()` 纯函数产出，发布流程用于按名复制，备份流程用于候选清单。

### `classifyWpfDlls(dllFileNames: string[]): WpfDllClassifyResult`（新增纯函数）

- **用途**：分选规则的唯一实现处，供两个流程共用。
- **规则**（按 stem 顺序判定，大小写不敏感，完整五分支见「一、需求概述」）：裸名 `SIE`/`SIE.Wpf` → skipped；`SIE.Wpf.` 前缀 → UI；否则含 `WEB` → skipped；`SIE.` 前缀 → Domain；其余 → skipped。
- **关键陷阱**：stem 为 `SIE.Wpf` 时同样以 `SIE.` 开头，若不先判裸名会误入 Domain（生成后事件第 7 行 `move UI\SIE.Wpf.dll → 顶层` 明确其留在顶层），**分支顺序不可调换**。
- **健壮性**：入参允许为完整路径（内部按 `/` 和 `\` 双分隔符取最后一段再匹配），与 `getReadAllDlls` 的产物兼容。

### `copy_dll_files_by_names`（新增 Rust 命令，`file_module.rs`）

- **用途**：按精确文件名清单从源目录复制 DLL 到目标目录（合并模式，不删目标）。
- **签名**：`copy_dll_files_by_names(source: &str, file_names: Vec<String>, destination: &str) -> Result<u32, String>`，返回成功复制的文件数；源目录中不存在的名字跳过（不报错）；目标目录不存在则创建。
- **命名说明**：归入现有 `copy_dll_files` 命令家族（`copy_dll_files` / `copy_dll_files_by_time` / `copy_dll_files_by_name`）——复数 `names` 表示按精确文件名清单复制，与单数 `by_name`（正则模式串匹配）明确区分，避免误用。
- **不选现有 `copy_dll_files_by_name` 复用的原因**：该命令走正则模式串匹配（`parse_patterns`），把数百个文件名转义拼成一个大正则经 IPC 传递脆弱且语义含混。

### `FlatFallbackPlan`（发布/备份流程内的局部结构，无需独立文件）

- **用途**：一次性探测+分选的结果缓存，避免重复读目录。
- **前置条件**：`configItems.isNewVersion !== true`（10.2 项目不构建此结构，兜底整体不生效）。
- **关键属性**：
  - `dirExists: { Domain: boolean; UI: boolean }` — 两个文件夹的存在性
  - `groups: WpfDllClassifyResult | null` — 任一缺失时才计算（读一次顶层 DLL 并分选），都存在时为 null

## 四、实施计划

### 需要修改的文件

| 文件路径 | 修改内容 | 涉及类/方法 |
|---------|---------|------------|
| `src/views/home/index.vue` | ① `publishWpfClient()` 的 Plugins 分支：Domain/UI 两个 `copy_path` 调用前加文件夹存在性检查与扁平分选兜底；② `copyWpfAssemblyFile()` 入口加自愈式补建缺失的 Domain/UI 文件夹 | `publishWpfClient()`（1749 行起，改 1873-1898 行的复制段）、`copyWpfAssemblyFile()`（2921 行起，循环前插入自愈段） |
| `src/utils/backupAppconfig.ts` | `getWpfClientConfigType()`：循环前探测 Domain/UI 存在性并按需分选；循环内五种 dllMode 分支的候选来源按文件夹存在性切换 | `getWpfClientConfigType()`（456 行起） |
| `src-tauri/src/cmd_module/file_module.rs` | 新增 `copy_dll_files_by_names` 命令（含 `#[cfg(test)]` 单测） | `copy_dll_files_by_names()` |
| `src-tauri/src/main.rs` | 注册新命令 | `generate_handler!` 列表（94 行起） |

### 需要新增的文件

| 文件路径 | 文件用途 | 主要类/方法 |
|---------|---------|------------|
| `src/utils/wpfDllClassify.ts` | 分选规则纯函数（唯一实现处） | `classifyWpfDlls()`、`WpfDllClassifyResult` |
| `src/utils/wpfDllClassify.test.ts` | vitest 单测：三分支、判定顺序、大小写、路径入参、空列表、去重 | `classifyWpfDlls` 用例组 |

## 五、实施步骤

1. **Step 1 — 分选纯函数 + 单测**：新增 `src/utils/wpfDllClassify.ts` 与同目录 `wpfDllClassify.test.ts`（测试文件与 `wizardTypes.test.ts` 同款的就近放置风格）。用例至少覆盖（基准：生成后事件语义 + 双真实样本）：`SIE.Wpf.MES.dll`→UI、大小写不敏感（`sie.wpf.x.dll`）→UI、**裸名 `SIE.Wpf.dll`→skipped（陷阱用例：不得落入 Domain）**、**裸名 `SIE.dll`→skipped**、`SIE.Web.ProductIntfc.dll`→skipped（WEB 兜底分支）、`SIE.Common.dll`→Domain、`SIE.ZhongHeng.Interface.dll`→Domain、含 Wpf 字样的第三方 `Stimulsoft.Report.Wpf.dll`/`CefSharp.Wpf.dll`→skipped、第三方 `DevExpress.Xpf.Grid.v19.1.dll`/`Newtonsoft.Json.dll`→skipped、入参为完整 Windows/Unix 路径时取文件名、空数组、同名去重。另加两条样本回归用例：中恒（38 UI + 100 Domain + 裸名/第三方跳过）与华俊（42 UI + 107 Domain + 247 跳过）的代表性名单，断言分选数量与归属。运行 `npx vitest run` 通过。

2. **Step 2 — Rust 命令 `copy_dll_files_by_names`**：在 `file_module.rs` 仿照 `copy_dll_files`（1253 行）实现：创建目标目录（不删除既有内容）、遍历 `file_names` 逐个 `fs::copy`、跳过源中不存在的名字、返回复制计数；仅处理 `.dll` 后缀（不区分大小写，与既有命令一致）。在 `main.rs` 的 `generate_handler!` 注册。补 Rust 单测（项目无 `tempfile` 依赖且无临时目录测试先例，用 `std::env::temp_dir()` 拼唯一子目录自建、用后清理，不新增依赖：建 3 个 dll + 1 个非 dll，按名复制 2 个，断言目标只有 2 个且计数为 2；传入不存在名字断言跳过不报错）。`cargo test` 通过。

3. **Step 3 — 发布流程兜底**：修改 `publishWpfClient()` 的 `dirName == "Plugins"` 分支。复制段改为（前置守卫：`configItems.isNewVersion === true` 时不触发兜底、走现有失败路径——10.2 项目不适用生成后事件规则）：对 Domain、UI 各自 `cmdInvoke("exists", { path: clientPath/{dir} })`（存在性判断用 `code === 0`：`exists` 对不存在路径返回 `Err`，见注意事项）；存在 → 照旧 `copy_path`；缺失 → 取 `groups[dir]`（groups 惰性计算：任一缺失时 `getReadAllDlls(clientPath)` 一次 + `classifyWpfDlls` 一次），`cmdInvoke("copy_dll_files_by_names", { source: clientPath, fileNames: groups[dir], destination: tempPublishDir/{dir} })`。兜底时打日志：`未检测到 {dir} 文件夹，已按生成后事件规则从目录顶层分选 {N} 个DLL（跳过 {M} 个：第三方/WEB/壳程序集）`（`log-warning`）。复制失败仍按现有失败路径返回 false。

4. **Step 4 — 备份流程兜底**：修改 `getWpfClientConfigType()`。`generateDirs` 循环前先判 `appconfigData.configItems.isNewVersion`，为 true 时整个兜底不生效（10.2 项目的 generateDirJson 为 Plugins/Lib，天然不含 Domain/UI，此处显式判断为双保险）；随后探测两个文件夹存在性（判断方式同 Step 3：`code === 0`）；任一缺失时计算 `groups`。循环内当 `generateDir` 为 Domain/UI 且文件夹缺失时：
   - TFS/Git 分支：`allDllFiles` 由 `getReadAllDlls(cPath)` 改为 `groups[generateDir]`（后续与变更集 DLL 名交集逻辑不变）；
   - DLL名称 分支：`getDllNameBackFiles` 的 `dir` 传 `clientPath`（原为 `cPath`），结果与 `groups[generateDir]` 求交集；
   - 全部 分支：直接用 `groups[generateDir]`；
   - 日期范围 分支：`read_dlls_in_date_range` 的 `dir` 传 `clientPath`，结果取文件名后与 `groups[generateDir]` 求交集；
   - 非 Domain/UI 的生成目录（如 Lib）完全不走兜底，保持原样。
   - 注意交集前统一归一化为纯文件名（复用现有的 lastIndexOf 截取逻辑）。

5. **Step 5 — 生成发布文件流程自愈兜底**：修改 `copyWpfAssemblyFile()`（`home/index.vue:2921`，旧版流程；新版 `newCopyWpfAssemblyFile` 的 Plugins/Lib 已用 `copy_sie_dlls`/`copy_non_sie_dlls` 平铺分类，不改）。`generateDirs` 循环前（前置守卫 `isNewVersion !== true`）对 Domain、UI 各自 `exists`（判断 `code === 0`）；缺失的文件夹执行自愈：`createDir(clientPath/{dir})` + `copy_dll_files_by_names(clientPath, groups[dir], clientPath/{dir})`（groups 惰性计算同 Step 3），日志 `未检测到 {dir} 文件夹，已按生成后事件规则自愈补建（复制 {N} 个DLL，跳过 {M} 个）`（`log-warning`）。自愈后 2959 行的存在性检查、五种 dllMode 复制、3037-3061 行 `Plugins.zip` 压缩全部自然工作。

6. **Step 6 — 验证**：手工构造四种本地场景各跑一次**发布、备份、生成发布文件（含 TFS 变更集模式——用户实测的报错场景）**三条流程：① 两文件夹齐全（回归，行为应与旧版完全一致）；② 仅 UI 缺失（Domain 走文件夹、UI 走分选）；③ 两文件夹都缺失（全扁平分选，以华俊式扁平目录为样本）；④ **10.2 守卫**——`isNewVersion = true` 的配置（发布走 `newPublishWpfClient`、生成走 `newCopyWpfAssemblyFile` 均不受影响；备份侧 generateDirJson 配置为 Plugins，或误配 Domain/UI 且文件夹缺失时）确认分选兜底完全不触发。检查发布的 Plugins.zip 内目录结构仍为 `Domain/`、`UI/`，Manifest.xml 版本号正常升级；备份清单 `backFiles` 中各桶文件名正确；生成流程输出目录 `WpfClient/Domain`、`WpfClient/UI` 与 `Plugins.zip` 内容正确。跑全量 `npx vitest run` 与 `cargo test`。

## 六、注意事项

- **分选规则是唯一实现处**：`classifyWpfDlls` 是规则 single source of truth，发布/备份流程代码里禁止内联写前缀/关键字判断，防止两处规则漂移。
- **兜底只在"文件夹不存在"时触发**：文件夹存在但为空 → 照旧整目录复制/读取空清单，不触发兜底（与现状一致）。
- **10.2 版本不生效**：分选兜底的前置条件是 `configItems.isNewVersion` 非 true。10.2（10.2+）项目使用 Plugins/Lib 结构，由 `newPublishWpfClient` / `newCopyWpfAssemblyFile` 流程负责（后者已用 `copy_sie_dlls`/`copy_non_sie_dlls` 按 `SIE` 前缀平铺分类，是前缀规则在代码库的既有先例），生成后事件规则（Domain/UI/Lib 三分）不适用；三条流程均显式校验，防止配置错选（如 10.2 项目误配了 Domain/UI 生成目录）时把业务 DLL 错误分选进 Domain/UI 桶。
- **生成流程自愈会写入编译输出目录**：`copyWpfAssemblyFile` 的兜底在 `clientPath` 下补建 Domain/UI 并复制分选 DLL——等效补上该项目缺失的生成后事件；采用 **copy 而非 move**，不动顶层原文件；重新编译会重建扁平输出、下次生成时再次自愈，行为幂等。
- **远端结构契约不可破坏**：Plugins.zip 内必须是 `Domain/`、`UI/` 两个子目录（备份回滚按 `cacheDir/Plugins/{桶}/{文件}` 路径取文件），扁平分选只是本地补桶手段。
- **`read_all_dlls` 返回完整路径且 Windows 下分隔符为 `\`**：取文件名需兼容 `/` 与 `\` 双分隔符（`classifyWpfDlls` 内已处理；备份流程交集前也要归一化；`getReadAllDlls` 内的 `removeSlash` 已做 `\`→`/` 转换，其产物为纯文件名）。
- **`exists` 的返回语义（源码核实，纠正早前笔误）**：路径存在返回 `Ok(true)`，**不存在返回 `Err`**（`file_module.rs:912`，文案"路径[...]不存在！"）——即不存在时经 cmdInvoke 包装后 `code !== 0`。判断存在用 `code === 0` 即可；现有 `copyWpfAssemblyFile`、`createDir` 等处 `code !== 0` 判缺失的写法是正确的。
- **大小写**：`SIE.`/`SIE.Wpf.` 前缀与 `WEB` 关键字匹配均不区分大小写（防罕见变体，如 `sie.wpf.x.dll`）；文件名匹配本身保持各命令现状（`copy_dll_files` 系列不区分大小写，新命令对齐）。
- **性能**：扁平兜底只读一次顶层目录（`read_all_dlls` 非递归），几百个 DLL 的复制/交集开销可忽略，无需缓存到 DB。
- **Plugins.zip 是累积包**：发布流程为"下载远端旧 zip 解压 → 本地文件夹覆盖 → 重打包"，项目里已删除的 DLL 会残留在远端 zip 中。分选兜底只往桶里"补"，不清理残留，与现有文件夹模式行为一致。
- **分支顺序不可调换**：裸名判定（`SIE`、`SIE.Wpf`）必须先于 `SIE.` 前缀判定——stem `SIE.Wpf` 同样以 `SIE.` 开头，顺序颠倒会把壳程序集 `SIE.Wpf.dll` 误判进 Domain。
- **第三方不入包（规则已收口）**：分选规则复刻生成后事件语义，第三方 DLL（生成后事件中移入 `Lib/` 的部分）与含 `WEB` 的名称一律跳过，不进 Domain/UI——中恒、华俊两个真实样本验证与人工维护的参照 Plugins.zip 完全吻合。此前按 PublicTool 关键字规则"第三方落入 Domain"的取舍已随该规则一并弃用。
