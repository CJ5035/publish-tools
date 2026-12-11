<template>
	<el-dialog :model-value="modelValue" :title="label('connectors')" width="min(760px, 95vw)"
		@update:model-value="$emit('update:modelValue', $event)" @close="reset">
		<div class="connector-tools">
			<el-button :disabled="busy" @click="startDraft()">{{ label('newConnector') }}</el-button>
			<el-button :disabled="busy" @click="chooseFile">{{ label('importService') }}</el-button>
		</div>
		<el-table :data="items" size="small">
			<el-table-column prop="kind" :label="label('connectorType')" width="145" />
			<el-table-column prop="endpoint" :label="label('publicEndpoint')" min-width="180" />
			<el-table-column :label="label('authentication')" width="110">
				<template #default="{ row }">{{ label(row.hasCredential ? 'configured' : 'notConfigured') }}</template>
			</el-table-column>
			<el-table-column width="82">
				<template #default="{ row }"><el-button link type="primary" :disabled="busy" @click="startDraft(row)">{{ label('edit') }}</el-button></template>
			</el-table-column>
		</el-table>

		<el-form v-if="importPath" label-position="top" class="connector-form">
			<el-form-item :label="label('publicServiceCandidates')">
				<el-select v-model="selectedName" :disabled="busy">
					<el-option v-for="item in previews" :key="item.name" :label="item.name" :value="item.name" />
				</el-select>
			</el-form-item>
			<el-empty v-if="!previews.length" :description="label('noServices')" :image-size="64" />
			<template v-if="selectedService">
				<el-alert v-if="!selectedService.endpoint" :title="label('serviceUnavailable')" type="warning" :closable="false" />
				<template v-else>
					<el-form-item :label="label('publicEndpoint')">
						<span class="connector-endpoint">{{ selectedService.endpoint }}</span>
					</el-form-item>
					<el-form-item :label="label('connectorType')"><el-select v-model="importKind" :disabled="busy">
						<el-option v-for="kind in kinds" :key="kind" :value="kind" :label="kind" />
					</el-select></el-form-item>
					<el-alert v-if="selectedService.needsAuth" :title="label('manualAuthentication')" type="warning" :closable="false" />
					<el-button v-if="selectedService.needsAuth" :disabled="busy" @click="usePublicEndpoint">{{ label('enterAuthentication') }}</el-button>
					<el-button v-else type="primary" :loading="busy" @click="importSelected">{{ label('importSelected') }}</el-button>
				</template>
			</template>
			<el-button :disabled="busy" @click="reset">{{ label('cancel') }}</el-button>
		</el-form>

		<el-form v-if="draft" label-position="top" class="connector-form" @submit.prevent="save">
			<el-form-item :label="label('connectorType')">
				<el-select v-model="draft.kind" :disabled="busy || !!draft.id"><el-option v-for="kind in kinds" :key="kind" :value="kind" :label="kind" /></el-select>
			</el-form-item>
			<el-form-item :label="label('publicEndpoint')"><el-input v-model="draft.endpoint" :disabled="busy" /></el-form-item>
			<el-form-item :label="label('authentication')">
				<el-select v-model="authMode" :disabled="busy">
					<el-option :label="label(draft.id ? 'keepAuthentication' : 'notConfigured')" value="keep" />
					<el-option :label="label('replaceAuthentication')" value="replace" />
					<el-option v-if="draft.id" :label="label('removeAuthentication')" value="clear" />
				</el-select>
			</el-form-item>
			<template v-if="authMode === 'replace'">
				<div v-for="(header, index) in headers" :key="index" class="header-row">
					<el-input v-model="header.name" :aria-label="label('headerName')" :placeholder="label('headerName')" :disabled="busy" />
					<el-input v-model="header.value" type="password" autocomplete="off"
						:aria-label="label('headerValue')" :placeholder="label('headerValue')" :disabled="busy" />
					<el-button :disabled="busy || headers.length === 1" @click="headers.splice(index, 1)">{{ label('remove') }}</el-button>
				</div>
				<el-button :disabled="busy" @click="headers.push({ name: '', value: '' })">{{ label('addHeader') }}</el-button>
			</template>
			<div class="connector-tools">
				<el-button type="primary" native-type="submit" :loading="busy">{{ label('save') }}</el-button>
				<el-button :disabled="busy" @click="reset">{{ label('cancel') }}</el-button>
			</div>
		</el-form>
	</el-dialog>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { ElMessage } from 'element-plus';
import { open } from '@tauri-apps/plugin-dialog';
import { testEnvironmentDb } from '@/database/testEnvironment';
import type { ConnectorItem, ConnectorKind, ConnectorPreview, ConnectorSaveRequest } from '@/types/testEnvironment';

const props = defineProps<{ modelValue: boolean; items: ConnectorItem[] }>();
const emit = defineEmits<{ 'update:modelValue': [value: boolean]; saved: [item: ConnectorItem] }>();
const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);
const kinds: ConnectorKind[] = ['database-mcp', 'tfs-mcp'];
const draft = ref<ConnectorSaveRequest>();
const authMode = ref<'keep' | 'replace' | 'clear'>('keep');
const headers = ref([{ name: 'Authorization', value: '' }]);
const importPath = ref('');
const previews = ref<ConnectorPreview[]>([]);
const selectedName = ref('');
const importKind = ref<ConnectorKind>('database-mcp');
const busy = ref(false);
const selectedService = computed(() => previews.value.find((item) => item.name === selectedName.value));

watch(authMode, () => { headers.value = [{ name: 'Authorization', value: '' }]; });

function reset() {
	draft.value = undefined;
	authMode.value = 'keep';
	headers.value = [{ name: 'Authorization', value: '' }];
	importPath.value = '';
	previews.value = [];
	selectedName.value = '';
	importKind.value = 'database-mcp';
}

function startDraft(item?: ConnectorItem) {
	reset();
	draft.value = {
		id: item?.id,
		expectedVersion: item?.version,
		kind: item?.kind ?? 'database-mcp',
		transport: 'http',
		endpoint: item?.endpoint ?? '',
	};
}

async function chooseFile() {
	busy.value = true;
	try {
		const path = await open({ multiple: false, filters: [{ name: 'JSON', extensions: ['json'] }] });
		if (!path || !props.modelValue) return;
		const available = await testEnvironmentDb.previewConnectorFile(path);
		if (!props.modelValue) return;
		reset();
		importPath.value = path;
		previews.value = available;
		if (available.length === 1) selectedName.value = available[0].name;
	} catch (error) {
		ElMessage.error(error instanceof Error ? error.message : label('operationFailed'));
	} finally {
		busy.value = false;
	}
}

function usePublicEndpoint() {
	const endpoint = selectedService.value?.endpoint;
	const kind = importKind.value;
	if (!endpoint) return;
	startDraft();
	draft.value = { kind, endpoint, transport: 'http' };
	authMode.value = 'replace';
}

async function importSelected() {
	const item = selectedService.value;
	if (!item?.endpoint || item.needsAuth || busy.value) return;
	busy.value = true;
	try {
		emit('saved', await testEnvironmentDb.importConnector(importPath.value, item.name, importKind.value, item.previewToken));
		reset();
	} catch (error) {
		ElMessage.error(error instanceof Error ? error.message : label('operationFailed'));
	} finally {
		busy.value = false;
	}
}

async function save() {
	if (!draft.value || busy.value) return;
	busy.value = true;
	try {
		const request = { ...draft.value, endpoint: draft.value.endpoint.trim() };
		if (authMode.value === 'clear') request.auth = null;
		if (authMode.value === 'replace') {
			const entries = headers.value.map(({ name, value }) => [name.trim(), value] as const);
			const names = new Set(entries.map(([name]) => name.toLowerCase()));
			if (names.size !== entries.length || entries.some(([name, value]) => !name || !value)) {
				throw new Error(label('invalidHeaders'));
			}
			request.auth = { headers: Object.fromEntries(entries) };
		}
		emit('saved', await testEnvironmentDb.saveConnector(request));
		reset();
	} catch (error) {
		ElMessage.error(error instanceof Error ? error.message : label('operationFailed'));
	} finally {
		headers.value = [{ name: 'Authorization', value: '' }];
		busy.value = false;
	}
}
</script>

<style scoped>
.connector-form, .connector-tools { margin-top: 14px; }
.connector-tools { margin-bottom: 12px; }
.connector-endpoint { overflow-wrap: anywhere; }
.connector-form .el-alert { margin-bottom: 12px; }
.header-row { display: grid; grid-template-columns: 1fr 1fr auto; gap: 8px; margin-bottom: 8px; }
</style>
