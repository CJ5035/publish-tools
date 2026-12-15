import { beforeEach, expect, it, vi } from 'vitest';
import Page from './index.vue';

const mock = vi.hoisted(() => ({
	databaseProjects: vi.fn().mockResolvedValue([]), publishCandidates: vi.fn().mockResolvedValue([]), takeProjectDraft: vi.fn(), previewFile: vi.fn(), previewProfile: vi.fn(), exportTemplate: vi.fn(), scan: vi.fn(),
	retryRecovery: vi.fn(), retryLogin: vi.fn(), check: vi.fn(), start: vi.fn(), get: vi.fn(), runs: vi.fn().mockResolvedValue([]), list: vi.fn().mockResolvedValue([]), confirm: vi.fn(), warning: vi.fn(), save: vi.fn(),
}));
vi.mock('vue', async original => ({
	...await original<typeof import('vue')>(), useSSRContext: () => ({ modules: new Set() }),
	onMounted: vi.fn(), onUnmounted: vi.fn(),
}));
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }));
vi.mock('vue-router', async () => {
	const { reactive } = await import('vue');
	return { useRoute: () => reactive({ path: '/testEnvironment', query: {} }), useRouter: () => ({ replace: vi.fn() }) };
});
vi.mock('element-plus', () => ({
	ElMessageBox: { confirm: mock.confirm }, ElMessage: { error: vi.fn(), success: vi.fn(), warning: mock.warning },
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: async () => 'fixture', save: async () => 'new.json' }));
vi.mock('@/database/testEnvironment', () => ({ testEnvironmentDb: mock }));
vi.mock('@/database/sqlite', () => ({ db: vi.fn() }));
vi.mock('@/database/project', () => ({ useProjectDb: vi.fn() }));
vi.mock('@/utils/command', () => ({ cmdInvoke: vi.fn() }));
vi.mock('@/utils/other', () => ({ displayEnvironment: vi.fn() }));

beforeEach(() => {
	vi.clearAllMocks();
	mock.check.mockReset();
	mock.start.mockReset();
});

const template = {
	format: 'smom-test-environment', version: 1, name: 'Demo', environment: 2,
	components: ['WebApiHost', 'PDA'], databaseAliases: ['demo'],
	csharp: { solution: 'Demo.sln', buildConfig: 'Debug' },
	api: { projectFile: 'Api/Host.csproj', launchProfile: 'test' },
	pda: { script: 'dev', loginFile: 'login.js', homeRoute: '/home', backendSource: 'runApi',
		accounts: [{ alias: 'A', expectedOrg: '1' }] },
};

it('导入确认前保留草稿，确认后不继承本机绑定，按扫描结果唯一匹配', async () => {
	const page = (Page as any).setup({}, { expose: vi.fn() });
	page.newProfile();
	const original = page.editor.value;
	original.projectId = 7;
	page.accountPasswords.value = ['synthetic'];
	mock.previewFile.mockRejectedValueOnce(new Error('InvalidInput')).mockResolvedValue({ template });
	mock.confirm.mockRejectedValueOnce('cancel');
	for (let i = 0; i < 2; i++) {
		await page.transferTemplate();
		expect(page.editor.value).toBe(original);
		expect(page.accountPasswords.value[0]).toBe('synthetic');
	}
	await page.transferTemplate();
	expect(page.accountPasswords.value[0]).toBeUndefined();
	expect(page.accountPasswords.value).toEqual([]);
	const { config, projectId, profileId, expectedRevision } = page.editor.value;
	expect(projectId).toBe(7);
	expect([profileId, expectedRevision, config.database]).toEqual(Array(3).fill(undefined));
	expect(config.accounts).toEqual([{ alias: 'A', expectedOrg: '1', username: '' }]);
	expect(mock.save).not.toHaveBeenCalled();
	await page.chooseDirectory('csharp');
	await page.chooseDirectory('pda');
	mock.scan.mockResolvedValueOnce({ scripts: ['build'] });
	await page.scanPda();
	expect(config.pda.script).toBe('');
	mock.scan.mockResolvedValueOnce({ scripts: ['dev', 'build'] });
	await page.scanPda();
	expect(config.pda.script).toBe('dev');
	const host = { projectFile: 'Api/Host.csproj', launch: [{ name: 'test', aspnetcoreEnvironment: 'Development' }] };
	mock.scan.mockResolvedValueOnce({ solutions: ['Else.sln'], hosts: [host] });
	await page.scanCsharp();
	expect(config.csharp.solution).toBe('');
	expect(config.api.projectFile).toBe('');
	mock.scan.mockResolvedValue({ solutions: ['Else.sln', 'Demo.sln'], hosts: [host, host] });
	await page.scanCsharp();
	expect(config.csharp.solution).toBe('Demo.sln');
	expect(config.api.projectFile).toBe('');
	mock.scan.mockResolvedValueOnce({ solutions: ['Demo.sln'], hosts: [{ ...host, projectFile: 'Other/Host.csproj' }, host] });
	await page.scanCsharp();
	expect(config.api).toEqual(template.api);
});

it('过期预览重新读取并确认后才按新修订导出', async () => {
	const page = (Page as any).setup({}, { expose: vi.fn() });
	mock.previewProfile.mockResolvedValueOnce({ template, revision: 1 }).mockResolvedValueOnce({ template, revision: 2 });
	mock.exportTemplate.mockRejectedValueOnce(new Error('RevisionConflict'));
	mock.confirm.mockClear();
	await page.transferTemplate('profile');
	expect(mock.confirm).toHaveBeenCalledTimes(2);
	expect(mock.exportTemplate.mock.calls).toEqual([['profile', 1, 'new.json'], ['profile', 2, 'new.json']]);
});

it('不自动选择错误环境', () => {
  const page = (Page as any).setup({}, { expose: vi.fn() });
  const choice = { projectFile: 'WebClient.csproj', launchProfile: '' };
  page.applyHostCandidate(choice, [{ projectFile: choice.projectFile,
    launch: [{ name: 'prod', aspnetcoreEnvironment: 'Production' }] }]);
  expect(choice.launchProfile).toBe('');
});

it('Web Local 自动登录且仅 PDA 使用本轮 API', () => {
  const page = (Page as any).setup({}, { expose: vi.fn() });
  const args = page.runSelection({
    profileId: 'p', components: ['WebApiHost', 'WebClient', 'PDA'],
    webClientMode: 'Local', webAutoLogin: false, webAccountAlias: 'old',
    webBackendSource: 'existingApi', pdaBackendSource: 'runApi', pdaAccountAlias: 'A',
  });
  expect(args).toMatchObject({ webAutoLogin: true, pdaBackendSource: 'runApi', pdaAccountAlias: 'A' });
  expect(args.webBackendSource).toBeUndefined();
  expect(args.webAccountAlias).toBe('old');
});

it('检查未通过时不提交', async () => {
  const page = (Page as any).setup({}, { expose: vi.fn() });
  mock.check.mockClear();
  mock.start.mockClear();
  page.runForm.value = { profileId: 'p', components: ['WebApiHost'] };
  page.runRevision.value = 3;
  mock.check.mockResolvedValueOnce({
    profileId: 'p', revision: 3, components: ['WebApiHost'], canStart: false, checks: [],
  });
  await page.checkRun(true);
  expect(mock.check).toHaveBeenCalledTimes(1);
  expect(mock.start).not.toHaveBeenCalled();
});

function runPage() {
	const page = (Page as any).setup({}, { expose: vi.fn() });
	page.runRevision.value = 3;
	page.runForm.value = { profileId: 'p', components: ['WebApiHost'] };
	return page;
}

const passed = { profileId: 'p', revision: 3, canStart: true, checks: [] };

it('切走再切回或修订过期时拒绝迟到的预检', async () => {
	const page = runPage();
	mock.check.mockResolvedValueOnce(passed);
	const check = page.checkRun(true);
	page.filter.value.projectId = 8;
	page.filter.value.projectId = undefined;
	await check;
	expect(page.runCheck.value).toBeUndefined();
	mock.check.mockResolvedValueOnce({ ...passed, revision: 4 });
	await page.checkRun(true);
	expect(page.runError.value).toContain('revisionChanged');
	expect(mock.start).not.toHaveBeenCalled();
});

it('确定拒绝释放待定请求，超时保留请求，双击及重试只用原编号', async () => {
	const page = runPage();
	mock.check.mockResolvedValue(passed);
	mock.start.mockRejectedValueOnce({ code: 'InvalidAccount' }).mockRejectedValueOnce(new Error('timeout'))
		.mockResolvedValueOnce({ runId: 'accepted', profileId: 'p' });
	await page.checkRun(true);
	expect(mock.start).toHaveBeenCalledTimes(1);
	expect(page.pendingStart.value).toBeUndefined();
	await Promise.all([page.checkRun(true), page.checkRun(true)]);
	expect(mock.start).toHaveBeenCalledTimes(2);
	expect(page.pendingStart.value).toMatchObject({ expectedRevision: 3 });
	await page.checkRun(true);
	await page.submitRun(true);
	expect(mock.start).toHaveBeenCalledTimes(3);
	expect(mock.start.mock.calls[2][0]).toEqual(mock.start.mock.calls[1][0]);
	expect(page.pendingStart.value).toBeUndefined();
	expect(page.selectedRun.value.runId).toBe('accepted');
});

it('五组启动选择共用同一修订，客户端自动登录且不回写设置', async () => {
	const page = runPage();
	const saved = { profileId: 'p', revision: 3, config: {
		components: ['WebClient', 'WebApiHost', 'PDA'],
		accounts: [{ alias: 'shared', username: 'test', expectedOrg: '1', credentialRef: 'synthetic',
			allowedTargets: ['webLocal', 'webRun', 'webExisting', 'pdaRun', 'pdaExisting'] }],
		web: { mode: 'Local', autoLogin: true },
		pda: { accounts: [], backend: { source: 'runApi' } },
		existingLocalApi: { url: 'http://localhost:8000', evidenceSource: { kind: 'localConfig', path: 'fixture' } },
	} };
	const original = JSON.stringify(saved);
	const clients = ['WebClient', 'PDA'];
	mock.check.mockResolvedValue(passed);
	mock.start.mockImplementation(async () => ({ runId: 'run' + mock.start.mock.calls.length, profileId: 'p' }));
	await page.prepareStart('p', saved);
	const form = page.runForm.value;
	form.components = ['WebApiHost'];
	await page.checkRun(true);
	form.components = ['WebClient'];
	await page.checkRun(true);
	form.components = [...clients];
	form.webClientMode = 'Remote';
	page.selectSource('web', 'runApi');
	page.selectSource('pda', 'runApi');
	await page.checkRun(true);
	page.selectSource('web', 'existingApi');
	page.selectSource('pda', 'existingApi');
	expect(form.components).toEqual(clients);
	await page.checkRun(true);
	form.webClientMode = 'Local';
	page.selectSource('pda', 'runApi');
	await page.checkRun(true);
	expect(mock.check).toHaveBeenCalledTimes(5);
	expect(mock.start).toHaveBeenCalledTimes(5);
	const requests = mock.start.mock.calls.map(([arg]) => arg);
	expect(new Set(requests.map(arg => arg.requestId)).size).toBe(5);
	requests.forEach((req, i) => expect(req).toMatchObject({ ...mock.check.mock.calls[i][0], expectedRevision: 3, profileId: 'p' }));
	expect(requests[2]).toMatchObject({ webAccountAlias: 'shared', pdaAccountAlias: 'shared' });
	expect(requests[4].webAccountAlias).toBe('shared');
	expect(requests[4].webAutoLogin).toBe(true);
	expect(requests[0].webAutoLogin).toBeUndefined();
	expect(requests[4].webBackendSource).toBeUndefined();
	expect(JSON.stringify(saved)).toBe(original);
	expect(mock.save).not.toHaveBeenCalled();
});

it('只建议 dev，平台取所选宿主交集，旧平台不混入', async () => {
	const page = runPage();
	page.newProfile();
	const config = page.editor.value.config;
	config.components = ['WebClient', 'WebApiHost', 'PDA'];
	config.csharp.root = 'fixture';
	config.pda.root = 'fixture';
	config.pda.script = '';
	mock.scan.mockResolvedValueOnce({ scripts: ['build'] }).mockResolvedValueOnce({ scripts: ['dev','build','start'] });
	await page.scanPda();
	expect(config.pda.script).toBe('');
	await page.scanPda();
	expect(config.pda.script).toBe('dev');
	mock.scan.mockResolvedValueOnce({ solutions: ['fixture.sln'], hosts: ['WebClient','WebApiHost'].map((name,i) => ({
		projectFile: 'Demo.' + name + '.csproj', launch: [],
		platformMappings: (i ? ['X64'] : ['x64', 'x86']).map(solutionPlatform => ({ solutionConfig: 'DEBUG', solutionPlatform })),
	})) });
	await page.scanCsharp();
	expect(page.platformOptions.value).toEqual(['x64']);
	expect(config.csharp.platform).toBe('x64');
	config.csharp.platform = 'x86';
	expect(page.platformOptions.value).toEqual(['x64']);
	expect(page.platformWarning.value).toBeTruthy();
});

it('保存并预检只提交一次新修订，编辑对象与运行快照分离', async () => {
	const page = runPage();
	page.filter.value.projectId = 7;
	page.projects.value = [{ id: 7, name: 'fixture' }];
	page.newProfile();
	const config = page.editor.value.config;
	config.components = ['WebApiHost', 'PDA'];
	config.accounts = [{ alias: 'P', username: 'test', expectedOrg: '1', credentialRef: 'untrusted', allowedTargets: ['pdaExisting'] }];
	config.pda.backend = { source: 'existingApi' };
	config.existingLocalApi = { url: 'http://localhost:8000', evidenceSource: { kind: 'localConfig', path: 'fixture' } };
	page.accountPasswords.value = ['synthetic'];
	mock.save.mockImplementationOnce(async ({ draft }) => ({ ...draft, profileId: 'p', revision: 4,
		config: { ...draft.config, accounts: [{ ...draft.config.accounts[0], credentialRef: 'bound', allowedTargets: ['pdaExisting'] }] } }));
	mock.check.mockResolvedValueOnce({ ...passed, revision: 4 });
	await page.saveProfile(true);
	expect(mock.save).toHaveBeenCalledTimes(1);
	expect(mock.save.mock.calls[0][0].draft.config.accounts[0].credentialRef).toBeUndefined();
	expect(mock.save.mock.calls[0][0].secrets).toEqual([{ alias: 'P', scope: 'project', password: 'synthetic' }]);
	expect(mock.check).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ components: ['PDA'], profileId: 'p' }));
	expect(mock.start).not.toHaveBeenCalled();
	expect(page.runRevision.value).toBe(4);
	page.editor.value.config.existingLocalApi.url = 'changed';
	expect(page.runConfig.value.existingLocalApi.url).toBe('http://localhost:8000');
	expect(page.runForm.value.pdaBackendSource).toBeUndefined();
});

it('迟到的扫描即使切回相同路径也不能写回', async () => {
	const page = runPage();
	page.newProfile();
	const config = page.editor.value.config;
	config.csharp.root = 'fixture';
	mock.scan.mockResolvedValueOnce({ solutions: ['stale.sln'], hosts: [] });
	const pending = page.scanCsharp();
	config.csharp.root = 'other';
	config.csharp.root = 'fixture';
	await pending;
	expect(config.csharp.solution).toBe('');
});

it('已失效的 AI 草稿不能保存或启动', async () => {
	const page = (Page as any).setup({}, { expose: vi.fn() });
	mock.takeProjectDraft.mockRejectedValueOnce(new Error('InvalidInput'));
	expect(await page.receiveProjectDraft('expired')).toBe(false);
	expect(page.editor.value).toBeUndefined();
	expect(mock.save).not.toHaveBeenCalled();
	expect(mock.start).not.toHaveBeenCalled();
});

async function draftPage() {
	const page = (Page as any).setup({}, { expose: vi.fn() });
	await page.pageReady;
	page.projectsLoaded.value = true;
	page.projects.value = [{ id: 303, name: '海创' }];
	page.loadError.value = '';
	page.filter.value.projectId = 303;
	mock.list.mockResolvedValue([]);
	mock.takeProjectDraft.mockImplementation(async draftId => ({
		draftId, requestId: 'synthetic', projectId: 303, roots: { csharp: 'F:/Demo', pda: 'F:/Pda' },
		suggestions: { components: ['WebApiHost', 'PDA'], solution: 'Demo.sln', platform: 'x64',
			api: { projectFile: 'A/Host.csproj', launchProfile: 'Local' }, pda: { script: 'dev' } },
	}));
	return page;
}

const draftScan = {
	solutions: ['Demo.sln', 'Other.sln'], scripts: ['dev'], hosts: [{
		projectFile: 'A/Host.csproj', launch: [{ name: 'Local', aspnetcoreEnvironment: 'Development' }],
		platformMappings: [{ solutionConfig: 'Debug', solutionPlatform: 'x64' }],
	}],
};

it('AI 草稿确认后才扫描，填入后仅显式保存一次', async () => {
	const page = await draftPage();
	mock.scan.mockClear();
	expect(await page.receiveProjectDraft('first')).toBe(true);
	page.cancelDraft();
	expect(page.editor.value).toBeUndefined();
	expect(await page.receiveProjectDraft('second')).toBe(true);
	for (const field of page.draftPreview.value.fields) page.selectSuggestion(field, true);
	await page.applyProjectDraft();
	expect(mock.scan).not.toHaveBeenCalled();
	page.confirmDraftRoots(true);
	mock.scan.mockResolvedValue(draftScan);
	await Promise.all([page.applyProjectDraft(), page.applyProjectDraft()]);
	expect(mock.scan).toHaveBeenCalledTimes(2);
	expect(page.editor.value.config.api.launchProfile).toBe('Local');
	expect(page.draftPreview.value).toBeUndefined();
	expect(mock.save).not.toHaveBeenCalled();
	expect(mock.check).not.toHaveBeenCalled();
	expect(mock.start).not.toHaveBeenCalled();
	mock.save.mockResolvedValueOnce({ ...page.editor.value, profileId: 'demo', revision: 1 });
	await page.saveProfile();
	expect(mock.save).toHaveBeenCalledTimes(1);
	expect(mock.start).not.toHaveBeenCalled();
});

it('AI 草稿只合并勾选字段，手填、切换和取消使迟到结果失效', async () => {
	const page = await draftPage();
	page.newProfile();
	const config = page.editor.value.config;
	config.csharp.root = 'F:/Manual';
	for (const action of ['cancel', 'edit', 'switch', 'mismatch', 'apply']) {
		page.filter.value.projectId = 303;
		expect(await page.receiveProjectDraft(action)).toBe(true);
		page.selectSuggestion(page.draftPreview.value.fields.find((f: any) => f.key === 'csharp.solution'), true);
		page.confirmDraftRoots(true);
		mock.scan.mockResolvedValueOnce(action === 'mismatch' ? { solutions: [] } : draftScan);
		const pending = page.applyProjectDraft();
		if (action === 'cancel') page.cancelDraft();
		if (action === 'edit') config.web.mode = 'Remote';
		if (action === 'switch') page.filter.value.projectId = 304;
		await pending;
		expect(page.editor.value.config.csharp.root).toBe('F:/Manual');
		expect(page.editor.value.config.csharp.solution).toBe(action === 'apply' ? 'Demo.sln' : '');
	}
	expect(mock.save).not.toHaveBeenCalled();
	expect(mock.start).not.toHaveBeenCalled();
});

it('AI 草稿拒绝错误关联号和过期修订', async () => {
	const page = await draftPage();
	page.newProfile();
	mock.takeProjectDraft.mockResolvedValueOnce({ draftId: 'old', projectId: 303, correlationId: 'cancelled', suggestions: {} });
	expect(await page.receiveProjectDraft('old')).toBe(false);
	mock.list.mockResolvedValueOnce([{ projectId: 303, profileId: 'new', revision: 1 }]);
	expect(await page.receiveProjectDraft('stale')).toBe(false);
	expect(page.draftPreview.value).toBeUndefined();
});

it('AI 草稿领取通过 Tauri request 传递且只传 draftId', async () => {
	const { cmdInvoke } = await import('@/utils/command');
	const { testEnvironmentDb } = await vi.importActual<typeof import('@/database/testEnvironment')>('@/database/testEnvironment');
	vi.mocked(cmdInvoke).mockResolvedValueOnce({ code: 0, data: { draftId: 'draft-1' }, msg: '' });
	await testEnvironmentDb.takeProjectDraft('draft-1');
	expect(cmdInvoke).toHaveBeenCalledWith('test_env_take_project_draft', { request: { draftId: 'draft-1' } });
});

it.each([true, false])('AI 草稿桥接回执 %s 时只保留按时确认的预览', async (delivered) => {
	const page = await draftPage();
	const { cmdInvoke } = await import('@/utils/command');
	vi.mocked(cmdInvoke).mockResolvedValueOnce({ code: 0, data: delivered, msg: '' });
	page.route.query = { draftRequest: 'bridge', draftId: 'draft-1', other: 'kept' };
	await vi.waitFor(() => expect(page.router.replace).toHaveBeenCalledWith({ query: { other: 'kept' } }));
	expect(cmdInvoke).toHaveBeenCalledExactlyOnceWith('mcp_action_result',
		{ requestId: 'bridge', success: true, message: '', code: null });
	expect(!!page.draftPreview.value).toBe(delivered);
	expect(mock.scan).not.toHaveBeenCalled();
	expect(mock.save).not.toHaveBeenCalled();
});

it('项目账号按登录目标过滤，允许两端同选或分选，不保存临时选择', async () => {
	const page = runPage();
	const account = (alias: string, allowedTargets: string[]) => ({
		alias, allowedTargets, username: 'test', expectedOrg: '1', credentialRef: 'bound',
	});
	await page.prepareStart('p', { revision: 3, config: {
		components: ['WebClient', 'WebApiHost', 'PDA'],
		accounts: [account('A', ['webLocal', 'pdaRun']), account('B', ['webLocal', 'webRun', 'pdaRun']),
			{ ...account('missing', ['webLocal']), credentialRef: undefined }],
		web: { mode: 'Local', autoLogin: true, backend: { source: 'runApi' } }, pda: { backend: { source: 'runApi' } },
	} });
	const form = page.runForm.value;
	expect(page.loginOptions.value.web.map((a: any) => a.alias)).toEqual(['A', 'B']);
	expect(form.webAccountAlias).toBeUndefined();
	expect(form.pdaAccountAlias).toBeUndefined();
	expect(page.dependencyError.value).toContain('chooseAccount');
	form.webAccountAlias = 'A';
	form.pdaAccountAlias = 'B';
	expect(page.dependencyError.value).toBe('');
	expect(page.runSelection(form)).toMatchObject({ webAccountAlias: 'A', pdaAccountAlias: 'B' });
	form.webClientMode = 'Remote';
	expect(form.webAccountAlias).toBe('B');
	expect(form.pdaAccountAlias).toBe('B');
	expect(page.runSelection(form).webAccountAlias).toBe('B');
	expect(mock.save).not.toHaveBeenCalled();
});

it('旧配置关闭登录仍要求账号，仅 API 可无账号启动', async () => {
	const page = runPage();
	await page.prepareStart('p', { revision: 3, config: { components: ['WebClient', 'WebApiHost'], accounts: [], web: { mode: 'Local', autoLogin: false } } });
	expect(page.dependencyError.value).toContain('accountRequired');
	await page.checkRun(true);
	expect(mock.check).not.toHaveBeenCalled();
	page.runForm.value.components = ['WebApiHost'];
	expect(page.dependencyError.value).toBe('');
});

const published = {
	root: 'F:/Demo', solution: 'One.sln', buildConfig: 'Release', web: 'src/WebClient.csproj', api: 'api/Host.csproj',
	scan: { solutions: ['One.sln'], scripts: [], diagnostics: [],
		hosts: ['src/WebClient.csproj', 'api/Host.csproj'].map(projectFile => ({
			projectFile, launch: [{ name: 'Local', aspnetcoreEnvironment: 'Development' }],
			platformMappings: [{ solutionConfig: 'Release', solutionPlatform: 'x64' }],
		})),
	},
};

it('选项目唯一匹配时直接带出发布工程、启动项和共同平台，不保存或启动', async () => {
	const page = await draftPage();
	mock.publishCandidates.mockResolvedValueOnce([published]);
	await page.selectProject(303);
	await vi.waitFor(() => expect(page.editor.value?.config.csharp.platform).toBe('x64'));
	expect(mock.publishCandidates).toHaveBeenCalledWith(303, 1);
	const config = page.editor.value.config;
	expect(config.csharp).toMatchObject({ root: 'F:/Demo', solution: 'One.sln', buildConfig: 'Release' });
	expect(config.api).toMatchObject({ projectFile: 'api/Host.csproj', launchProfile: 'Local' });
	expect(config.web).toMatchObject({ projectFile: 'src/WebClient.csproj', launchProfile: 'Local' });
	expect(config.components).toEqual(['WebClient', 'WebApiHost']);
	expect(mock.save).not.toHaveBeenCalled();
	expect(mock.start).not.toHaveBeenCalled();
});

it('发布工程多解需点选，已有手填路径和 PDA 根目录不覆盖', async () => {
	const page = await draftPage();
	mock.publishCandidates.mockResolvedValueOnce([published, { ...published, solution: 'Two.sln' }]);
	await page.selectProject(303);
	await vi.waitFor(() => expect(page.publishCandidates.value.length).toBe(2));
	const config = page.editor.value.config;
	expect(config.csharp.solution).toBe('');
	config.pda.root = 'F:/CustomPDA';
	page.applyPublishCandidate(page.publishCandidates.value[1]);
	expect(config.csharp.solution).toBe('Two.sln');
	expect(config.pda.root).toBe('F:/CustomPDA');
	config.csharp.root = 'F:/Manual';
	page.applyPublishCandidate(page.publishCandidates.value[0]);
	expect(config.csharp.root).toBe('F:/Manual');
	expect(config.csharp.solution).toBe('Two.sln');
});

it('发布候选迟到时不覆盖手填值，不串项目和环境', async () => {
	const page = await draftPage();
	page.newProfile();
	let finish!: (v: unknown) => void;
	mock.publishCandidates.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
	const pending = page.loadPublishCandidates(true);
	page.editor.value.config.csharp.root = 'F:/Manual';
	finish([published]);
	await pending;
	expect(page.editor.value.config.csharp.solution).toBe('');
	mock.publishCandidates.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
	const second = page.loadPublishCandidates(true);
	page.editor.value.environment = 2;
	finish([published]);
	await second;
	expect(page.publishCandidates.value).toEqual([]);
	mock.publishCandidates.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
	await page.selectProject(304);
	await page.selectProject(305);
	finish([published]);
	await Promise.resolve();
	expect(page.editor.value).toBeUndefined();
});

it('切换应用环境只清除自动建议，保护手填路径与未保存状态', async () => {
	const page = await draftPage();
	mock.publishCandidates.mockResolvedValueOnce([published]);
	await page.selectProject(303);
	await vi.waitFor(() => expect(page.editor.value?.config.csharp.solution).toBe('One.sln'));
	expect(page.dirty.value).toBe(false);
	page.editor.value.environment = 2;
	page.changePublishEnvironment();
	await Promise.resolve();
	expect(mock.publishCandidates).toHaveBeenLastCalledWith(303, 2);
	expect(page.editor.value.config.csharp.root).toBe('');
	expect(page.editor.value.config.api.projectFile).toBe('');
	page.editor.value.config.csharp.root = 'F:/MyWork';
	page.editor.value.environment = 1;
	mock.publishCandidates.mockResolvedValueOnce([published]);
	page.changePublishEnvironment();
	await Promise.resolve();
	expect(page.editor.value.config.csharp.root).toBe('F:/MyWork');
	expect(page.dirty.value).toBe(true);
});

it('只填写用户名、组织和密码即可保存项目账号，不发送用途或凭据引用', async () => {
	const page = runPage();
	page.filter.value.projectId = 7;
	page.projects.value = [{ id: 7, name: 'Demo' }];
	page.newProfile();
	const config = page.editor.value.config;
	config.components = ['WebClient', 'PDA'];
	config.accounts = ['101', '102'].map(expectedOrg => ({ ...page.emptyAccount(), username: 'demo', expectedOrg }));
	page.accountPasswords.value = ['synthetic-a', 'synthetic-b'];
	mock.save.mockImplementationOnce(async ({ draft }) => ({ ...draft, profileId: 'p', revision: 1 }));
	await page.saveProfile();
	const { draft, secrets } = mock.save.mock.calls[0][0];
	expect(draft.config.accounts).toEqual([
		{ alias: 'demo', username: 'demo', expectedOrg: '101' },
		{ alias: 'demo@102', username: 'demo', expectedOrg: '102' },
	]);
	expect(draft.config.web.autoLogin).toBe(true);
	expect(secrets.map((s: any) => s.alias)).toEqual(['demo', 'demo@102']);
	expect(mock.start).not.toHaveBeenCalled();
});

it('MCP 项目下拉仅展示测试库，同名带出主库，独立映射单独使用 Oracle', async () => {
	const page = await draftPage();
	page.newProfile();
	page.connectors.value = [{ id: 'main', version: 1, kind: 'database-mcp' }];
	mock.databaseProjects.mockResolvedValue([
		{ name: '海创', environment: '测试', databaseType: 'SqlServer' },
		{ name: '正式库', environment: '正式', databaseType: 'Oracle' },
		{ name: '任务库', environment: '测试', databaseType: 'Oracle' },
	]);
	page.toggleDatabase(true);
	const database = page.editor.value.config.database;
	await vi.waitFor(() => expect(database.project).toBe('海创'));
	expect(page.catalogFor(database).projects).toHaveLength(2);
	database.aliasTargets = [{ alias: 'WebClient/job', project: '' }];
	const alias = database.aliasTargets[0];
	await vi.waitFor(() => expect(page.catalogFor(alias)?.loading).toBe(false));
	page.selectDatabaseProject(alias, '任务库');
	expect(page.databaseForSave(database)).toMatchObject({ databaseType: 'SqlServer', aliasTargets: [{ databaseType: 'Oracle' }] });
	page.selectDatabaseConnector(alias, 'second');
	expect(alias.project).toBe('');
	expect(page.databaseConnectorId(alias)).toBe('second');
	expect(() => page.databaseForSave(database)).toThrow();
	database.environment = '正式';
	expect(() => page.databaseForSave(database)).toThrow(/testDatabaseOnly/);
	expect(mock.save).not.toHaveBeenCalled();
});

it('切换连接器时丢弃上一个 MCP 的迟到列表', async () => {
	const page = await draftPage();
	page.newProfile();
	page.toggleDatabase(true);
	const database = page.editor.value.config.database;
	let finish!: (rows: unknown[]) => void;
	mock.databaseProjects.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
		.mockResolvedValueOnce([{ name: '海创', environment: '测试', databaseType: 'Oracle' }]);
	page.selectDatabaseConnector(database, 'a');
	await vi.waitFor(() => expect(mock.databaseProjects).toHaveBeenCalledWith('a'));
	page.selectDatabaseConnector(database, 'b');
	await vi.waitFor(() => expect(database.databaseType).toBe('Oracle'));
	finish([{ name: '海创', environment: '测试', databaseType: 'SqlServer' }]);
	await Promise.resolve();
	expect(page.databaseForSave(database).databaseType).toBe('Oracle');
});

it('等待重试时只提交一次原运行的失败标识，停止和就绪均不能重试', async () => {
	const page = runPage();
	const run = { runId: 'same-run', status: 'Verifying', stage: 'AwaitingRetry', checks: [
		{ status: 'Failed', checkedUtc: 'stamp', message: 'HTTP 503', component: 'WebClient' },
	] };
	expect(page.retryCheck(run).message).toBe('HTTP 503');
	expect(page.retryCheck({ ...run, status: 'Stopping' })).toBeUndefined();
	expect(page.retryCheck({ ...run, status: 'Ready' })).toBeUndefined();
	mock.retryLogin.mockRejectedValueOnce(new Error('RetryUnavailable'));
	await Promise.all([page.retryLogin(run), page.retryLogin(run)]);
	expect(mock.retryLogin).toHaveBeenCalledExactlyOnceWith('same-run', 'stamp', false);
	expect(mock.start).not.toHaveBeenCalled();
	expect(mock.save).not.toHaveBeenCalled();
});

it('手动登录后仅在本轮 Web 窗口继续验证，不重新启动', async () => {
	const page = runPage();
	const run = { runId: 'original', status: 'Verifying', stage: 'AwaitingRetry', resources: [{component:'WebBrowser',phase:'Running'}],
		checks: [{source:'WebLogin',status:'Failed',checkedUtc:'last'}] };
	expect(page.canContinueWeb(run)).toBe(true);
	mock.retryLogin.mockRejectedValueOnce(new Error('RetryUnavailable'));
	await page.retryLogin(run,true);
	expect(mock.retryLogin).toHaveBeenCalledExactlyOnceWith('original','last',true);
	run.resources[0].phase = 'Released';
	expect(page.canContinueWeb(run)).toBe(false);
	await page.retryLogin(run,true);
	expect(mock.retryLogin).toHaveBeenCalledTimes(1);
	expect(mock.start).not.toHaveBeenCalled();
});

it('重新核对未释放时显示本轮 VS 具体原因，不重复请求', async () => {
	const page = runPage();
	const run = { runId: 'blocked', status: 'NeedsAttention', cleanup: 'NeedsAttention',
		attention: { code: 'OwnershipUnknown', message: 'generic' },
		checks: [{ source: 'Recovery', status: 'Failed', message: 'VS PID 123 · 未保存文档' }] };
	mock.retryRecovery.mockResolvedValueOnce(run);
	await Promise.all([page.recheckRun(run),page.recheckRun(run)]);
	expect(mock.retryRecovery).toHaveBeenCalledExactlyOnceWith('blocked');
	expect(mock.warning).toHaveBeenCalledWith('VS PID 123 · 未保存文档');
	expect(page.stageLabel('WebHomeIdentity')).toContain('WebHomeIdentity');
});
