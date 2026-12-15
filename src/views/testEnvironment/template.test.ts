import { expect, it, vi } from 'vitest';
import Page from './index.vue';

const mock = vi.hoisted(() => ({
	previewFile: vi.fn(), previewProfile: vi.fn(), exportTemplate: vi.fn(), scan: vi.fn(),
	confirm: vi.fn(), warning: vi.fn(), save: vi.fn(),
}));
vi.mock('vue', async original => ({
	...await original<typeof import('vue')>(), useSSRContext: () => ({ modules: new Set() }),
	onMounted: vi.fn(), onUnmounted: vi.fn(),
}));
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }));
vi.mock('vue-router', () => ({ useRoute: () => ({ query: {} }), useRouter: vi.fn() }));
vi.mock('element-plus', () => ({
	ElMessageBox: { confirm: mock.confirm }, ElMessage: { error: vi.fn(), success: vi.fn(), warning: mock.warning },
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: async () => 'fixture', save: async () => 'new.json' }));
vi.mock('@/database/testEnvironment', () => ({ testEnvironmentDb: mock }));
vi.mock('@/database/sqlite', () => ({ db: vi.fn() }));
vi.mock('@/database/appconfig', () => ({ useAppconfigDb: vi.fn() }));
vi.mock('@/database/project', () => ({ useProjectDb: vi.fn() }));
vi.mock('@/utils/command', () => ({ cmdInvoke: vi.fn() }));
vi.mock('@/utils/other', () => ({ displayEnvironment: vi.fn() }));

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
	page.webPassword.value = 'synthetic';
	page.pdaPasswords.value = ['synthetic'];
	mock.previewFile.mockRejectedValueOnce(new Error('InvalidInput')).mockResolvedValue({ template });
	mock.confirm.mockRejectedValueOnce('cancel');
	for (let i = 0; i < 2; i++) {
		await page.transferTemplate();
		expect(page.editor.value).toBe(original);
		expect(page.webPassword.value).toBe('synthetic');
	}
	await page.transferTemplate();
	expect(page.webPassword.value).toBe('');
	expect(page.pdaPasswords.value).toEqual([]);
	const { config, projectId, profileId, expectedRevision } = page.editor.value;
	expect([projectId, profileId, expectedRevision, config.database]).toEqual(Array(4).fill(undefined));
	expect(config.pda.accounts).toEqual([{ alias: 'A', expectedOrg: '1', username: '' }]);
	expect(mock.save).not.toHaveBeenCalled();
	await page.chooseDirectory('csharp');
	await page.chooseDirectory('pda');
	mock.scan.mockResolvedValueOnce({ scripts: ['build'] });
	await page.scanPda();
	expect(config.pda.script).toBe('');
	mock.scan.mockResolvedValueOnce({ scripts: ['dev', 'build'] });
	await page.scanPda();
	expect(config.pda.script).toBe('dev');
	const host = { projectFile: 'Api/Host.csproj', launch: [{ name: 'test' }] };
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
