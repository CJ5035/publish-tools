<template>
	<el-form-item :label="label('projectFile')">
		<el-select :model-value="modelValue.projectFile" filterable allow-create clearable @update:model-value="selectHost">
			<el-option v-if="modelValue.projectFile && !host" :value="modelValue.projectFile" :label="modelValue.projectFile" />
			<el-option v-for="item in hosts" :key="item.projectFile" :value="item.projectFile" :label="item.projectFile" />
		</el-select>
	</el-form-item>
	<details :open="!!(modelValue.expectedEnvironment || modelValue.workingDirectory || modelValue.probe)">
		<summary>{{ label('advancedHost') }}</summary>
	<el-form-item :label="label('expectedEnvironment')">
		<el-input :model-value="modelValue.expectedEnvironment" placeholder="Development"
			@update:model-value="update({ expectedEnvironment: $event.trim() || undefined })" />
	</el-form-item>
	<el-form-item :label="label('workingDirectory')">
		<el-input :model-value="modelValue.workingDirectory" :placeholder="launch?.workingDirectory"
			@update:model-value="update({ workingDirectory: $event.trim() || undefined })" />
	</el-form-item>
	<el-form-item :label="label('hostProbe')">
		<el-switch :model-value="!!modelValue.probe"
			@update:model-value="update({ probe: $event ? { path: '/', status: 200 } : undefined })" />
	</el-form-item>
	<template v-if="modelValue.probe">
		<el-form-item :label="label('probePath')">
			<el-input :model-value="modelValue.probe.path" @update:model-value="updateProbe({ path: $event })" />
		</el-form-item>
		<el-form-item :label="label('probeStatus')">
			<el-input-number :model-value="modelValue.probe.status" :min="200" :max="499"
				@update:model-value="updateProbe({ status: $event ?? 200 })" />
		</el-form-item>
		<el-form-item :label="label('probeMarker')">
			<el-input :model-value="modelValue.probe.marker" @update:model-value="updateProbe({ marker: $event || undefined })" />
		</el-form-item>
	</template>
	</details>
	<el-form-item :label="label('launchProfile')">
		<el-select :model-value="modelValue.launchProfile" filterable allow-create clearable @update:model-value="selectLaunch">
			<el-option v-if="modelValue.launchProfile && !launch" :value="modelValue.launchProfile" :label="modelValue.launchProfile" />
			<el-option v-for="item in host?.launch" :key="item.name" :value="item.name" :label="item.name" />
		</el-select>
	</el-form-item>
	<el-descriptions v-if="launch" :column="1" size="small" border>
		<el-descriptions-item v-for="field in launchFields" :key="field" :label="label(field)">
			<span class="candidate-value">{{ launch[field] || label('unverified') }}</span>
		</el-descriptions-item>
		<el-descriptions-item :label="label('projectPlatform')">
			{{ mappings || label('unverified') }}
		</el-descriptions-item>
	</el-descriptions>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import type { HostChoice, LaunchCandidate, ScannedHost } from '@/types/testEnvironment';

const props = defineProps<{ modelValue: HostChoice; hosts: ScannedHost[]; buildConfig: string; platform?: string }>();
const emit = defineEmits<{ 'update:modelValue': [value: HostChoice] }>();
const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);
const launchFields = [
	'aspnetcoreEnvironment', 'applicationUrl', 'sourceDirectory', 'workingDirectory',
	'programBaseDirectory', 'sourceConfig', 'outputConfig', 'settingsFile',
] satisfies (keyof LaunchCandidate)[];
const host = computed(() => props.hosts.find((item) => item.projectFile === props.modelValue.projectFile));
const launch = computed(() => host.value?.launch.find((item) => item.name === props.modelValue.launchProfile));
const mappings = computed(() => host.value?.platformMappings
	.filter((item) => item.solutionConfig.toLowerCase() === props.buildConfig.toLowerCase() && (!props.platform || item.solutionPlatform.toLowerCase() === props.platform.toLowerCase()))
	.map((item) => `${item.solutionConfig}|${item.solutionPlatform} → ${item.projectPlatform}`).join(' · '));

function selectHost(value?: string) {
	const projectFile = value || '';
	update({ projectFile, launchProfile: '' });
}

function selectLaunch(value?: string) {
	update({ launchProfile: value || '' });
}

function update(fields: Partial<HostChoice>) {
	emit('update:modelValue', { ...props.modelValue, ...fields });
}

function updateProbe(fields: Partial<NonNullable<HostChoice['probe']>>) {
	if (props.modelValue.probe) update({ probe: { ...props.modelValue.probe, ...fields } });
}
</script>

<style scoped>
.candidate-value {
	overflow-wrap: anywhere;
}
</style>
