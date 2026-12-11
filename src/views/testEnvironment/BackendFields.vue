<template>
	<el-form-item :label="label('backendSource')">
		<el-select :model-value="modelValue?.source" clearable @update:model-value="setSource">
			<el-option :label="label('runApi')" value="runApi" />
			<el-option :label="label('existingApi')" value="existingApi" />
		</el-select>
	</el-form-item>
	<template v-if="modelValue?.source === 'existingApi'">
		<el-form-item :label="label('backendUrl')">
			<el-input :model-value="modelValue.url" type="password" show-password :autocomplete="'off'"
				@update:model-value="$emit('update:modelValue', { source: 'existingApi', url: $event })" />
		</el-form-item>
		<el-form-item :label="label('identityEvidence')">
			<el-input :model-value="modelValue.identityEvidence" @update:model-value="setEvidence" />
		</el-form-item>
	</template>
</template>

<script setup lang="ts">
import { useI18n } from 'vue-i18n';
import type { Backend } from '@/types/testEnvironment';

const props = defineProps<{ modelValue?: Backend }>();
const emit = defineEmits<{ 'update:modelValue': [value: Backend | undefined] }>();
const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);

function setSource(source?: Backend['source']) {
	emit('update:modelValue', source ? { source } : undefined);
}

function setEvidence(identityEvidence: string) {
	emit('update:modelValue', { source: 'existingApi', url: props.modelValue?.url, identityEvidence });
}
</script>
