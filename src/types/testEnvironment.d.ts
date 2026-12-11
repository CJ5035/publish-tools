export type Environment = 1 | 2 | 3 | 4;
export type Component = 'WebClient' | 'WebApiHost' | 'PDA';
export type ProfileFilter = { projectId?: number; environment?: Environment };
export type HostChoice = { projectFile: string; launchProfile: string };
export type Account = { alias: string; username: string; expectedOrg: string; credentialRef?: string };
export type Backend = { source: 'runApi' | 'existingApi'; url?: string; identityEvidence?: string };

export type StartRequest = {
	profileId: string;
	requestId: string;
	components: Component[];
	webClientMode?: NonNullable<ProfileConfig['web']>['mode'];
	webAccountAlias?: string;
	pdaAccountAlias?: string;
};

export type RunStatus = 'Accepted' | 'Preflighting' | 'Starting' | 'Verifying' | 'Ready' | 'Stopping' | 'Stopped' | 'Failed' | 'NeedsAttention';
export type RunMessage = { code: string; message: string };
export type RunSummary = {
	runId: string;
	profileId: string;
	status: RunStatus;
	stage: string;
	components: Component[];
	checks: RunMessage[];
	error: RunMessage | null;
	cleanup: string;
	updatedUtc: string;
};
export type RunLog = RunMessage & { seq: number; stage: string; createdUtc: string };
export type LogPage = { items: RunLog[]; nextCursor: number };
export type FileEvidence = { currentExists: boolean | null; currentIdentity: string | null; currentHash: string | null };
export type RecoveryDetail = FileEvidence & {
	mutationId: string; displayPath: string; originalExists: boolean; phase: string; decisionRev: number;
};
export type WorkspaceHold = {
	operationId: string; ownerKind: string; ownerRef: string; appInstance: string;
	displayPath: string; access: string; ownerState: string; resolution: string | null; canConfirm: boolean;
};

export interface ProfileConfig {
	components: Component[];
	csharp?: { root: string; solution: string; buildConfig: string; platform?: string };
	web?: HostChoice & { mode: 'Local' | 'Remote'; autoLogin: boolean; account?: Account; backend?: Backend; browser?: string };
	api?: HostChoice;
	pda?: { root: string; script: string; loginFile: string; homeRoute: string; backend?: Backend; accounts: Account[]; browser?: string };
	database?: { connectorId: string; project: string; environment: '测试' | '正式'; databaseType: string };
	tfsConnectorId?: string;
}

export interface ProfileDraft {
	profileId?: string;
	expectedRevision?: number;
	projectId: number;
	environment: Environment;
	name: string;
	config: ProfileConfig;
}

export interface ProfileItem {
	profileId: string;
	projectId: number;
	environment: Environment;
	name: string;
	revision: number;
	missingFields: string[];
	lastStatus: string | null;
}

export type ProfileDetail = ProfileItem & { config: ProfileConfig };
export type ScanRequest = { csharpRoot?: string; solution?: string; pdaRoot?: string; buildConfig?: string; platform?: string; probePowerShell?: boolean };
export interface LaunchCandidate {
	name: string;
	aspnetcoreEnvironment?: string;
	applicationUrl?: string;
	sourceDirectory: string;
	workingDirectory?: string;
	programBaseDirectory?: string;
	sourceConfig?: string;
	outputConfig?: string;
	settingsFile: string;
}

export interface ScannedHost {
	projectFile: string;
	launch: LaunchCandidate[];
	platformMappings: { solutionConfig: string; solutionPlatform: string; projectPlatform: string }[];
}

export type ScanResult = { solutions: string[]; hosts: ScannedHost[]; scripts: string[]; diagnostics: string[] };
export type SecretChange = { scope: 'web' | 'pda'; alias: string; password: string };
export type SaveRequest = { draft: ProfileDraft; secrets: SecretChange[] };

export type ConnectorKind = 'database-mcp' | 'tfs-mcp';
export interface ConnectorItem {
	id: string;
	version: number;
	kind: ConnectorKind;
	transport: 'http';
	endpoint: string;
	hasCredential: boolean;
}

export type ConnectorSaveRequest = Omit<ConnectorItem, 'id' | 'version' | 'hasCredential'> & {
	id?: string;
	expectedVersion?: number;
	auth?: { headers: Record<string, string> } | null;
};
export type ConnectorPreview = { name: string; endpoint?: string; needsAuth: boolean; previewToken: string };

export type McpEndpoint = {
	enabled: boolean;
	status: 'ok' | 'error' | 'disabled' | 'stopped' | 'unknown';
	message?: string;
};
export type McpEndpoints = { port: number; publish: McpEndpoint; test: McpEndpoint };
