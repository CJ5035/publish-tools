import { cmdInvoke } from '@/utils/command';
import type {
	ConnectorItem, ConnectorKind, ConnectorPreview, ConnectorSaveRequest, ProfileDetail,
	McpEndpoints, ProfileFilter, ProfileItem, SaveRequest, ScanRequest, ScanResult,
} from '@/types/testEnvironment';

async function requestData<T>(command: string, request?: object): Promise<T> {
	const result = await cmdInvoke<T>(command, request === undefined ? {} : { request });
	if (result.code === 0) return result.data;
	const error = result.data as { message?: string; code?: string } | undefined;
	const message = typeof error?.message === 'string' ? error.message : result.msg;
	throw new Error(error?.code ? `${error.code} · ${message}` : message);
}

export const testEnvironmentDb = {
	list: (filter: ProfileFilter) => requestData<ProfileItem[]>('test_env_list_profiles', filter),
	get: (profileId: string) => requestData<ProfileDetail>('test_env_get_profile', { profileId }),
	scan: (request: ScanRequest) => requestData<ScanResult>('test_env_scan', request),
	save: (request: SaveRequest) => requestData<ProfileDetail>('test_env_save_profile', request),
	archive: (profileId: string, expectedRevision: number) =>
		requestData<void>('test_env_archive_profile', { profileId, expectedRevision }),
	listConnectors: () => requestData<ConnectorItem[]>('test_env_list_connectors'),
	saveConnector: (request: ConnectorSaveRequest) => requestData<ConnectorItem>('test_env_save_connector', request),
	previewConnectorFile: (path: string) => requestData<ConnectorPreview[]>('test_env_preview_connector_file', { path }),
	importConnector: (path: string, name: string, kind: ConnectorKind, previewToken: string) =>
		requestData<ConnectorItem>('test_env_import_connector', { path, name, kind, previewToken }),
	getEndpoints: () => requestData<McpEndpoints>('test_env_get_endpoints'),
	setMcpEnabled: (enabled: boolean) => requestData<McpEndpoints>('test_env_set_mcp_enabled', { enabled }),
	getClientConfig: () => requestData<object>('test_env_get_client_config'),
};
