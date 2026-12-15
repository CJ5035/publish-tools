<template>
	<section class="test-environment layout-padding">
		<div class="test-environment-toolbar">
			<h2>{{ label('title') }}</h2>
			<el-switch :model-value="testEndpoint?.enabled ?? false" :disabled="!testEndpoint" :loading="testMcpSaving"
				:active-text="$t('message.settings.mcpTestEnabled')" :aria-label="$t('message.settings.mcpTestEnabled')"
				@change="setTestMcp" />
			<span v-if="testEndpoint?.message" class="test-endpoint-error">{{ testEndpoint.message }}</span>
			<el-button @click="router.push({ path: '/settings', query: { mcp: 'connection' } })">{{ $t('message.settings.mcpConfigBtn') }}</el-button>
			<el-button @click="connectorsOpen = true">{{ label('connectors') }}</el-button>
			<el-button @click="openHistory()">{{ label('runs') }}</el-button>
			<el-button @click="openHolds">{{ label('workspaceHolds') }}</el-button>
		</div>
		<div class="test-environment-toolbar">
			<el-select v-model="filter.projectId" clearable filterable :placeholder="label('project')" :aria-label="label('project')"
				@change="refreshProfiles()">
				<el-option v-for="project in projects" :key="project.id!" :value="project.id!" :label="project.name || String(project.id)" />
			</el-select>
			<el-select v-model="filter.environment" clearable :placeholder="label('environment')" :aria-label="label('environment')"
				@change="refreshProfiles()">
				<el-option v-for="environment in environments" :key="environment" :value="environment" :label="displayEnvironment(environment)" />
			</el-select>
			<el-button :disabled="busy" @click="transferTemplate()">{{ label('importTemplate') }}</el-button>
			<el-button type="primary" :disabled="busy" @click="newProfile">{{ label('newProfile') }}</el-button>
		</div>
		<el-alert v-if="loadError" :title="loadError" type="error" :closable="false" />
		<el-table v-loading="loadingProfiles" :data="profiles" :empty-text="label('noProfiles')" :max-height="360" row-key="profileId" highlight-current-row
			:current-row-key="editor?.profileId">
			<el-table-column :label="label('name')" prop="name" min-width="145" />
			<el-table-column :label="label('project')" min-width="120">
				<template #default="{ row }">{{ projectName(row.projectId) }}</template>
			</el-table-column>
			<el-table-column :label="label('environment')" width="135">
				<template #default="{ row }">{{ displayEnvironment(row.environment) }}</template>
			</el-table-column>
			<el-table-column :label="label('missingFields')" min-width="185">
				<template #default="{ row }">{{ row.missingFields.join(' · ') || '—' }}</template>
			</el-table-column>
			<el-table-column :label="label('runStatus')" min-width="105">
				<template #default="{ row }">{{ row.lastStatus ? label(`statuses.${row.lastStatus}`) : '—' }}</template>
			</el-table-column>
			<el-table-column min-width="180">
				<template #default="{ row }">
					<el-button link type="primary" :disabled="busy" @click="openProfile(row.profileId)">{{ label('edit') }}</el-button>
					<el-button link type="primary" :disabled="runBusy" @click="prepareStart(row.profileId)">{{ label('startRun') }}</el-button>
					<el-button link @click="openHistory(row.profileId)">{{ label('runs') }}</el-button>
				</template>
			</el-table-column>
		</el-table>

		<el-dialog v-model="runsOpen" :title="label('runs')" width="min(920px, 96vw)">
			<el-form v-if="runForm" label-position="top" class="run-start-form" :disabled="runBusy">
				<el-form-item :label="label('components')">
					<el-checkbox-group v-model="runForm.components">
						<el-checkbox v-for="component in components" :key="component" :value="component">{{ component }}</el-checkbox>
					</el-checkbox-group>
				</el-form-item>
				<el-form-item v-if="runForm.components.includes('WebClient')" :label="label('mode')">
					<el-select v-model="runForm.webClientMode" clearable>
						<el-option label="Local" value="Local" /><el-option label="Remote" value="Remote" />
					</el-select>
				</el-form-item>
				<el-form-item v-if="runForm.components.includes('PDA') && runPdaAliases.length" :label="label('alias')">
					<el-select v-model="runForm.pdaAccountAlias" clearable>
						<el-option v-for="alias in runPdaAliases" :key="alias" :label="alias" :value="alias" />
					</el-select>
				</el-form-item>
				<el-alert v-if="runForm.components.includes('PDA')" type="warning" :closable="false" :title="label('pdaWarning')" />
				<el-button type="primary" :loading="runBusy" :disabled="!runForm.components.length" @click="submitRun(false)">{{ label('startRun') }}</el-button>
				<el-button :loading="runBusy" :disabled="!runForm.components.length" @click="checkRun">{{ label('checkEnvironment') }}</el-button>
				<template v-if="runCheck">
					<el-alert :title="label(runCheck.canStart ? 'canStart' : 'cannotStart')"
						:type="runCheck.canStart ? 'success' : 'warning'" :closable="false" />
					<ul class="run-log">
						<li v-for="(check, index) in runCheck.checks" :key="index">
							{{ label(`checkStatus.${check.status}`) }} · {{ check.component || check.source }} · {{ check.code }} · {{ check.message }}
							<el-button v-if="check.field && check.status !== 'Verified'" link @click="locateCheck(runCheck.profileId, check.field)">
								{{ label('locateField') }}
							</el-button>
						</li>
					</ul>
				</template>
			</el-form>
			<div class="test-environment-toolbar">
				<el-button v-if="pendingStart" :loading="runBusy" @click="submitRun(true)">{{ label('retryStart') }}</el-button>
				<el-button :loading="runBusy" @click="updateRuns">{{ label('refreshRuns') }}</el-button>
			</div>
			<el-alert v-if="runError" :title="runError" type="error" :closable="false" />
			<el-table :data="runs" :max-height="260" highlight-current-row row-key="runId" :current-row-key="selectedRun?.runId"
				@row-click="selectRun">
				<el-table-column :label="label('runId')" prop="runId" min-width="180" show-overflow-tooltip />
				<el-table-column :label="label('runStatus')" min-width="110">
					<template #default="{ row }">{{ label(`statuses.${row.status}`) }}</template>
				</el-table-column>
				<el-table-column :label="label('components')" min-width="130">
					<template #default="{ row }">{{ row.components.join(' · ') }}</template>
				</el-table-column>
				<el-table-column :label="label('runUpdated')" width="180">
					<template #default="{ row }">{{ new Date(row.updatedUtc).toLocaleString() }}</template>
				</el-table-column>
			</el-table>
			<section v-if="selectedRun" class="run-details">
				<div class="test-environment-toolbar">
					<strong>{{ label(`statuses.${selectedRun.status}`) }}</strong>
					<span>{{ selectedRun.stage }} · {{ selectedRun.cleanup }}</span>
					<el-tag v-if="selectedRun.readiness" type="success">{{ label(selectedRun.readiness) }}</el-tag>
					<el-button v-if="running(selectedRun)" :loading="runBusy" @click="runAction(() => testEnvironmentDb.stop(selectedRun!.runId))">{{ label('stopRun') }}</el-button>
					<el-button v-if="selectedRun.status === 'NeedsAttention' || selectedRun.status === 'Stopping'" :loading="runBusy"
						@click="runAction(() => testEnvironmentDb.retryRecovery(selectedRun!.runId))">{{ label('retryRecovery') }}</el-button>
				</div>
				<el-alert v-if="selectedRun.error" :title="`${selectedRun.error.code} · ${selectedRun.error.message}`" type="warning" :closable="false" />
				<el-alert v-if="selectedRun.attention && selectedRun.attention.code !== selectedRun.error?.code"
					:title="`${selectedRun.attention.code} · ${selectedRun.attention.message}`" type="warning" :closable="false" />
				<p v-if="selectedRun.readiness === 'LoggedInTestable' && selectedRun.components.includes('WebClient') && !selectedRun.clients?.some(c => c.component === 'WebClient')">
					WebClient · {{ label('LoginPageAvailable') }}
				</p>
				<p v-for="client in selectedRun.clients" :key="client.component">
					<strong>{{ client.component }} · {{ client.userCode }} · {{ label('organization') }} {{ client.invOrgId }}</strong>
					{{ client.probe }} · {{ new Date(client.checkedUtc).toLocaleString() }}
					<code v-if="client.sessionRef">{{ client.sessionRef }}</code>
				</p>
				<ul v-if="selectedRun.resources.length" class="recovery-list">
					<li v-for="resource in selectedRun.resources" :key="resource.resourceId">
						<strong>{{ resource.component }} · {{ resource.phase }}</strong>
						<span>{{ resource.projectPath || resource.component }} · {{ resource.endpoint || resource.localPort }}</span>
						<span>VS {{ resource.vsOwner }} {{ resource.vsPid }} {{ resource.vsCreated }} · Host {{ resource.hostOwner }} {{ resource.hostPid }} {{ resource.hostCreated }}</span>
					</li>
				</ul>
				<ul v-if="selectedRun.checks.length" class="run-log">
					<li v-for="(check, index) in selectedRun.checks" :key="index">
						{{ new Date(check.checkedUtc).toLocaleTimeString() }} · {{ label(`checkStatus.${check.status}`) }} · {{ check.component || check.source }} · {{ check.message }}
						<el-button v-if="check.field && check.status !== 'Verified'" link @click="locateCheck(selectedRun.profileId, check.field)">
							{{ label('locateField') }}
						</el-button>
					</li>
				</ul>
				<ul v-if="resourceRecoveries.length" class="recovery-list">
					<li v-for="item in resourceRecoveries" :key="item.resourceId">
						<strong>{{ item.component }} · {{ item.pendingAction || item.phase }}</strong>
						<span v-if="item.debugTargets.length">{{ item.debugTargets.map(([pid, ticks]) => `${pid} / ${ticks}`).join(' · ') }}</span>
						<span v-if="item.currentFields">{{ label('currentVsFields') }} {{ formatVsFields(item.currentFields) }}</span>
						<span v-if="item.expectedFields">{{ label('expectedVsFields') }} {{ formatVsFields(item.expectedFields) }}</span>
						<span v-if="item.originalFields">{{ label('originalVsFields') }} {{ formatVsFields(item.originalFields) }}</span>
						<el-button v-for="action in item.actions" :key="action" :disabled="runBusy" @click="confirmResource(item, action)">
							{{ label(action) }}
						</el-button>
					</li>
				</ul>
				<ul v-if="recoveries.length" class="recovery-list">
					<li v-for="item in recoveries" :key="item.mutationId">
						<strong>{{ item.displayPath }}</strong>
						<span>{{ item.phase }} · {{ item.currentHash || label(item.currentExists === false ? 'fileMissing' : 'fileUnverified') }}</span>
						<div v-if="item.phase === 'Conflict'">
							<el-button :disabled="runBusy || item.currentExists === null" @click="keepCurrent(item)">{{ label('keepCurrent') }}</el-button>
							<el-button v-if="item.originalExists" :disabled="runBusy" @click="saveOriginal(item)">{{ label('saveOriginal') }}</el-button>
						</div>
					</li>
				</ul>
				<ul v-if="runLogs.length" class="run-log">
					<li v-for="entry in runLogs" :key="entry.seq">{{ new Date(entry.createdUtc).toLocaleTimeString() }} · {{ entry.code }} · {{ entry.message }}</li>
				</ul>
				<el-button v-if="hasMoreLogs" @click="loadRunDetails">{{ label('moreLogs') }}</el-button>
			</section>
		</el-dialog>

		<el-dialog v-model="holdsOpen" :title="label('workspaceHolds')" width="min(900px, 96vw)">
			<el-alert v-if="holdsError" :title="holdsError" type="error" :closable="false" />
			<el-button @click="loadHolds">{{ label('refreshRuns') }}</el-button>
			<el-table :data="holds" :max-height="415">
				<el-table-column :label="label('workspaceOwner')" width="180" show-overflow-tooltip>
					<template #default="{ row }">{{ row.ownerKind }} · {{ row.ownerRef }}</template>
				</el-table-column>
				<el-table-column :label="label('workspacePath')" prop="displayPath" min-width="200" show-overflow-tooltip />
				<el-table-column :label="label('runStatus')" width="147" prop="ownerState" />
				<el-table-column width="128">
					<template #default="{ row }"><el-button v-if="row.canConfirm" link @click="confirmHold(row)">{{ label('confirmHold') }}</el-button>
                        <el-button v-else-if="row.ownerKind !== 'test' && row.ownerState !== 'ReleasedConfirmed'" link @click="recheckHold(row)">{{ $t('message.shutdown.retry') }}</el-button></template>
				</el-table-column>
			</el-table>
		</el-dialog>

		<el-card v-if="editor" class="test-environment-editor" shadow="never">
			<template #header>
				<div class="test-environment-toolbar">
					<el-alert v-if="imported" :closable="false" type="warning" :title="label('rebindTemplate') + ' · ' + (imported.databaseAliases.join(', ') || '—')" />
					<strong>{{ editor.profileId ? editor.name : label('newProfile') }}</strong>
					<el-tag v-if="editor.expectedRevision" size="small" type="info">{{ label('revision') }} {{ editor.expectedRevision }}</el-tag>
					<div class="test-environment-actions">
						<el-button v-if="editor.profileId" :disabled="busy" @click="transferTemplate(editor.profileId)">{{ label('exportTemplate') }}</el-button>
						<el-button v-if="editor.profileId" :disabled="busy" @click="copyProfile">{{ label('copyProfile') }}</el-button>
						<el-button v-if="editor.profileId" :disabled="busy" @click="archiveProfile">{{ label('archive') }}</el-button>
						<el-button :disabled="busy" @click="clearEditor()">{{ label('cancel') }}</el-button>
						<el-button type="primary" :loading="busy" @click="saveProfile">{{ label('save') }}</el-button>
					</div>
				</div>
			</template>
			<el-form label-position="top" :disabled="busy" @submit.prevent="saveProfile">
				<div class="editor-grid">
					<el-form-item :label="label('name')" required><el-input v-model="editor.name" /></el-form-item>
					<el-form-item :label="label('project')" required>
						<el-select v-model="editor.projectId" filterable>
							<el-option v-if="editor.projectId && !projects.some((project) => project.id === editor?.projectId)"
								:value="editor.projectId" :label="projectName(editor.projectId)" disabled />
							<el-option v-for="project in projects" :key="project.id!" :value="project.id!" :label="project.name || String(project.id)" />
						</el-select>
					</el-form-item>
					<el-form-item :label="label('environment')" required>
						<el-select v-model="editor.environment">
							<el-option v-for="environment in environments" :key="environment" :value="environment" :label="displayEnvironment(environment)" />
						</el-select>
					</el-form-item>
				</div>
				<el-form-item data-check-field="components" :label="label('components')"><el-checkbox-group v-model="editor.config.components">
					<el-checkbox v-for="component in components" :key="component" :value="component">{{ component }}</el-checkbox>
				</el-checkbox-group></el-form-item>
				<el-form-item :label="label('publishCandidates')">
					<el-button :disabled="!editor.projectId" @click="loadPublishCandidates">{{ label('loadCandidates') }}</el-button>
					<ul v-if="publishCandidates.length" class="publish-candidates">
						<li v-for="item in publishCandidates" :key="item.label">{{ item.label }} · {{ item.path }}</li>
					</ul>
				</el-form-item>
				<el-divider v-if="hasCsharp" content-position="left">{{ label('csharp') }}</el-divider>
				<template v-if="hasCsharp">
					<el-form-item :label="label('csharpRoot')"><el-input v-model="editor.config.csharp.root" @change="resetCsharp">
						<template #append><el-button @click="chooseDirectory('csharp')">{{ label('chooseDirectory') }}</el-button></template>
					</el-input></el-form-item>
					<el-button :disabled="!editor.config.csharp.root" :loading="scanningCsharp" @click="scanCsharp(true)">{{ label('scan') }}</el-button>
					<div class="editor-grid scan-fields">
						<el-form-item :label="label('solution')"><el-select v-model="editor.config.csharp.solution" filterable clearable
							@change="changeSolution">
							<el-option v-for="solution in solutionOptions" :key="solution" :value="solution" :label="solution" />
						</el-select></el-form-item>
						<el-form-item :label="label('buildConfig')"><el-select v-model="editor.config.csharp.buildConfig" filterable allow-create
							@change="rescanCsharpSelection">
							<el-option v-for="config in buildOptions" :key="config" :value="config" :label="config" />
						</el-select></el-form-item>
						<el-form-item :label="label('solutionPlatform')"><el-select v-model="editor.config.csharp.platform" clearable filterable allow-create
							@change="rescanCsharpSelection">
							<el-option v-for="platform in platformOptions" :key="platform" :value="platform" :label="platform" />
						</el-select></el-form-item>
					</div>
					<el-alert v-for="item in csharpScan?.diagnostics" :key="item" :title="item" type="info" :closable="false" />
				</template>
				<template v-if="editor.config.components.includes('WebApiHost')">
					<el-divider content-position="left">WebApiHost</el-divider>
					<div data-check-field="api.projectFile">
						<HostFields v-model="editor.config.api" :hosts="apiHosts" :build-config="editor.config.csharp.buildConfig"
							:platform="editor.config.csharp.platform" />
					</div>
				</template>
				<template v-if="editor.config.components.includes('WebClient')">
					<el-divider content-position="left">WebClient</el-divider>
					<div class="editor-grid">
						<el-form-item :label="label('mode')"><el-select v-model="editor.config.web.mode">
							<el-option value="Local" label="Local" /><el-option value="Remote" label="Remote" />
						</el-select></el-form-item>
						<el-form-item data-check-field="web.browser" :label="label('webBrowser')">
							<el-select v-model="editor.config.web.browser" filterable clearable @visible-change="loadBrowsers">
								<el-option v-for="b in browsers" :key="b.id" :label="b.name + ' · ' + b.id" :value="b.id" :disabled="b.busy" />
							</el-select>
							<small>{{ label('privateBrowser') }}</small>
						</el-form-item>
						<el-form-item data-check-field="web.autoLogin" :label="label('autoLogin')"><el-switch v-model="editor.config.web.autoLogin" /></el-form-item>
					</div>
					<div data-check-field="web.projectFile">
						<HostFields :model-value="editor.config.web" :hosts="webHosts"
							:build-config="editor.config.csharp.buildConfig" :platform="editor.config.csharp.platform"
							@update:model-value="Object.assign(editor.config.web, $event)" />
					</div>
					<div v-if="editor.config.web.mode === 'Remote'" data-check-field="web.backend">
						<BackendFields v-model="editor.config.web.backend" />
					</div>
					<div v-if="editor.config.web.autoLogin" class="editor-grid">
						<el-form-item :label="label('alias')"><el-input data-check-field="web.account" v-model="editor.config.web.account.alias" /></el-form-item>
						<el-form-item :label="label('username')"><el-input v-model="editor.config.web.account.username" /></el-form-item>
						<el-form-item :label="label('organization')"><el-input v-model="editor.config.web.account.expectedOrg" /></el-form-item>
						<el-form-item :label="label('password')"><el-input v-model="webPassword" type="password" autocomplete="new-password"
							:placeholder="label(editor.config.web.account.credentialRef ? 'configured' : 'notConfigured')" /></el-form-item>
					</div>
				</template>
				<template v-if="editor.config.components.includes('PDA')">
					<el-divider content-position="left">PDA</el-divider>
					<el-form-item :label="label('pdaRoot')"><el-input data-check-field="pda.root" v-model="editor.config.pda.root" @change="resetPda">
						<template #append><el-button @click="chooseDirectory('pda')">{{ label('chooseDirectory') }}</el-button></template>
					</el-input></el-form-item>
					<el-button :disabled="!editor.config.pda.root" :loading="scanningPda" @click="scanPda">{{ label('scan') }}</el-button>
					<div class="editor-grid scan-fields">
						<el-form-item :label="label('pdaScript')"><el-select v-model="editor.config.pda.script" filterable allow-create clearable
							@change="pdaScriptSelected = true">
							<el-option v-for="script in pdaScripts" :key="script" :value="script" :label="script" />
						</el-select></el-form-item>
						<el-form-item :label="label('loginFile')"><el-input v-model="editor.config.pda.loginFile" /></el-form-item>
						<el-form-item :label="label('homeRoute')"><el-input v-model="editor.config.pda.homeRoute" /></el-form-item>
						<el-form-item data-check-field="pda.browser" :label="label('pdaBrowser')">
							<el-select v-model="editor.config.pda.browser" filterable clearable @visible-change="loadBrowsers">
								<el-option v-for="b in browsers" :key="b.id" :label="b.name + ' · ' + b.id" :value="b.id" :disabled="b.busy" />
							</el-select>
							<small>{{ label('privateBrowser') }}</small>
						</el-form-item>
					</div>
					<el-alert v-for="item in pdaScan?.diagnostics" :key="item" :title="item" type="info" :closable="false" />
					<div data-check-field="pda.backend"><BackendFields v-model="editor.config.pda.backend" /></div>
					<el-alert type="warning" :closable="false" :title="label('pdaWarning')" />
					<div data-check-field="pda.accounts" v-for="(account, index) in editor.config.pda.accounts" :key="index" class="editor-grid account-fields">
						<el-form-item :label="label('alias')"><el-input v-model="account.alias" /></el-form-item>
						<el-form-item :label="label('username')"><el-input v-model="account.username" /></el-form-item>
						<el-form-item :label="label('organization')"><el-input v-model="account.expectedOrg" /></el-form-item>
						<el-form-item :label="label('password')"><el-input v-model="pdaPasswords[index]" type="password" autocomplete="new-password"
							:placeholder="label(account.credentialRef ? 'configured' : 'notConfigured')" /></el-form-item>
						<el-button @click="removeAccount(index)">{{ label('removeAccount') }}</el-button>
					</div>
					<el-button data-check-field="pda.accounts" @click="editor.config.pda.accounts.push(emptyAccount())">{{ label('addAccount') }}</el-button>
				</template>
				<el-divider content-position="left">{{ label('connections') }}</el-divider>
				<el-form-item data-check-field="database" :label="label('databaseMapping')"><el-switch :model-value="!!editor.config.database" @update:model-value="toggleDatabase" /></el-form-item>
				<div v-if="editor.config.database" class="editor-grid">
					<el-form-item :label="label('databaseConnector')"><el-select v-model="editor.config.database.connectorId" clearable filterable>
						<el-option v-for="item in databaseConnectors" :key="item.id" :value="item.id" :label="item.endpoint" />
					</el-select></el-form-item>
					<el-form-item :label="label('databaseProject')"><el-input v-model="editor.config.database.project" /></el-form-item>
					<el-form-item :label="label('databaseEnvironment')"><el-select v-model="editor.config.database.environment">
						<el-option :label="label('databaseTest')" value="测试" /><el-option :label="label('databaseProduction')" value="正式" />
					</el-select></el-form-item>
					<el-form-item :label="label('databaseType')"><el-input v-model="editor.config.database.databaseType" /></el-form-item>
					<el-form-item :label="label('databaseAliases')">
						<el-button @click="(editor.config.database.aliasTargets ??= []).push({ alias: '', project: '' })">{{ label('addDatabaseAlias') }}</el-button>
					</el-form-item>
				</div>
				<div v-for="(target, index) in editor.config.database?.aliasTargets" :key="index" class="editor-grid">
					<el-form-item :label="label('databaseAliases')"><el-input v-model="target.alias" placeholder="WebClient/hangfire" /></el-form-item>
					<el-form-item :label="label('databaseProject')"><el-input v-model="target.project" /></el-form-item>
					<el-form-item :label="label('databaseConnector')"><el-select v-model="target.connectorId" clearable filterable>
						<el-option v-for="item in databaseConnectors" :key="item.id" :value="item.id" :label="item.endpoint" />
					</el-select></el-form-item>
					<el-button @click="editor.config.database?.aliasTargets?.splice(index, 1)">{{ label('removeDatabaseAlias') }}</el-button>
				</div>
				<el-form-item data-check-field="tfsConnectorId" :label="label('tfsConnector')"><el-select v-model="editor.config.tfsConnectorId" clearable filterable>
					<el-option v-for="item in tfsConnectors" :key="item.id" :value="item.id" :label="item.endpoint" />
				</el-select></el-form-item>
			</el-form>
		</el-card>
		<ConnectorDialog v-model="connectorsOpen" :items="connectors" @saved="updateConnector" />
	</section>
</template>

<script setup lang="ts" name="testEnvironment">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRoute, useRouter } from 'vue-router';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ElMessage, ElMessageBox } from 'element-plus';
import { open, save } from '@tauri-apps/plugin-dialog';
import { db } from '@/database/sqlite';
import { useAppconfigDb } from '@/database/appconfig';
import { useProjectDb } from '@/database/project';
import { testEnvironmentDb } from '@/database/testEnvironment';
import { cmdInvoke } from '@/utils/command';
import { h } from 'vue';
import type { McpEndpoint, ProfileTemplate } from '@/types/testEnvironment';
import { displayEnvironment } from '@/utils/other';
import type {
	Account, Component, ConnectorItem, Environment, HostChoice, ProfileConfig, ProfileDetail, ProfileDraft, ProfileFilter,
	ProfileItem, ScannedHost, ScanResult, SecretChange,
	CheckSummary, RecoveryDetail, ResourceDecision, ResourceRecoveryDetail, RunLog, RunSummary, StartRequest, WorkspaceHold,
} from '@/types/testEnvironment';
import BackendFields from './BackendFields.vue';
import ConnectorDialog from './ConnectorDialog.vue';
import HostFields from './HostFields.vue';

type EditorConfig = ProfileConfig & {
	csharp: NonNullable<ProfileConfig['csharp']>;
	web: NonNullable<ProfileConfig['web']> & { account: Account };
	api: HostChoice;
	pda: NonNullable<ProfileConfig['pda']>;
};
type Editor = Omit<ProfileDraft, 'projectId' | 'config'> & { projectId?: number; config: EditorConfig };

const { t } = useI18n();
const label = (key: string) => t(`message.testEnvironment.${key}`);
const environments: Environment[] = [1, 2, 3, 4];
const components: Component[] = ['WebClient', 'WebApiHost', 'PDA'];
const filter = ref<ProfileFilter>({});
const profiles = ref<ProfileItem[]>([]);
const projects = ref<RowProjectType[]>([]);
const connectors = ref<ConnectorItem[]>([]);
const connectorsOpen = ref(false);
const editor = ref<Editor>();
const busy = ref(false);
const loadingProfiles = ref(false);
const loadError = ref('');
const webPassword = ref('');
const pdaPasswords = ref<string[]>([]);
const csharpScan = ref<ScanResult>();
const pdaScan = ref<ScanResult>();
const scanningCsharp = ref(false);
const scanningPda = ref(false);
const pdaScriptSelected = ref(false);
const publishCandidates = ref<{ label: string; path: string }[]>([]);
const runsOpen = ref(false);
const runBusy = ref(false);
const runError = ref('');
const runProfileFilter = ref<string>();
const browsers = ref<Awaited<ReturnType<typeof testEnvironmentDb.browsers>>>([]);
async function loadBrowsers(open: boolean) {
	if (!open) return;
	try { browsers.value = await testEnvironmentDb.browsers(); }
	catch (error) { browsers.value = []; ElMessage.error(runErrorText(error)); }
}
let detailGeneration = 0;
const runForm = ref<Omit<StartRequest, 'requestId'>>();
const runCheck = ref<CheckSummary>();
const runPdaAliases = ref<string[]>([]);
const runs = ref<RunSummary[]>([]);
const selectedRun = ref<RunSummary>();
const recoveries = ref<RecoveryDetail[]>([]);
const resourceRecoveries = ref<ResourceRecoveryDetail[]>([]);
const runLogs = ref<RunLog[]>([]);
const hasMoreLogs = ref(false);
const pendingKey = 'smom.testEnvironment.pendingStart';
const pendingStart = ref<StartRequest>();
const holdsOpen = ref(false);
const holds = ref<WorkspaceHold[]>([]);
const holdsError = ref('');
let nextCursor = 0;
let loadingRunDetails = false;
let runsRefresh: number | undefined;
try {
	const stored = sessionStorage.getItem(pendingKey);
	if (stored) pendingStart.value = JSON.parse(stored);
} catch { /* A storage-disabled WebView can still retry while the page is open. */ }
let listRequest = 0;
let editorRequest = 0;
let csharpRequest = 0;
let pdaRequest = 0;

const hasCsharp = computed(() => !!editor.value?.config.components.some((component) => component !== 'PDA'));
const webHosts = computed(() => matchingHosts('WebClient'));
const apiHosts = computed(() => matchingHosts('WebApiHost'));
const platformMappings = computed(() => csharpScan.value?.hosts.flatMap((host) => host.platformMappings) ?? []);
const buildOptions = computed(() => uniqueOptions(['Debug', 'Release', ...platformMappings.value.map((item) => item.solutionConfig)], editor.value?.config.csharp.buildConfig));
const platformOptions = computed(() => uniqueOptions(platformMappings.value.filter((item) => item.solutionConfig === editor.value?.config.csharp.buildConfig)
	.map((item) => item.solutionPlatform), editor.value?.config.csharp.platform));
const solutionOptions = computed(() => uniqueOptions(csharpScan.value?.solutions ?? [], editor.value?.config.csharp.solution));
const pdaScripts = computed(() => uniqueOptions(pdaScan.value?.scripts ?? [], editor.value?.config.pda.script));
const databaseConnectors = computed(() => connectors.value.filter((item) => item.kind === 'database-mcp'));
const tfsConnectors = computed(() => connectors.value.filter((item) => item.kind === 'tfs-mcp'));

watch(() => [editor.value?.projectId, editor.value?.environment], () => { publishCandidates.value = []; });

function running(run: RunSummary) {
	return !['Stopped', 'Failed', 'NeedsAttention'].includes(run.status);
}

const runErrorText = (error: unknown) => error instanceof Error ? error.message : String(error);

watch(() => [runForm.value?.profileId, runForm.value?.components.join(), runForm.value?.webClientMode, runForm.value?.webAccountAlias, runForm.value?.pdaAccountAlias], () => {
	runCheck.value = undefined;
});

function runSelection(form: Omit<StartRequest, 'requestId'>) {
	const web = form.components.includes('WebClient');
	return {
		profileId: form.profileId,
		components: components.filter((component) => form.components.includes(component)),
		webClientMode: web ? form.webClientMode || undefined : undefined,
		webAccountAlias: web ? form.webAccountAlias?.trim() || undefined : undefined,
		pdaAccountAlias: form.components.includes('PDA') ? form.pdaAccountAlias?.trim() || undefined : undefined,
	};
}

async function checkRun() {
	const form = runForm.value;
	if (!form) return;
	runBusy.value = true;
	runError.value = '';
	try {
		const selection = runSelection(form);
		const checked = await testEnvironmentDb.check(selection);
		if (runForm.value && JSON.stringify(selection) === JSON.stringify(runSelection(runForm.value))) runCheck.value = checked;
	} catch (error) { runError.value = runErrorText(error); }
	finally { runBusy.value = false; }
}

async function locateCheck(profileId: string, field: string) {
	runsOpen.value = false;
	if (!(await openProfile(profileId))) return;
	await nextTick();
	const element = document.querySelector(`[data-check-field="${CSS.escape(field)}"]`);
	element?.scrollIntoView({ block: 'center' });
	element?.querySelector<HTMLElement>('input, button, [tabindex]')?.focus({ preventScroll: true });
}

function formatVsFields(fields: NonNullable<ResourceRecoveryDetail['currentFields']>) {
	return [fields.configuration, fields.platform, fields.startupProjects.join(', '), `SuppressUI=${fields.suppressUi}`].filter(Boolean).join(' · ');
}

async function confirmResource(item: ResourceRecoveryDetail, decision: ResourceDecision) {
	const runId = selectedRun.value?.runId;
	if (!runId) return;
	try { await ElMessageBox.confirm(item.component, label(decision), { type: 'warning' }); }
	catch { return; }
	await runAction(() => testEnvironmentDb.retryRecovery(runId, {
		resourceId: item.resourceId, dispatchId: item.dispatchId, evidenceTag: item.evidenceTag, decision,
	}));
}

async function updateRuns() {
	const filter = runProfileFilter.value;
	try {
		const rows = await testEnvironmentDb.runs(filter);
		if (filter === runProfileFilter.value) runs.value = rows;
	} catch (error) { runError.value = runErrorText(error); }
	await loadRunDetails();
}

async function loadRunDetails() {
	const id = selectedRun.value?.runId;
	if (!id || loadingRunDetails) return;
	const generation = detailGeneration;
	loadingRunDetails = true;
	try {
		const [state, page] = await Promise.all([testEnvironmentDb.status(id), testEnvironmentDb.logs(id, nextCursor)]);
		if (generation !== detailGeneration || id !== selectedRun.value?.runId) return;
		selectedRun.value = state;
		runLogs.value.push(...page.items);
		nextCursor = page.nextCursor;
		hasMoreLogs.value = page.items.length === 100;
		const [recovery, resourceRecovery] = state.status === 'NeedsAttention'
			? await Promise.all([testEnvironmentDb.recovery(id), testEnvironmentDb.resourceRecovery(id)]) : [[], []];
		if (generation === detailGeneration && id === selectedRun.value?.runId) {
			recoveries.value = recovery;
			resourceRecoveries.value = resourceRecovery;
		}
	} catch (error) { runError.value = runErrorText(error); }
	finally { loadingRunDetails = false; }
}

async function selectRun(run?: RunSummary) {
	detailGeneration++;
	if (run?.runId !== selectedRun.value?.runId) {
		runLogs.value = [];
		recoveries.value = [];
		resourceRecoveries.value = [];
		hasMoreLogs.value = false;
		nextCursor = 0;
	}
	selectedRun.value = run;
	await loadRunDetails();
}

async function openHistory(profileId?: string) {
	runForm.value = undefined;
	runProfileFilter.value = profileId;
	runError.value = '';
	await selectRun();
	runsOpen.value = true;
	await updateRuns();
}

async function prepareStart(profileId: string) {
	runBusy.value = true;
	try {
		const { config } = await testEnvironmentDb.get(profileId);
		await openHistory(profileId);
		runPdaAliases.value = config.pda?.accounts.map((account) => account.alias.trim()).filter(Boolean) ?? [];
		runForm.value = {
			profileId, components: [...config.components], webClientMode: config.web?.mode,
			webAccountAlias: config.web?.autoLogin ? config.web.account?.alias : undefined,
			pdaAccountAlias: runPdaAliases.value.length === 1 ? runPdaAliases.value[0] : undefined,
		};
	} catch (error) { ElMessage.error(runErrorText(error)); }
	finally { runBusy.value = false; }
}

async function submitRun(retry: boolean) {
	const form = runForm.value;
	if (!retry && !form) return;
	const request = retry ? pendingStart.value : {
		...runSelection(form!), requestId: crypto.randomUUID(),
	};
	if (!request) return;
	pendingStart.value = request;
	try { sessionStorage.setItem(pendingKey, JSON.stringify(request)); } catch { /* Keep the in-memory request. */ }
	await runAction(async () => {
		const accepted = await testEnvironmentDb.start(request);
		pendingStart.value = undefined;
		try { sessionStorage.removeItem(pendingKey); } catch { /* The request remains idempotent. */ }
		runProfileFilter.value = request.profileId;
		runForm.value = undefined;
		return accepted;
	});
}

async function runAction(action: () => Promise<RunSummary>) {
	runBusy.value = true;
	runError.value = '';
	try {
		await selectRun(await action());
		await updateRuns();
		await refreshProfiles();
	} catch (error) { runError.value = runErrorText(error); }
	finally { runBusy.value = false; }
}

async function keepCurrent(item: RecoveryDetail) {
	try { await ElMessageBox.confirm(item.displayPath, label('keepCurrent'), { type: 'warning' }); }
	catch { return; }
	await runAction(() => testEnvironmentDb.keepCurrent({
		mutationId: item.mutationId, decisionRev: item.decisionRev, currentExists: item.currentExists,
		currentIdentity: item.currentIdentity, currentHash: item.currentHash,
	}));
}

async function saveOriginal(item: RecoveryDetail) {
	try {
		const destination = await save({ title: label('saveOriginal') });
		if (destination) await testEnvironmentDb.saveRecoveryCopy(item.mutationId, destination);
	} catch (error) { runError.value = runErrorText(error); }
}

async function loadHolds() {
	holdsError.value = '';
	try { holds.value = await testEnvironmentDb.workspaceHolds(); }
	catch (error) { holdsError.value = runErrorText(error); }
}

function openHolds() {
	holdsOpen.value = true;
	void loadHolds();
}

async function recheckHold(hold: WorkspaceHold) {
    try {
        await testEnvironmentDb.recheckWorkspace(hold.operationId, hold.appInstance);
        await loadHolds();
    } catch (error) { holdsError.value = runErrorText(error); }
}

async function confirmHold(hold: WorkspaceHold) {
	let resolution: string;
	try {
		const result = await ElMessageBox.prompt(label('confirmHoldEvidence'), label('confirmHold'), {
			inputValidator: (value) => !!value?.trim(), type: 'warning',
		});
		resolution = result.value.trim();
	} catch { return; }
	try {
		await testEnvironmentDb.confirmWorkspace(hold.operationId, hold.appInstance, resolution);
		await loadHolds();
	} catch (error) { holdsError.value = runErrorText(error); }
}

watch(runsOpen, (open) => {
	if (runsRefresh !== undefined) window.clearInterval(runsRefresh);
	runsRefresh = open ? window.setInterval(() => {
		if (!runBusy.value && selectedRun.value && running(selectedRun.value)) void updateRuns();
	}, 1500) : undefined;
});
onUnmounted(() => window.clearInterval(runsRefresh));

function uniqueOptions(values: string[], current?: string) {
	return Array.from(new Set(current ? [...values, current] : values));
}

function matchingHosts(component: 'WebClient' | 'WebApiHost') {
	const hosts = csharpScan.value?.hosts ?? [];
	const name = `${component.toLowerCase()}.csproj`;
	const matching = hosts.filter((host) => {
		const file = host.projectFile.split('/').pop()?.toLowerCase();
		return file === name || file?.endsWith(`.${name}`);
	});
	return matching.length ? matching : hosts;
}

function showError(error: unknown) {
	ElMessage.error(error instanceof Error ? error.message : label('operationFailed'));
}

function projectName(id: number) {
	return projects.value.find((project) => project.id === id)?.name || `${label('missingProject')} #${id}`;
}

function emptyAccount(): Account {
	return { alias: '', username: '', expectedOrg: '' };
}

function emptyHost(): HostChoice {
	return { projectFile: '', launchProfile: '' };
}

function toEditorConfig(config: ProfileConfig): EditorConfig {
	return {
		...config,
		csharp: config.csharp ?? { root: '', solution: '', buildConfig: 'Debug' },
		web: {
			...emptyHost(), mode: 'Local', autoLogin: false, ...config.web,
			account: config.web?.account ?? emptyAccount(),
		},
		api: config.api ?? emptyHost(),
		pda: config.pda ?? { root: '', script: 'dev', loginFile: 'src/assets/js/devLogin.js', homeRoute: '/#/home/homepage', accounts: [] },
	};
}

function clearSecrets() {
	webPassword.value = '';
	pdaPasswords.value = [];
}

const imported = ref<ProfileTemplate>();

async function transferTemplate(profileId?: string) {
	if (busy.value) return;
	const generation = editorRequest;
	busy.value = true;
	const filters = [{ name: 'JSON', extensions: ['json'] }];
	try {
		const path = profileId ? undefined : await open({ multiple: false, filters });
		if (!profileId && !path) return;
		while (generation === editorRequest) {
			const preview = profileId ? await testEnvironmentDb.previewProfile(profileId) : await testEnvironmentDb.previewFile(path!);
			if (generation !== editorRequest) return;
			const { template } = preview;
			await ElMessageBox.confirm(h('div', [
				h('p', label('reviewTemplate')),
				h('pre', { style: 'max-height:50vh;overflow:auto;white-space:pre-wrap;overflow-wrap:anywhere' }, JSON.stringify(template, null, 2)),
			]), label(profileId ? 'exportTemplate' : 'importTemplate'));
			if (generation !== editorRequest) return;
			if (!profileId) {
				const { components, csharp, web, pda, name, environment } = template;
				const config = toEditorConfig({ components: [...components] });
				if (csharp) Object.assign(config.csharp, { buildConfig: csharp.buildConfig, platform: csharp.platform });
				if (web) {
					config.web.mode = web.mode;
					config.web.autoLogin = web.autoLogin;
					if (web.account) config.web.account = { ...web.account, username: '' };
					if (web.backendSource) config.web.backend = { source: web.backendSource };
				}
				if (pda) config.pda = {
					root: '', script: '', loginFile: pda.loginFile, homeRoute: pda.homeRoute,
					backend: { source: pda.backendSource }, accounts: pda.accounts.map(a => ({ ...a, username: '' })),
				};
				clearEditor();
				imported.value = template;
				editor.value = { name, environment, config };
				return;
			}
			const target = await save({ filters });
			if (!target || generation !== editorRequest || !('revision' in preview) || typeof preview.revision !== 'number') return;
			try {
				await testEnvironmentDb.exportTemplate(profileId, preview.revision, target);
				ElMessage.success(label('saved'));
				return;
			} catch (error) {
				if (!(error instanceof Error && error.message.startsWith('RevisionConflict'))) throw error;
				ElMessage.warning(label('changedTemplate'));
			}
		}
	} catch (error) {
		if (error !== 'cancel' && error !== 'close') showError(error);
	} finally {
		busy.value = false;
	}
}

function clearEditor() {
	imported.value = undefined;
	editorRequest++;
	csharpRequest++;
	pdaRequest++;
	editor.value = undefined;
	csharpScan.value = undefined;
	pdaScan.value = undefined;
	scanningCsharp.value = false;
	scanningPda.value = false;
	pdaScriptSelected.value = false;
	clearSecrets();
}

function showProfile(profile: ProfileDetail) {
	imported.value = undefined;
	editor.value = {
		profileId: profile.profileId, expectedRevision: profile.revision, projectId: profile.projectId,
		environment: profile.environment, name: profile.name, config: toEditorConfig(profile.config),
	};
	pdaScriptSelected.value = !!profile.config.pda?.script;
}

function newProfile() {
	clearEditor();
	editor.value = { projectId: filter.value.projectId || undefined, environment: filter.value.environment || 1, name: '', config: toEditorConfig({ components: [] }) };
}

async function openProfile(profileId: string, isCurrent = () => true) {
	clearEditor();
	const request = editorRequest;
	try {
		const profile = await testEnvironmentDb.get(profileId);
		if (request !== editorRequest || !isCurrent()) return false;
		showProfile(profile);
		return true;
	} catch (error) {
		if (request === editorRequest && isCurrent()) showError(error);
		return false;
	}
}

async function refreshProfiles() {
	const request = ++listRequest;
	loadingProfiles.value = true;
	loadError.value = '';
	try {
		const rows = await testEnvironmentDb.list({ projectId: filter.value.projectId || undefined, environment: filter.value.environment || undefined });
		if (request === listRequest) profiles.value = rows;
		return request === listRequest;
	} catch (error) {
		if (request === listRequest) loadError.value = error instanceof Error ? error.message : label('operationFailed');
		return false;
	} finally {
		if (request === listRequest) loadingProfiles.value = false;
	}
}

function copyProfile() {
	if (!editor.value) return;
	const copy = JSON.parse(JSON.stringify(editor.value.config)) as EditorConfig;
	delete copy.web.account.credentialRef;
	delete copy.web.backend?.identityEvidence;
	delete copy.pda.backend?.identityEvidence;
	copy.pda.accounts.forEach((account) => { delete account.credentialRef; });
	delete copy.database;
	const source = editor.value;
	clearEditor();
	editor.value = { projectId: source.projectId, environment: source.environment, name: `${source.name} ${label('copySuffix')}`, config: copy };
	pdaScriptSelected.value = !!copy.pda.script;
}

function removeAccount(index: number) {
	editor.value?.config.pda.accounts.splice(index, 1);
	pdaPasswords.value.splice(index, 1);
}

async function saveProfile() {
	const current = editor.value;
	if (!current || busy.value) return;
	busy.value = true;
	const request = editorRequest;
	try {
		if (!current.projectId || !current.name.trim()) throw new Error(label('profileRequired'));
		const { components: enabled, csharp, web, api, pda, database, tfsConnectorId } = current.config;
		const config: ProfileConfig = { components: enabled, database, tfsConnectorId: tfsConnectorId || undefined };
		const secrets: SecretChange[] = [];
		if (hasCsharp.value) config.csharp = { ...csharp, platform: csharp.platform || undefined };
		if (enabled.includes('WebApiHost')) config.api = api;
		if (enabled.includes('WebClient')) {
			config.web = { ...web, account: web.autoLogin ? web.account : undefined };
			if (web.autoLogin && webPassword.value) secrets.push({ scope: 'web', alias: web.account.alias, password: webPassword.value });
		}
		if (enabled.includes('PDA')) {
			config.pda = { ...pda, script: pda.script || '' };
			pda.accounts.forEach((account, index) => {
				if (pdaPasswords.value[index]) secrets.push({ scope: 'pda', alias: account.alias, password: pdaPasswords.value[index] });
			});
		}
		const draft: ProfileDraft = { ...current, projectId: current.projectId, name: current.name.trim(), config };
		const result = await testEnvironmentDb.save({ draft, secrets });
		if (request === editorRequest) showProfile(result);
		await refreshProfiles();
		ElMessage.success(label('saved'));
	} catch (error) {
		showError(error);
	} finally {
		if (request === editorRequest) clearSecrets();
		busy.value = false;
	}
}

async function archiveProfile() {
	const current = editor.value;
	if (!current?.profileId || !current.expectedRevision || busy.value) return;
	try {
		await ElMessageBox.confirm(label('confirmArchive'), label('archive'), { type: 'warning' });
	} catch {
		return;
	}
	if (current !== editor.value) return;
	busy.value = true;
	try {
		await testEnvironmentDb.archive(current.profileId, current.expectedRevision);
		if (current === editor.value) clearEditor();
		await refreshProfiles();
		ElMessage.success(label('archived'));
	} catch (error) {
		showError(error);
	} finally {
		busy.value = false;
	}
}

async function chooseDirectory(scope: 'csharp' | 'pda') {
	const current = editor.value;
	if (!current) return;
	try {
		const dir = await open({ multiple: false, directory: true });
		if (!dir || current !== editor.value) return;
		current.config[scope].root = dir;
		if (scope === 'csharp') resetCsharp();
		else resetPda();
	} catch {
		ElMessage.error(label('operationFailed'));
	}
}

function resetHostChoices() {
	if (!editor.value) return;
	Object.assign(editor.value.config.web, emptyHost());
	editor.value.config.api = emptyHost();
}

function resetCsharp() {
	csharpRequest++;
	scanningCsharp.value = false;
	csharpScan.value = undefined;
	if (editor.value) editor.value.config.csharp.solution = '';
	resetHostChoices();
}

function resetPda() {
	if (imported.value && editor.value) editor.value.config.pda.script = '';
	pdaRequest++;
	scanningPda.value = false;
	pdaScan.value = undefined;
	pdaScriptSelected.value = false;
}

function changeSolution() {
	resetHostChoices();
	void scanCsharp();
}

function rescanCsharpSelection() {
	if (editor.value?.config.csharp.solution && csharpScan.value) void scanCsharp();
}

function applyHostCandidate(choice: HostChoice, hosts: ScannedHost[]) {
	if (!choice.projectFile && hosts.length === 1) choice.projectFile = hosts[0].projectFile;
	const launches = hosts.find((host) => host.projectFile === choice.projectFile)?.launch ?? [];
	if (!choice.launchProfile && launches.length === 1) choice.launchProfile = launches[0].name;
}

function matchPath(a: string, b: string) {
	return a.replaceAll('\\', '/').toLowerCase() === b.replaceAll('\\', '/').toLowerCase();
}

function matchTemplateHost(choice: HostChoice, hosts: ScannedHost[], target?: ProfileTemplate['api']) {
	if (!target || choice.projectFile) return;
	const matches = hosts.filter(host => matchPath(host.projectFile, target.projectFile));
	if (matches.length === 1) {
		choice.projectFile = matches[0].projectFile;
		if (matches[0].launch.filter(item => item.name === target.launchProfile).length === 1) {
			choice.launchProfile = target.launchProfile;
			return;
		}
	}
	ElMessage.warning(label('unmatchedTemplate'));
}

async function scanCsharp(probePowerShell = false) {
	const current = editor.value;
	if (!current?.config.csharp.root) return;
	const { root, solution, buildConfig, platform } = current.config.csharp;
	const request = ++csharpRequest;
	scanningCsharp.value = true;
	try {
		const result = await testEnvironmentDb.scan({ csharpRoot: root, solution: solution || undefined, buildConfig, platform: platform || undefined, probePowerShell });
		if (request !== csharpRequest || current !== editor.value || current.config.csharp.root !== root) return;
		csharpScan.value = result;
		const template = imported.value;
		if (template?.csharp) {
			if (!solution) {
				const matches = result.solutions.filter(s => matchPath(s, template.csharp!.solution));
				if (matches.length !== 1) {
					ElMessage.warning(label('unmatchedTemplate'));
					return;
				}
				current.config.csharp.solution = matches[0];
				if (result.solutions.length > 1) return await scanCsharp(probePowerShell);
			}
			matchTemplateHost(current.config.web, webHosts.value, template.web);
			matchTemplateHost(current.config.api, apiHosts.value, template.api);
			return;
		}
		if (!solution && result.solutions.length === 1) current.config.csharp.solution = result.solutions[0];
		if (current.config.components.includes('WebClient')) applyHostCandidate(current.config.web, webHosts.value);
		if (current.config.components.includes('WebApiHost')) applyHostCandidate(current.config.api, apiHosts.value);
	} catch (error) {
		if (request === csharpRequest) showError(error);
	} finally {
		if (request === csharpRequest) scanningCsharp.value = false;
	}
}

async function scanPda() {
	const current = editor.value;
	const root = current?.config.pda.root;
	if (!root) return;
	const request = ++pdaRequest;
	scanningPda.value = true;
	try {
		const result = await testEnvironmentDb.scan({ pdaRoot: root });
		if (request !== pdaRequest || current !== editor.value || current.config.pda.root !== root) return;
		pdaScan.value = result;
		if (imported.value?.pda) {
			const wanted = current.config.pda.script || imported.value.pda.script;
			pdaScriptSelected.value = result.scripts.filter(s => s === wanted).length === 1;
			current.config.pda.script = pdaScriptSelected.value ? wanted : '';
			if (!pdaScriptSelected.value) ElMessage.warning(label('unmatchedTemplate'));
			return;
		}
		if (result.scripts.length === 1) {
			current.config.pda.script = result.scripts[0];
			pdaScriptSelected.value = true;
		} else if (result.scripts.length > 1 && (!pdaScriptSelected.value || !result.scripts.includes(current.config.pda.script))) {
			current.config.pda.script = '';
			pdaScriptSelected.value = false;
		}
	} catch (error) {
		if (request === pdaRequest) showError(error);
	} finally {
		if (request === pdaRequest) scanningPda.value = false;
	}
}

async function loadPublishCandidates() {
	const current = editor.value;
	if (!current?.projectId) return;
	const { projectId, environment } = current;
	try {
		const result = await useAppconfigDb().getAppconfigList({ projectId, environment, maxResultCount: Number.MAX_SAFE_INTEGER, skipCount: 0, sorting: null });
		if (current !== editor.value || projectId !== current.projectId || environment !== current.environment) return;
		if (result.code !== 0) throw new Error(label('operationFailed'));
		publishCandidates.value = result.data.data.flatMap((item) => [
			{ label: `WebClient #${item.id}`, path: item.configItems?.webClient?.clientPath },
			{ label: `WebApiHost #${item.id}`, path: item.configItems?.webApiHost?.clientPath },
		].flatMap(({ label, path }) => path ? [{ label, path }] : []));
		if (!publishCandidates.value.length) ElMessage.info(label('noPublishCandidates'));
	} catch (error) {
		showError(error);
	}
}

function toggleDatabase(enabled: boolean | string | number) {
	if (!editor.value) return;
	editor.value.config.database = enabled ? { connectorId: '', project: '', environment: '测试', databaseType: '' } : undefined;
}

function updateConnector(item: ConnectorItem) {
	connectors.value = [...connectors.value.filter((existing) => existing.id !== item.id), item];
	ElMessage.success(label('saved'));
}

async function initializePage() {
	try {
		await db();
		const result = await useProjectDb().getProjectList({ maxResultCount: Number.MAX_SAFE_INTEGER, skipCount: 0, code: null, name: null, sorting: null });
		if (result.code !== 0) throw new Error(label('operationFailed'));
		projects.value = result.data.data.filter((item) => item.id !== null);
	} catch {
		ElMessage.error(label('projectsUnavailable'));
	}
	await refreshProfiles();
	if (loadError.value) return;
	try {
		connectors.value = await testEnvironmentDb.listConnectors();
	} catch (error) {
		showError(error);
	}
}

const route = useRoute();
const router = useRouter();
watch(() => route.query.shutdownView, async view => {
    if (route.path !== '/testEnvironment' || !view) return;
    if (view === 'holds') openHolds();
    if (view === 'runs') await openHistory();
    const { shutdownView, ...query } = route.query;
    await router.replace({ query });
}, { immediate: true });
const testEndpoint = ref<McpEndpoint>();
const testMcpSaving = ref(false);
let testEndpointRead = 0;
let unlistenTestMcp: UnlistenFn | undefined;
let disposed = false;

async function loadTestMcp() {
	const request = ++testEndpointRead;
	try {
		const endpoints = await testEnvironmentDb.getEndpoints();
		if (request === testEndpointRead && !disposed) testEndpoint.value = endpoints.test;
	} catch (error) {
		if (testMcpSaving.value) showError(error);
	}
}

async function setTestMcp(value: string | number | boolean) {
	if (typeof value !== 'boolean' || testMcpSaving.value) return;
	testMcpSaving.value = true;
	try { await testEnvironmentDb.setMcpEnabled(value); } catch (error) { showError(error); }
	finally {
		await loadTestMcp();
		testMcpSaving.value = false;
	}
}

onMounted(async () => {
	try {
		const unlisten = await listen('test-env-mcp-status', () => void loadTestMcp());
		if (disposed) unlisten();
		else unlistenTestMcp = unlisten;
	} catch { /* Tauri events are unavailable in the browser preview. */ }
	if (!disposed) void loadTestMcp();
});

onUnmounted(() => {
	disposed = true;
	unlistenTestMcp?.();
});

const pageReady = initializePage();
watch(() => [route.query.openRequest, route.query.profileId], async ([requestId, profileId], _, onCleanup) => {
	if (route.path !== '/testEnvironment' || typeof requestId !== 'string') return;
	let acknowledged = false;
	const isCurrent = () => route.path === '/testEnvironment' && route.query.openRequest === requestId && route.query.profileId === profileId;
	const acknowledge = (success: boolean) => {
		if (acknowledged) return;
		acknowledged = true;
		void cmdInvoke('mcp_action_result', { requestId, success, message: success ? '' : label('operationFailed'), code: null });
	};
	onCleanup(() => acknowledge(false));
	await pageReady;
	if (!isCurrent()) return acknowledge(false);
	let opened: boolean;
	if (typeof profileId === 'string') {
		opened = await openProfile(profileId, isCurrent);
	} else {
		clearEditor();
		opened = await refreshProfiles();
	}
	await nextTick();
	acknowledge(opened && isCurrent());
}, { immediate: true });
</script>

<style scoped>
.test-environment { width: 100%; gap: 12px; overflow: auto; }
.test-environment > :deep(.el-table), .test-environment > :deep(.el-alert) { flex: none; }
.test-environment-toolbar { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
.test-environment-toolbar h2 { margin: 0; margin-right: auto; }
.test-endpoint-error { color: var(--el-color-danger); }
.test-environment-toolbar :deep(.el-select) { width: 220px; }
.test-environment-actions { margin-left: auto; display: flex; flex-wrap: wrap; gap: 8px; }
.test-environment-actions :deep(.el-button + .el-button) { margin-left: 0; }
.test-environment-editor { flex: none; }
.editor-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 0 12px; }
.scan-fields { margin-top: 12px; }
.account-fields { align-items: center; }
.publish-candidates { padding-left: 22px; overflow-wrap: anywhere; }
.test-environment-editor :deep(.el-alert) { margin-bottom: 8px; }
.run-start-form, .run-details { margin-top: 12px; }
.run-details .el-alert { margin: 8px 0; }
.run-log, .recovery-list { padding-left: 22px; overflow-wrap: anywhere; }
.run-log { max-height: 220px; overflow-y: auto; }
.recovery-list li { margin-bottom: 12px; }
.recovery-list span { display: block; margin: 4px 0; }
</style>
