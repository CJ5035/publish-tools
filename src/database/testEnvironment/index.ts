import { cmdInvoke } from '@/utils/command';
import type {
	DatabaseProject, ConnectorItem, ConnectorKind, ConnectorPreview, ConnectorSaveRequest, ProfileDetail, ProfileTemplate,
	McpEndpoints, Environment, PublishCandidate, ProfileFilter, ProfileItem, SaveRequest, ScanRequest, ScanResult,
	CheckRequest, CheckSummary, FileEvidence, LogPage, RecoveryDetail, ResourceConfirmation, ResourceRecoveryDetail,
	RunSummary, StartRequest, WorkspaceHold, ProjectDraft,
} from '@/types/testEnvironment';

async function requestData<T>(command: string, request?: object): Promise<T> {
	const result = await cmdInvoke<T>(command, request === undefined ? {} : { request });
	if (result.code === 0) return result.data;
	if (typeof result.data === 'string') throw new Error(result.data);
	const error = result.data as { message?: string; code?: string } | undefined;
	const message = typeof error?.message === 'string' ? error.message : result.msg;
	throw Object.assign(new Error(error?.code ? `${error.code} · ${message}` : message), { code: error?.code });
}

export const testEnvironmentDb = {
	takeProjectDraft: (draftId: string) => requestData<ProjectDraft>('test_env_take_project_draft', { draftId }),
	previewProfile: (profileId: string) => requestData<{ template: ProfileTemplate; revision: number }>('test_env_preview_template', { source: 'profile', profileId }),
	previewFile: (path: string) => requestData<{ template: ProfileTemplate }>('test_env_preview_template', { source: 'file', path }),
	exportTemplate: (profileId: string, expectedRevision: number, path: string) => requestData<void>('test_env_export_template', { profileId, expectedRevision, path }),
	list: (filter: ProfileFilter) => requestData<ProfileItem[]>('test_env_list_profiles', filter),
	get: (profileId: string) => requestData<ProfileDetail>('test_env_get_profile', { profileId }),
	publishCandidates: (projectId: number, environment: Environment) =>
		requestData<PublishCandidate[]>('test_env_publish_candidates', { projectId, environment }),
	scan: (request: ScanRequest) => requestData<ScanResult>('test_env_scan', request),
	save: (request: SaveRequest) => requestData<ProfileDetail>('test_env_save_project_profile', request),
	archive: (profileId: string, expectedRevision: number) =>
		requestData<void>('test_env_archive_profile', { profileId, expectedRevision }),
	databaseProjects: (connectorId: string) => requestData<DatabaseProject[]>('test_env_database_projects', { connectorId }),
	listConnectors: () => requestData<ConnectorItem[]>('test_env_list_connectors'),
	saveConnector: (request: ConnectorSaveRequest) => requestData<ConnectorItem>('test_env_save_connector', request),
	previewConnectorFile: (path: string) => requestData<ConnectorPreview[]>('test_env_preview_connector_file', { path }),
	importConnector: (path: string, name: string, kind: ConnectorKind, previewToken: string) =>
		requestData<ConnectorItem>('test_env_import_connector', { path, name, kind, previewToken }),
	getEndpoints: () => requestData<McpEndpoints>('test_env_get_endpoints'),
	setMcpEnabled: (enabled: boolean) => requestData<McpEndpoints>('test_env_set_mcp_enabled', { enabled }),
	getClientConfig: () => requestData<object>('test_env_get_client_config'),
	start: (request: StartRequest) => requestData<RunSummary>('test_env_start', request),
	check: (request: CheckRequest) => requestData<CheckSummary>('test_env_check_environment', request),
	status: (runId: string) => requestData<RunSummary>('test_env_status', { runId }),
	retryLogin: (runId: string, checkedUtc: string, continueWeb = false) => requestData<RunSummary>('test_env_retry_login', { runId, checkedUtc, continueWeb }),
	stop: (runId: string) => requestData<RunSummary>('test_env_stop', { runId }),
	logs: (runId: string, cursor: number) => requestData<LogPage>('test_env_logs', { runId, cursor }),
	runs: (profileId?: string) => requestData<RunSummary[]>('test_env_list_runs', { profileId }),
	recovery: (runId: string) => requestData<RecoveryDetail[]>('test_env_get_recovery_details', { runId }),
	resourceRecovery: (runId: string) => requestData<ResourceRecoveryDetail[]>('test_env_resource_recovery_details', { runId }),
	retryRecovery: (runId: string, confirmation?: ResourceConfirmation) =>
		requestData<RunSummary>('test_env_retry_recovery', { runId, confirmation }),
	keepCurrent: (request: FileEvidence & { mutationId: string; decisionRev: number }) =>
		requestData<RunSummary>('test_env_keep_current', request),
	saveRecoveryCopy: (mutationId: string, destination: string) =>
		requestData<void>('test_env_save_recovery_copy', { mutationId, destination }),
	workspaceHolds: () => requestData<WorkspaceHold[]>('workspace_list_holds'),
	recheckWorkspace: (operationId: string, appInstance: string) =>
		requestData<void>('workspace_recheck', { operationId, appInstance }),
	confirmWorkspace: (operationId: string, appInstance: string, resolution: string) =>
		requestData<void>('workspace_confirm_finished', { operationId, appInstance, resolution }),
};
