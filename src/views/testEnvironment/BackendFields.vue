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

<script setup lang="ts">
import { useI18n } from 'vue-i18n';
import type { Backend, EvidenceSource } from '@/types/testEnvironment';

const props = defineProps<{ modelValue?: Backend }>();
const emit = defineEmits<{ 'update:modelValue': [value: Backend | undefined] }>();
const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);

function setSource(source?: Backend['source']) {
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
