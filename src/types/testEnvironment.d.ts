export type Environment = 1 | 2 | 3 | 4;
export type Component = 'WebClient' | 'WebApiHost' | 'PDA';
export type ProfileFilter = { projectId?: number; environment?: Environment };
export type HostChoice = {
	projectFile: string; launchProfile: string; expectedEnvironment?: string; workingDirectory?: string;
	probe?: { path: string; status: number; marker?: string };
};
export type LoginTarget = 'webLocal' | 'webRun' | 'webExisting' | 'pdaRun' | 'pdaExisting' | 'pdaShared';
export type Account = { allowedTargets?: LoginTarget[]; alias: string; username: string; expectedOrg: string; credentialRef?: string };
export type EvidenceSource = { kind: 'localConfig'; path: string } | { kind: 'identityEndpoint'; url: string };
export type Backend = { source: 'runApi' | 'existingApi'; url?: string; identityEvidence?: string; evidenceSource?: EvidenceSource };

export type StartRequest = {
	profileId: string;
	requestId: string;
	components: Component[];
	webClientMode?: NonNullable<ProfileConfig['web']>['mode'];
	webAccountAlias?: string;
	pdaAccountAlias?: string;
	webAutoLogin?: boolean;
	webBackendSource?: Backend['source'];
	pdaBackendSource?: Backend['source'];
	expectedRevision?: number;
};

export type RunStatus = 'Accepted' | 'Preflighting' | 'Starting' | 'Verifying' | 'Ready' | 'Stopping' | 'Stopped' | 'Failed' | 'NeedsAttention';
export type RunMessage = { code: string; message: string };
export type RunCheck = RunMessage & {
	component: Component | null; status: 'Verified' | 'Unverified' | 'Failed';
	checkedUtc: string; source: string; field?: string;
};
export type CheckRequest = Pick<StartRequest, 'profileId' | 'webClientMode' | 'webAccountAlias' | 'pdaAccountAlias' | 'webAutoLogin' | 'webBackendSource' | 'pdaBackendSource'> & { components?: Component[] };
export type CheckSummary = {
	profileId: string; revision: number; components: Component[]; checks: RunCheck[]; canStart: boolean;
};
export type RunResource = {
	resourceId: string; component: string; resourceKey: string; phase: string; vsOwner: string; hostOwner: string;
	solutionPath: string | null; projectPath: string | null; endpoint: string | null; localPort: number | null;
	vsPid: number | null; vsCreated: string | null; hostPid: number | null; hostCreated: string | null; updatedUtc: string;
};
export type RunSummary = {
	runId: string;
	profileId: string;
	status: RunStatus;
	stage: string;
	components: Component[];
	checks: RunCheck[];
	error: RunMessage | null;
	attention: RunMessage | null;
	readiness: 'HostAvailable' | 'LoginPageAvailable' | 'LoggedInTestable' | null;
	clients?: Array<{ component: Component; readiness: string | null; sessionRef: string | null; userCode: string; invOrgId: string; probe: string; checkedUtc: string }>;
	resources: RunResource[];
	cleanup: string;
	updatedUtc: string;
};
export type RunLog = RunMessage & { seq: number; stage: string; createdUtc: string };
export type LogPage = { items: RunLog[]; nextCursor: number };
export type FileEvidence = { currentExists: boolean | null; currentIdentity: string | null; currentHash: string | null };
export type RecoveryDetail = FileEvidence & {
	mutationId: string; displayPath: string; originalExists: boolean; phase: string; decisionRev: number;
};
export type ResourceDecision = 'recheckStopped' | 'keepFields';
export type ResourceConfirmation = {
	resourceId: string; dispatchId: string; evidenceTag: string; decision: ResourceDecision;
};
export type ResourceRecoveryDetail = Omit<ResourceConfirmation, 'decision'> & {
	component: string; phase: string; pendingAction: string | null; debugTargets: [number, string][];
	currentFields: VisualStudioFields | null; expectedFields: VisualStudioFields | null; originalFields: VisualStudioFields | null;
	actions: ResourceDecision[];
};
type VisualStudioFields = {
	configuration: string | null; platform: string | null; startupProjects: string[]; suppressUi: boolean;
};
export type WorkspaceHold = {
	operationId: string; ownerKind: string; ownerRef: string; appInstance: string;
	displayPath: string; access: string; ownerState: string; resolution: string | null; canConfirm: boolean;
};

export type DatabaseProject = { name: string; environment: string; databaseType: string };
export interface ProfileConfig {
	accounts?: Account[];
	existingLocalApi?: { url: string; evidenceSource: { kind: 'localConfig'; path: string } };
	components: Component[];
	csharp?: { root: string; solution: string; buildConfig: string; platform?: string };
	web?: HostChoice & { mode: 'Local' | 'Remote'; autoLogin: boolean; account?: Account; backend?: Backend };
	api?: HostChoice;
	pda?: { root: string; script: string; loginFile: string; homeRoute: string; backend?: Backend; accounts: Account[] };
	database?: {
		connectorId: string; project: string; environment: '测试' | '正式'; databaseType: string;
		aliasTargets?: { alias: string; project: string; connectorId?: string; databaseType?: string }[];
	};
}

type TemplateAccount = Pick<Account, 'alias' | 'expectedOrg'>;
type TemplateHost = Pick<HostChoice, 'projectFile' | 'launchProfile'>;
export interface ProfileTemplate {
	format: 'smom-test-environment';
	version: 1;
	name: string;
	environment: Environment;
	components: Component[];
	csharp?: Omit<NonNullable<ProfileConfig['csharp']>, 'root'>;
	api?: TemplateHost;
	web?: TemplateHost & { mode: 'Local' | 'Remote'; autoLogin: boolean; backendSource?: Backend['source']; account?: TemplateAccount };
	pda?: { script: string; loginFile: string; homeRoute: string; backendSource: Backend['source']; accounts: TemplateAccount[] };
	databaseAliases: string[];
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
export type PublishCandidate = {
	root: string; solution: string; buildConfig: string;
	web: string | null; api: string | null; scan: ScanResult;
};
export type SecretChange = { scope: 'project'; alias: string; password: string };
export type SaveRequest = {
	draft: ProfileDraft;
	secrets: SecretChange[];
	rebindFromProjectId?: number;
	consolidate?: { records: { profileId: string; revision: number }[]; archiveIds: string[] };
};

export type ConnectorKind = 'database-mcp';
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

export type DraftRoots = { csharp?: string; pda?: string };
type DraftHost = { projectFile?: string; launchProfile?: string };
type DraftSuggestions = {
  components?: Component[]; solution?: string; buildConfig?: string; platform?: string;
  api?: DraftHost; web?: DraftHost & { mode?: 'Local' | 'Remote' };
  pda?: { script?: 'dev'; loginFile?: string; homeRoute?: string };
};
type PrepareProjectConfiguration = {
  requestId: string; correlationId?: string; projectId?: number; projectName?: string;
  profileId?: string; expectedRevision?: number; roots?: DraftRoots; suggestions: DraftSuggestions;
};
export type ProjectDraft = Omit<PrepareProjectConfiguration, 'projectName'> & { projectId: number; draftId: string };
