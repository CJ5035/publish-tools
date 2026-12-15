

<div align="center">
	<img src="https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/smom.png">
	<p align="center">
		<a href="https://tauri.app" target="_blank">
			<img src="https://img.shields.io/badge/website-tauri.app-purple.svg" alt="tauri">
		</a>
		<a href="https://v3.vuejs.org/" target="_blank">
			<img src="https://img.shields.io/badge/vue.js-vue3.x-green" alt="vue">
		</a>
		<a href="https://element-plus.gitee.io/#/zh-CN/component/changelog" target="_blank">
			<img src="https://img.shields.io/badge/element--plus->1.0.0-blue" alt="element plus">
		</a>
		<a href="https://www.tslang.cn/" target="_blank">
			<img src="https://img.shields.io/badge/typescript->4.0.0-blue" alt="typescript">
		</a>
		<a href="https://vitejs.dev/" target="_blank">
			<img src="https://img.shields.io/badge/vite->2.0.0-yellow" alt="vite">
		</a>
		<a href="https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/blob/master/LICENSE" target="_blank">
			<img src="https://img.shields.io/badge/license-MIT-success" alt="license">
		</a>
	</p>
	<p align="center">&nbsp;</p>
</div>

#### 介绍
基于 tauri + vue3.x + CompositionAPI setup 语法糖 + typescript + vite + element plus + vue-router-next + pinia 技术，实现SMOM框架的快速发布，减少开发人员的工作量。

#### 使用说明

##### Windows 测试环境

1. 在 Windows x64 安装 WebView2、Windows PowerShell 5.1、带项目所需工作负载的 Visual Studio 与 MSBuild。PDA 另需 Node、npm 和已安装依赖的受信工作区。自动登录需本机 BrowserAct 和 Chrome。仅启动 API 时不需要账号或浏览器。准备专用测试账号和测试库。预检不要求 TFS 连接器。实际启动若要临时改写 TFVC 工作区文件（包括注入启动探针的 launchSettings.json），工具会按文件核对本机映射与编辑状态。优先复用「TFS 管理」中匹配目录的 TF.exe，未指定时自动查找。已签出的编辑保留，受控且未签出的文件按需签出，无法确认归属时停止写入。停止后恢复原件，不自动签入或撤销签出。
2. 在测试环境选择项目。首次选择项目时，自动匹配同项目、同应用环境的发布工程。发布向导和配置编辑器会随配置保存所选 .sln。旧配置从 WebClient、WebApiHost 的生成目录反查源码和解决方案，并参考关联的本机工作区。唯一匹配自动填入草稿，多项匹配时点选解决方案。未匹配可本机扫描或手填。确认构建配置、平台、宿主及启动项。已有设置可在项目设置中重新读取，手填路径保留。PDA 使用测试设置中已有的根目录，首次需要手选。检查 PowerShell 5.1 往返诊断，按需展开工作目录和探针。应用环境 1～4、宿主的 Development 等环境与数据库环境分别设置。新设置只绑定已核实的测试主库、别名映射及所需工作区。
   - 每机每用户每项目保存一份设置。旧记录多条时，按名称、环境、ID 和修订选主记录，核对差异后仅勾选同环境待归档项。保留其他环境。原项目已删除时，可显式重绑到未配置项目，重新确认本机绑定及授权。
   - 数据库映射需要支持 `list_projects` 的 DatabaseMcp。选择连接器后，搜索并选择测试项目，环境和类型由 MCP 提供。只有一个连接器时自动选中，并优先匹配与本机项目同名的测试项目。独立映射可以沿用主连接器，也可以另选连接器和项目。每条映射分别核实类型，支持 SQL Server 和 Oracle，禁止正式库。
   - Oracle 预检使用本机连接中的 Data Source、User Id 与 MCP 实际数据源摘要、当前架构核对。支持 host:port/service、//host:port/service 和一致的完整 TNS 描述符。只填网络别名或两边描述不同会拒绝，需在两端使用一致的连接描述。按轮次核对服务、实例及 SYS_APP_LNS 授权基线，权限不足或目标变化时停止。
3. 保存所需组件和项目账号。此后只调整本次启动，点击预检并启动。切换组合、停止或重试均无需保存。首次可单独启动 WebApiHost 验证调试环境。禁止使用正式 API 或未经确认的外部地址。
   - 在「项目账号」填写用户名、期望组织和密码。新增账号默认以用户名作为别名，同一用户名用于不同组织时，后续账号的别名带 @组织号。旧账号保留原别名。Web 和 PDA 共用账号，只有一个可用账号时自动选中。保存新密码时按项目当前配置确定可用的本机测试目标，旧账号未覆盖新目标时重新输入一次密码并保存。不会自动新增共享服务授权。
   - WebClient Local 在本机 Web 宿主处理业务，可单独启动。WebClient Remote 和 PDA 分别选择后台。
   - 使用本轮 API（`runApi`）时，同时选择 WebApiHost。两端可以共用这一个 API。工具按启动项设置 Web 的 Execute 地址，宿主就绪后设置 PDA 代理。
   - 复用已有本机 API（`existingApi`）时，填写含协议和端口的本机地址，选择本机部署配置路径（`localConfig`），指向宿主输出目录中与 `logs/Host.log` 环境相符的文件。双端共用时在项目设置填写一次。已有分端配置可保留，本机核验失败不会改连共享服务。Web Remote 需由同一解决方案的 VS 调试唯一匹配的 API，保持空闲并保存所有文档。
   - 桌面端启动 WebClient 或 PDA 时自动登录，双端可分别选择账号。预检只检查自动登录服务是否可用。启动时临时关闭所选 VS 启动项的自动开页，由测试 MCP 为 Web 和 PDA 分别打开可见的独立私密浏览器。缺少时创建专用配置，不使用个人浏览器或旧手选配置。请在新打开的测试窗口操作。Web 在交付前及运行期间核对首页右上角 LoginUser 的账号编码，必须与本轮选择及登录响应一致。无法读取时不交付，编码不符则停止测试。停止时关闭本轮会话，保留空闲的专用配置供下次复用。切换模式或后台后检查绑定，缺失时在本机重新录入。Web Remote 自动登录仅支持本轮 API 或通过配置、监听和调试归属核验的已有本机 API。共享测试 API 不支持 Web Remote 自动登录。运行期间请勿编辑或提交临时改写的配置。
4. 跨机时在已保存配置选择导出模板，核对预览中的名称、路径及别名，选择不存在的新文件。目标机先选择项目，导入后核对差异并确认填入，重新选根目录，扫描后核对每个匹配项，未唯一匹配时手选。重新绑定工作目录、探针、后台、数据库、用户名和密码，再保存并预检。模板不含凭据，发布配置导出文件可能含敏感信息，请分开保管。
5. 在设置中开启测试端点，复制客户端配置，使用实际端口及独立 Bearer 令牌连接 `/test-mcp`（默认 `http://127.0.0.1:17541/test-mcp`）。无需开启发布端点。不要记录口令、令牌或会话引用原值。
6. 用 `list_profiles` 查配置，用 `inspect_profile` 查看配置组件、数据库目标和可用账号别名。该只读工具不返回密码、用户名、组织或凭据引用。按需用 `open_configuration` 定位。用 `check_environment` 提交 `profileId`、`components` 和所需账号别名。多个可用账号时按客户端指定 `webAccountAlias`、`pdaAccountAlias`。本轮还可指定 `webClientMode`、`webAutoLogin`、`webBackendSource`、`pdaBackendSource`。只传参与组件的字段，Web Local 省略 Web 后台。使用项目账号时默认自动登录，旧 MCP 请求仍可显式指定 webAutoLogin 为 false。
   - 仅当 `canStart=true` 时，以相同参数加新 UUID `requestId` 和预检返回的 `revision`（写入 `expectedRevision`）调用 `start_environment`。这两个字段不传给预检。修订冲突后重新预检。未知结果保留原请求，遇到 `RequestConflict` 先核对历史。
   - T3 的预检示例为 `{"profileId":"<配置ID>","components":["WebApiHost","WebClient","PDA"],"webClientMode":"Remote","webAutoLogin":true,"webBackendSource":"runApi","pdaBackendSource":"runApi","pdaAccountAlias":"A"}`。T4 移除 WebApiHost，并把两个来源都改为 `existingApi`。
   - `Accepted` 仅表示受理。回执丢失时用原标识和原参数重发。已有 `runId` 时，断线重连后直接用 `get_status` 续查，用 `get_logs` 按 `nextCursor` 续读。
   - 达到 `Ready` 后，按所选组件读取 `resourceKey=host` 的 `endpoint` 和 `localPort`。中恒 Web 登录路径为 `/Account/Login`，PDA 首页为 `/#/home/homepage`。
   - `HostAvailable` 表示宿主可用，`LoginPageAvailable` 表示登录页可用，`LoggedInTestable` 表示所需登录及会话探测通过。双端登录需在同一运行的 `clients` 中分别确认 WebClient 和 PDA 的 `sessionRef` 非空。调试暂停或状态退回 `Verifying` 时等待重新就绪。
   - Web 默认直接访问同源 `/Account/Login`，检查 HTTP 200 和密码输入框。自定义探测路径仍生效。首次登录页有独立的 180 秒等待时间，最多跟随 5 次同源跳转。超时请核对运行检查详情及 WebClient 的 `logs/Error.log`，尤其是数据库查询耗时。
   - 运行显示「等待手动重试」时，VS、宿主、临时文件和工作区仍由本轮占用，状态为 Verifying，尚不能交付会话。Web 在表单就绪后由浏览器点击登录按钮，分别记录输入、点击回执、接口响应、首页跳转与菜单验证。若已在本轮窗口手动登录，点「继续验证」核对原窗口中最近一次登录的账号、组织及菜单，不会再提交密码。点「重新登录」会重开本轮 Web 窗口。其他可恢复故障可点「重试验证」。失败不会自动反复提交密码。更换项目设置或账号需先停止再启动。身份、组织、授权或宿主归属异常仍进入清理。不要提交运行期间的临时改动。
   - VS 打开解决方案超时后，程序会继续检查是否已加载。若本轮创建的 VS 仍为空白，需确认 PID 和创建时间一致、无打开的项目及文档、无调试和构建活动，才会正常关闭并恢复文件。不会强制结束进程。无法确定归属时，请查看运行记录中的具体提示，处理后点「重新核对」。工作区占用入口仅在待处理状态显示。
7. 用 `stop_environment` 或运行详情的停止按钮结束，等待清理完成，检查原文件、VS 启动项和工作区占用。既有外部 API 应显示 Detached 并继续运行。关窗会隐藏到托盘，真正退出或升级时等待清理。异常重启后先查看运行记录、恢复详情与工作区占用。

**AI 辅助填写（可选）**

连接测试端的客户端除配置、预检、启动、状态、日志和停止工具外，还可调用 `inspect_profile` 获取安全账号摘要，以及 `prepare_project_configuration` 将工程候选交给本机复核。桌面端无需模型密钥。未连接 AI 或使用旧版客户端时，仍可本机扫描、手填和启动。

1. 选择项目，首次选 AI 辅助填写，已有设置进入项目设置。选择需要的组件及其本机目录，确认可分享的目录后复制识别指令，交给已连接的客户端。等待期间可取消或改用本机扫描。也可直接在对话中指明项目和授权目录。
2. 客户端传新 UUID `requestId`，用 `projectId` 或唯一 `projectName` 定位，首次提供 `roots`。已有设置同时提供 `profileId` 和 `expectedRevision`。从页面发起时原样带回 `correlationId`。只在 `suggestions` 中传工程候选，不传账号、口令、连接器或命令。
3. 5 秒时限只用于投递到窗口。`pendingReview` 表示已打开预览。逐项核对并勾选差异，确认本机目录，核实并填入草稿，或丢弃建议。登录文件和首页仍需预检。工具不会保存、预检或启动。请在本机核对账号和数据库绑定后明确保存，再由用户或获授权客户端另行预检和启动。

阶段六的中恒现场曾验证 Web Remote 和 PDA 共用本轮 API 或已有本机 API，两种方式都能分别登录。复用已有 API 时，客户端停止后原服务仍可用。

| 提示 | 处理与释放条件 |
| --- | --- |
| IdentityUnverified / BackendRequestUnverified | 核对当前账号与组织。Remote 自动登录时，检查是否选择了本轮 API 或已核验的本机已有 API。 |
| OrganizationMismatch | 在配置核对期望组织和测试账号，等原会话回收后重查，勿反复提交口令。 |
| ConnectorUnavailable | 从预检定位连接器并重新绑定，检查只读访问和库归属后重查。 |
| ResourceBusy / WorkspaceBusy | 在运行详情和工作区占用页定位持有者，等原调试、发布及清理结束后再启动。 |
| RestoreConflict / OwnershipUnknown | 在恢复详情比对原件和现状，先保留副本，确认归属后再决定保留或恢复并复查。勿强杀陌生进程或强制解锁。 |
| ShuttingDown / OutcomeUncertain | 在退出状态和发布记录核对底层结果。等待完成，允许时取消退出或重试清理。不要重复复制、上传或派发任务。 |
| UpdateCheckRequired | 取消退出并在关于页重新检查更新，勿重复移交旧包。 |

建议 <a href="http://nodejs.cn/" target="_blank">node 版本 > 14.18+/16+</a>  
> Vite 不再支持 Node 12 / 13 / 15，因为上述版本已经进入EOL阶段。现在你必须使用 Node 14.18+ / 16+ 版本。

```bash
# 配置NPM镜像源
npm config set registry https://mirrors.huaweicloud.com/repository/npm/

# 克隆项目
git clone https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools.git

# 进入项目
cd Rex.SmomPublish

# 安装依赖
npm install

# 运行项目
npm run tauri dev

# 打包发布
npm run tauri build
```

#### 🌞 功能截图
![项目发布](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/项目发布.png)  
![项目管理](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/项目管理.png)  
![应用配置](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/应用配置.png)  
![文件发布](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/文件发布.png)  
![服务器](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/服务器.png)  
![TFS](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/TFS.png)  
![备份记录](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/raw/master/doc/pic/备份记录.png)  

#### ❤️ 鸣谢
- [tauri](https://tauri.app)
- [vue](https://github.com/vuejs/vue)
- [vue-next](https://github.com/vuejs/vue-next)
- [typescript](https://www.tslang.cn/)
- [vite](https://vitejs.dev/)
- [MIT License](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools/blob/master/LICENSE)
- [element-plus](https://github.com/element-plus/element-plus)
- [vue-next-admin](https://gitee.com/lyt-top/vue-next-admin)
- [vue-router-next](https://github.com/vuejs/vue-router-next)
- [pinia](https://github.com/vuejs/pinia)
- [mitt](https://github.com/developit/mitt)
- [screenfull](https://github.com/sindresorhus/screenfull.js)
- [sass](https://github.com/sass/sass)
- [vue-i18n](https://github.com/intlify/vue-i18n-next)
- [vite-plugin-compression](https://github.com/vbenjs/vite-plugin-compression)
- [vite-plugin-vue-setup-extend-plus](https://github.com/chenxch/vite-plugin-vue-setup-extend-plus)

#### 支持作者
如果帮助到了你，希望你可以去[Gitee](https://github.com/SIE-Operations-and-Maintenance-Team/publish-tools) 帮我点个 ⭐ Star，这将是对我极大的鼓励与支持。
