<template>
	<el-form-item :label="label('backendSource')">
		<el-select :model-value="modelValue?.source" clearable @update:model-value="setSource">
			<el-option :label="label('runApi')" value="runApi" />
			<el-option :label="label('existingApi')" value="existingApi" />
		</el-select>
	</el-form-item>
	<template v-if="modelValue?.source === 'existingApi'">
		<el-form-item :label="label('backendUrl')">
			<el-input :model-value="modelValue.url" @update:model-value="update({ url: $event })" />
		</el-form-item>
		<el-alert v-if="remote" :closable="false" :type="remote === 'sharedTestApi' ? 'info' : 'warning'" :title="label(remote)" />
        <template v-else>
        <el-form-item :label="label('identityEvidence')">
			<el-select :model-value="modelValue.evidenceSource?.kind" clearable @update:model-value="setEvidenceKind">
				<el-option :label="label('localConfig')" value="localConfig" />
				<el-option :label="label('identityEndpoint')" value="identityEndpoint" />
			</el-select>
		</el-form-item>
		<el-form-item v-if="modelValue.evidenceSource?.kind === 'localConfig'" :label="label('localConfig')">
			<el-input :model-value="modelValue.evidenceSource.path" @update:model-value="update({ evidenceSource: { kind: 'localConfig', path: $event } })" />
		</el-form-item>
		<el-form-item v-if="modelValue.evidenceSource?.kind === 'identityEndpoint'" :label="label('identityEndpoint')">
			<el-input :model-value="modelValue.evidenceSource.url" @update:model-value="update({ evidenceSource: { kind: 'identityEndpoint', url: $event } })" />
		</el-form-item>
        </template>
	</template>
</template>

<script setup lang="ts">
import { ElMessageBox } from 'element-plus';
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import type { Backend, EvidenceSource } from '@/types/testEnvironment';

const props = defineProps<{ modelValue?: Backend }>();
const emit = defineEmits<{ 'update:modelValue': [value: Backend | undefined] }>();
const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);

const remote = computed(() => {
    try {
        const { origin } = new URL(props.modelValue?.url ?? '');
        if (origin === 'http://10.2.200.50:8030') return 'sharedTestApi';
        if (origin === 'http://10.2.200.46:8035') return 'productionApi';
    } catch { /* URL is still being edited. */ }
    return '';
});

async function setSource(source?: Backend['source']) {
	const old = props.modelValue;
	if (source === old?.source) return;
	if (old?.url || old?.evidenceSource) {
		try { await ElMessageBox.confirm(label('dropEndpoint'), label('backendSource'), { type: 'warning' }); }
		catch { return; }
		if (old !== props.modelValue) return;
	}
	emit('update:modelValue', source ? { source } : undefined);
}

function update(fields: Partial<Backend>) {
	if (props.modelValue) emit('update:modelValue', { ...props.modelValue, ...fields });
}

function setEvidenceKind(kind?: EvidenceSource['kind']) {
	update({ evidenceSource: kind === 'localConfig' ? { kind, path: '' }
		: kind === 'identityEndpoint' ? { kind, url: '' } : undefined });
}
</script>
