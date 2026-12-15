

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

1. 在 Windows x64 安装 WebView2、Windows PowerShell 5.1、带项目所需工作负载的 Visual Studio 与 MSBuild。PDA 另需 Node、npm 和已安装依赖的受信工作区。浏览器登录需 BrowserAct，每个客户端单独使用空闲的私密浏览器。准备专用测试账号、测试库与项目需要的 TFS 连接器。
2. 在测试环境选择项目。首次从本机扫描或手动设置开始，确认解决方案、构建配置、平台、宿主和启动项。发布目录只作候选。检查 PowerShell 5.1 往返诊断，按需展开工作目录和探针。应用环境 1～4、宿主的 Development 等环境与数据库环境分别设置。新设置只绑定已核实的测试 SQL Server 主库、别名映射及所需工作区。
   - 每机每用户每项目保存一份设置。旧记录多条时，按名称、环境、ID 和修订选主记录，核对差异后仅勾选同环境待归档项。保留其他环境。原项目已删除时，可显式重绑到未配置项目，重新确认本机绑定及授权。
3. 保存所有需要的组件能力，逐账号确认允许登录的用途。此后只调整本次启动，点击预检并启动。切换组合、停止或重试均无需保存。首次可单独启动 WebApiHost 验证调试环境。禁止使用正式 API 或未经确认的外部地址。
   - WebClient Local 在本机 Web 宿主处理业务，可单独启动。WebClient Remote 和 PDA 分别选择后台。
   - 使用本轮 API（`runApi`）时，同时选择 WebApiHost。两端可以共用这一个 API。工具按启动项设置 Web 的 Execute 地址，宿主就绪后设置 PDA 代理。
   - 复用已有本机 API（`existingApi`）时，填写含协议和端口的本机地址，选择本机部署配置路径（`localConfig`），指向宿主输出目录中与 `logs/Host.log` 环境相符的文件。双端共用时在项目设置填写一次。已有分端配置可保留，本机核验失败不会改连共享服务。Web Remote 需由同一解决方案的 VS 调试唯一匹配的 API，保持空闲并保存所有文档。
   - 双端登录时开启 Web 自动登录，为两端绑定账号、期望组织及不同的空闲私密浏览器。切换模式或后台后检查绑定，缺失时在本机重新录入。Web Remote 自动登录仅支持本轮 API 或通过配置、监听和调试归属核验的已有本机 API。共享测试 API 不支持 Web Remote 自动登录。运行期间请勿编辑或提交临时改写的配置。
4. 跨机时在已保存配置选择导出模板，核对预览中的名称、路径及别名，选择不存在的新文件。目标机先选择项目，导入后核对差异并确认填入，重新选根目录，扫描后核对每个匹配项，未唯一匹配时手选。重新绑定工作目录、探针、后台、数据库、TFS、浏览器、用户名和密码，再保存并预检。模板不含凭据，发布配置导出文件可能含敏感信息，请分开保管。
5. 在设置中开启测试端点，复制客户端配置，使用实际端口及独立 Bearer 令牌连接 `/test-mcp`（默认 `http://127.0.0.1:17541/test-mcp`）。无需开启发布端点。不要记录口令、令牌或会话引用原值。
6. 用 `list_profiles` 查配置，按需用 `open_configuration` 定位。用 `check_environment` 提交 `profileId`、`components` 和所需账号别名。多账号 PDA 指定 `pdaAccountAlias`。本轮还可指定 `webClientMode`、`webAutoLogin`、`webBackendSource`、`pdaBackendSource`。只传参与组件的字段，Web Local 省略 Web 后台。旧客户端省略新增字段继续使用原规则。
   - 仅当 `canStart=true` 时，以相同参数加新 UUID `requestId` 和预检返回的 `revision`（写入 `expectedRevision`）调用 `start_environment`。这两个字段不传给预检。修订冲突后重新预检。未知结果保留原请求，遇到 `RequestConflict` 先核对历史。
   - T3 的预检示例为 `{"profileId":"<配置ID>","components":["WebApiHost","WebClient","PDA"],"webClientMode":"Remote","webAutoLogin":true,"webBackendSource":"runApi","pdaBackendSource":"runApi","pdaAccountAlias":"A"}`。T4 移除 WebApiHost，并把两个来源都改为 `existingApi`。
   - `Accepted` 仅表示受理。回执丢失时用原标识和原参数重发。已有 `runId` 时，断线重连后直接用 `get_status` 续查，用 `get_logs` 按 `nextCursor` 续读。
   - 达到 `Ready` 后，按所选组件读取 `resourceKey=host` 的 `endpoint` 和 `localPort`。中恒 Web 登录路径为 `/Account/Login`，PDA 首页为 `/#/home/homepage`。
   - `HostAvailable` 表示宿主可用，`LoginPageAvailable` 表示登录页可用，`LoggedInTestable` 表示所需登录及会话探测通过。双端登录需在同一运行的 `clients` 中分别确认 WebClient 和 PDA 的 `sessionRef` 非空。调试暂停或状态退回 `Verifying` 时等待重新就绪。
7. 用 `stop_environment` 或运行详情的停止按钮结束，等待清理完成，检查原文件、VS 启动项和工作区占用。既有外部 API 应显示 Detached 并继续运行。关窗会隐藏到托盘，真正退出或升级时等待清理。异常重启后先查看运行记录、恢复详情与工作区占用。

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