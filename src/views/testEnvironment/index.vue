<template>
	<section class="test-environment layout-padding">
		<div class="test-environment-toolbar main-toolbar">
			<h2>{{ label('title') }}</h2>
			<el-switch :model-value="testEndpoint?.enabled ?? false" :disabled="!testEndpoint" :loading="testMcpSaving"
				:active-text="$t('message.settings.mcpTestEnabled')" :aria-label="$t('message.settings.mcpTestEnabled')"
				@change="setTestMcp" />
			<span v-if="testEndpoint?.message" class="test-endpoint-error">{{ testEndpoint.message }}</span>
			<el-dropdown trigger="click" class="toolbar-menu">
				<el-button>{{ label('moreActions') }} ▾</el-button>
				<template #dropdown>
					<el-dropdown-menu>
						<el-dropdown-item @click="router.push({ path: '/settings', query: { mcp: 'connection' } })">{{ $t('message.settings.mcpConfigBtn') }}</el-dropdown-item>
						<el-dropdown-item @click="connectorsOpen = true">{{ label('connectors') }}</el-dropdown-item>
						<el-dropdown-item @click="openHistory()">{{ label('runs') }}</el-dropdown-item>
					</el-dropdown-menu>
				</template>
			</el-dropdown>
			<el-button @click="router.push({ path: '/settings', query: { mcp: 'connection' } })">{{ $t('message.settings.mcpConfigBtn') }}</el-button>
			<el-button @click="connectorsOpen = true">{{ label('connectors') }}</el-button>
			<el-button @click="openHistory()">{{ label('runs') }}</el-button>
		</div>
		<el-alert v-if="loadError" :title="loadError" type="error" :closable="false" />
		<el-alert v-if="runError" :title="runError" type="error" :closable="false" />
		<div v-if="pendingStart" class="test-environment-toolbar">
			{{ projectName(profiles.find(p => p.profileId === pendingStart?.profileId)?.projectId ?? 0) }} · {{ pendingStart.profileId }} · {{ pendingStart.requestId }}
			<el-button :loading="runBusy" @click="submitRun(true)">{{ label('retryStart') }}</el-button>
			<el-button v-if="requestConflict" :disabled="runBusy" @click="resolveConflict">{{ label('releaseRequest') }}</el-button>
		</div>
		<div v-for="run in activeRuns" :key="run.runId" class="test-environment-toolbar">
			<el-button @click="inspectRun(run)">{{ label('statuses.' + run.status) }} · {{ run.runId }}</el-button>
			{{ stageLabel(run.stage) }}
			<el-button v-if="run.status === 'NeedsAttention'" link @click="openHolds">{{ label('workspaceHolds') }}</el-button>
			<span v-if="retryCheck(run)" class="retry-reason">{{ retryCheck(run)?.message }}</span>
			<el-button v-if="canContinueWeb(run)" :disabled="runBusy" type="primary" @click="retryLogin(run, true)">{{ label('continueWeb') }}</el-button>
					<el-button v-if="retryCheck(run)" :disabled="runBusy" @click="retryLogin(run)">{{ label(canContinueWeb(run) ? 'restartWebLogin' : 'retryLogin') }}</el-button>
		</div>
		<div class="project-layout">
			<aside v-loading="loadingProfiles">
				<el-input v-model="search" clearable :placeholder="label('project')" :aria-label="label('project')" />
				<button v-for="project in visibleProjects" :key="project.id!" class="project-row" :aria-pressed="project.id === filter.projectId"
					:disabled="busy || !!loadError" @click="selectProject(project.id!)">
					<span>{{ project.name || project.id }} #{{ project.id }}</span>
					<small>{{ label(projectStatus(project.id!)) }}</small>
				</button>
				<details v-if="orphans.length">
					<summary>{{ label('missingProject') }}</summary>
					<button class="project-row" v-for="row in orphans" :key="row.profileId" :disabled="busy || !filter.projectId"
						@click="rebind(row)">{{ row.name }} #{{ row.projectId }} → {{ filter.projectId }} · {{ label(rows.length ? 'reviewTemplate' : 'rebind') }}</button>
				</details>
			</aside>
			<main>
				<div v-if="editor && !draftPreview" class="test-environment-toolbar">
					<template v-if="choosingAiRoots">
						<el-button @click="chooseDirectory('csharp')">{{ label('csharpRoot') }} · {{ editor.config.csharp.root || label('chooseDirectory') }}</el-button>
						<el-button @click="chooseDirectory('pda')">{{ label('pdaRoot') }} · {{ editor.config.pda.root || label('chooseDirectory') }}</el-button>
					</template>
					<el-button :disabled="busy" @click="copyIdentification">{{ label('aiCopy') }}</el-button>
					<template v-if="waitingForDraft">
						<span role="status">{{ label('aiWaiting') }}</span>
						<el-button @click="cancelDraft(); scanCsharp(); scanPda()">{{ label('aiLocal') }}</el-button>
						<el-button @click="cancelDraft">{{ label('aiCancel') }}</el-button>
					</template>
				</div>
				<el-card v-if="draftPreview" class="ai-preview">
					<strong>{{ label('aiReview') }} · {{ projectName(draftPreview.draft.projectId) }} #{{ draftPreview.draft.projectId }}</strong>
					<p>{{ label('aiReviewHelp') }}</p>
					<div v-for="field in draftPreview.fields" :key="field.key">
						<el-checkbox :model-value="draftPreview.selected.includes(field.key)" :disabled="field.unsupported || applyingDraft"
							@change="selectSuggestion(field, !!$event)">
							{{ suggestionLabel(field.key) }} · {{ field.before || '—' }} → {{ field.value }}
							<span v-if="field.unsupported">{{ label('aiUnsupported') }}</span>
							<span v-else-if="['pda.loginFile', 'pda.homeRoute'].includes(field.key)">{{ label('aiPending') }}</span>
						</el-checkbox>
					</div>
					<el-checkbox :model-value="draftPreview.confirmed" :disabled="applyingDraft"
						@change="confirmDraftRoots(!!$event)">{{ label('aiConfirm') }} {{ draftScanRoots }}</el-checkbox>
					<div class="test-environment-toolbar">
						<el-button type="primary" :loading="applyingDraft" :disabled="busy || !!route.query.draftRequest || !draftPreview.confirmed || !draftPreview.selected.length"
							@click="applyProjectDraft">{{ label('aiApply') }}</el-button>
						<el-button @click="cancelDraft">{{ label('aiDiscard') }}</el-button>
					</div>
				</el-card>
				<div class="test-environment-toolbar">
					<el-button :disabled="busy" @click="reloadPage">{{ label('refreshRuns') }}</el-button>
					<strong v-if="filter.projectId">{{ projectName(filter.projectId) }} #{{ filter.projectId }}</strong>
					<template v-if="filter.projectId && !loadError && !loadingProfiles">
						<template v-if="!rows.length && !editor">
							<span v-if="loadingPublish" role="status">{{ label('findingSolution') }}</span>
							<el-button type="primary" @click="startScan">{{ label('localScan') }}</el-button>
							<el-button @click="beginIdentification">{{ label('aiStart') }}</el-button>
							<el-button @click="newProfile">{{ label('manualSetup') }}</el-button>
						</template>
						<el-button v-if="rows.length === 1 && !editor" :disabled="busy" @click="openProfile(rows[0].profileId)">{{ label('projectSettings') }}</el-button>
						<el-button v-if="editor || !rows.length" :disabled="busy" @click="transferTemplate()">{{ label('importTemplate') }}</el-button>
					</template>
				</div>
				<template v-if="rows.length > 1">
					<el-alert type="warning" :closable="false" :title="label('organizeHelp')" />
					<div v-for="row in rows" :key="row.profileId" class="test-environment-toolbar">
						{{ displayEnvironment(row.environment) }} · {{ row.name }} · {{ row.profileId }} · v{{ row.revision }}
						<el-button :disabled="busy" @click="selectPrimary(row)">{{ label('primary') }}</el-button>
						<el-button @click="openHistory(row.profileId)">{{ label('runs') }}</el-button>
					</div>
					<template v-for="item in comparisons" :key="item.profileId">
						<el-checkbox v-if="item.profileId !== editor?.profileId" v-model="archiveIds" :value="item.profileId"
							:disabled="busy || item.environment !== editor?.environment">
							{{ label('archive') }} {{ item.name }} · {{ item.profileId }}
						</el-checkbox>
						<pre v-if="item.profileId !== editor?.profileId">{{ compareSettings(item) }}</pre>
					</template>
				</template>
			<el-form v-if="runForm" label-position="top" class="run-start-form" :disabled="runBusy || busy">
				<h3>{{ label('thisRun') }} · {{ label('revision') }} {{ runRevision }}</h3>
				<el-alert v-if="dirty" :title="label('useSaved')" type="warning" :closable="false" />
				<el-form-item :label="label('components')">
					<el-checkbox-group v-model="runForm.components">
						<el-checkbox v-for="component in runConfig?.components" :key="component" :value="component">{{ component }}</el-checkbox>
					</el-checkbox-group>
				</el-form-item>
				<div class="run-grid">
					<el-form-item v-if="runForm.components.includes('WebClient')" :label="label('mode')">
						<el-select v-model="runForm.webClientMode">
							<el-option label="Local" value="Local" /><el-option label="Remote" value="Remote" />
						</el-select>
					</el-form-item>
					<el-form-item v-for="client in loginClients" :key="client" :label="label(client === 'web' ? 'webLoginAccount' : 'pdaLoginAccount')">
						<el-select v-model="runForm[client === 'web' ? 'webAccountAlias' : 'pdaAccountAlias']" filterable
							:disabled="!loginOptions[client].length" :placeholder="label(loginOptions[client].length ? 'chooseAccount' : 'noLoginAccount')">
							<el-option v-for="account in loginOptions[client]" :key="account.alias" :value="account.alias"
								:label="account.username + ' · ' + account.expectedOrg + (account.alias !== account.username ? ' (' + account.alias + ')' : '')" />
						</el-select>
					</el-form-item>
				</div>
				<el-form-item v-for="client in consumers" :key="client" :label="client.toUpperCase() + ' · ' + label('backendSource')">
					<el-select :model-value="runForm[client === 'web' ? 'webBackendSource' : 'pdaBackendSource']"
						:placeholder="label(runConfig?.[client]?.backend?.source || 'backendSource')" clearable @update:model-value="selectSource(client, $event)">
						<el-option :label="label('runApi')" value="runApi" />
						<el-option :label="label('localExisting')" value="existingApi" />
					</el-select>
					<small>{{ backendAddress(client) }}</small>
				</el-form-item>
				<div v-if="dependencyError" class="run-notice" role="alert">
					<span>{{ dependencyError }}</span>
					<el-button v-if="prerequisiteError || !missingAccount || !loginOptions[missingAccount].length" link type="primary"
						@click="locateCheck(runForm.profileId, !prerequisiteError ? 'accounts' : dependencyError === label('configureBackend') ? 'existingLocalApi' : 'components')">
						{{ label(prerequisiteError ? 'projectSettings' : 'manageAccount') }}
					</el-button>
				</div>
				<el-alert v-else-if="reuseOnly" :title="label(runForm.components.includes('WebApiHost') ? 'extraApi' : 'reusingApi')" type="info" />
				<el-alert v-if="runForm.components.includes('PDA')" type="warning" :closable="false" :title="label('pdaWarning')" />
				<div class="run-actions">
					<el-button v-if="loginClients.length && !missingAccount" @click="locateCheck(runForm.profileId, 'accounts')">{{ label('projectAccounts') }}</el-button>
					<el-button type="primary" :loading="runBusy" :disabled="!!dependencyError || !!pendingStart" @click="checkRun(true)">{{ label('startRun') }}</el-button>
					<el-button :loading="runBusy" :disabled="!!dependencyError" @click="checkRun(false)">{{ label('checkEnvironment') }}</el-button>
				</div>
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

		<el-dialog v-model="runsOpen" :title="label('runs')" width="min(920px, 96vw)">
			<div class="test-environment-toolbar">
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
					<strong>{{ label('statuses.' + (selectedRun.status === 'Ready' && !ready(selectedRun) ? 'Verifying' : selectedRun.status)) }}</strong>
					<span aria-live="polite">{{ stageLabel(selectedRun.stage) }}</span>
					<el-button v-if="canContinueWeb(selectedRun)" :disabled="runBusy" type="primary" @click="retryLogin(selectedRun, true)">{{ label('continueWeb') }}</el-button>
					<el-button v-if="retryCheck(selectedRun)" :type="canContinueWeb(selectedRun) ? 'default' : 'primary'" :disabled="runBusy" @click="retryLogin(selectedRun)">{{ label(canContinueWeb(selectedRun) ? 'restartWebLogin' : 'retryLogin') }}</el-button>
					<el-tag v-if="ready(selectedRun) && selectedRun.readiness" type="success">{{ label(selectedRun.readiness) }}</el-tag>
					<el-button v-if="running(selectedRun)" :loading="runBusy" @click="runAction(() => testEnvironmentDb.stop(selectedRun!.runId))">{{ label('stopRun') }}</el-button>
					<el-button v-if="selectedRun.status === 'NeedsAttention' || selectedRun.status === 'Stopping'" :loading="runBusy"
						@click="recheckRun(selectedRun)">{{ label('retryRecovery') }}</el-button>
					<el-button v-if="selectedRun.status === 'NeedsAttention'" link @click="openHolds">{{ label('workspaceHolds') }}</el-button>
				</div>
				<el-alert v-if="retryCheck(selectedRun)" type="warning" :closable="false"
					:title="(retryCheck(selectedRun)?.component || retryCheck(selectedRun)?.source) + ' · ' + retryCheck(selectedRun)?.message"
					:description="label(canContinueWeb(selectedRun) ? 'continueWebHelp' : 'retryHelp')" />
				<el-alert v-if="selectedRun.error" :title="`${selectedRun.error.code} · ${selectedRun.error.message}`" type="warning" :closable="false" />
				<el-alert v-if="selectedRun.attention && selectedRun.attention.code !== selectedRun.error?.code"
					:title="recoveryMessage(selectedRun)" type="warning" :closable="false" />
				<p v-if="ready(selectedRun) && selectedRun.readiness === 'LoggedInTestable' && selectedRun.components.includes('WebClient') && !selectedRun.clients?.some(c => c.component === 'WebClient')">
					WebClient · {{ label('LoginPageAvailable') }}
				</p>
				<p v-for="client in ready(selectedRun) ? selectedRun.clients : []" :key="client.component">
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
					<strong>{{ editor.name }}</strong>
					<el-tag v-if="editor.expectedRevision" size="small" type="info">{{ label('revision') }} {{ editor.expectedRevision }}</el-tag>
					<div class="test-environment-actions">
						<el-dropdown class="compact-menu" trigger="click" :disabled="busy">
							<el-button :disabled="busy">{{ label('moreActions') }} ▾</el-button>
							<template #dropdown>
								<el-dropdown-menu>
									<el-dropdown-item @click="saveProfile(true)">{{ label('saveCheck') }}</el-dropdown-item>
									<el-dropdown-item v-if="editor.profileId" @click="transferTemplate(editor.profileId)">{{ label('exportTemplate') }}</el-dropdown-item>
									<el-dropdown-item v-if="editor.profileId" divided @click="archiveProfile">{{ label('archive') }}</el-dropdown-item>
								</el-dropdown-menu>
							</template>
						</el-dropdown>
						<el-button v-if="editor.profileId" class="secondary-action" :disabled="busy" @click="transferTemplate(editor.profileId)">{{ label('exportTemplate') }}</el-button>
						<el-button class="secondary-action" :disabled="busy" @click="saveProfile(true)">{{ label('saveCheck') }}</el-button>
						<el-button v-if="editor.profileId" class="secondary-action" :disabled="busy" @click="archiveProfile">{{ label('archive') }}</el-button>
						<el-button :disabled="busy" @click="clearEditor()">{{ label('cancel') }}</el-button>
						<el-button type="primary" :loading="busy" @click="saveProfile(false)">{{ label('save') }}</el-button>
					</div>
				</div>
			</template>
			<el-form label-position="top" :disabled="busy" @submit.prevent="saveProfile(false)">
				<div class="editor-grid">
					<el-form-item :label="label('environment')" required>
						<el-select v-model="editor.environment" :disabled="rows.length > 1" @change="changePublishEnvironment">
							<el-option v-for="environment in environments" :key="environment" :value="environment" :label="displayEnvironment(environment)" />
						</el-select>
					</el-form-item>
				</div>
				<section v-if="!imported" class="publish-candidates">
					<div class="test-environment-toolbar">
						<strong>{{ label('publishCandidates') }}</strong>
						<el-button :loading="loadingPublish" :disabled="!editor.projectId" @click="loadPublishCandidates(false)">{{ label('loadCandidates') }}</el-button>
						<span v-if="publishCandidates.length > 1">{{ label('choosePublishSolution') }}</span>
					</div>
					<button type="button" class="publish-choice" v-for="item in publishCandidates" :key="item.root + '/' + item.solution + item.buildConfig"
						:disabled="busy" :aria-pressed="matchPath(editor.config.csharp.root, item.root) && matchPath(editor.config.csharp.solution, item.solution)"
						@click="applyPublishCandidate(item)">
						<strong>{{ item.solution }} · {{ item.buildConfig }}</strong>
						<span>{{ item.root }}</span>
					</button>
				</section>
				<el-form-item data-check-field="components" :label="label('components')"><el-checkbox-group v-model="editor.config.components">
					<el-checkbox v-for="component in components" :key="component" :value="component">{{ component }}</el-checkbox>
				</el-checkbox-group></el-form-item>
				<section data-check-field="accounts" class="project-accounts">
					<div class="account-header">
						<strong>{{ label('projectAccounts') }}</strong>
						<el-button @click="editor.config.accounts.push(emptyAccount())">{{ label('addAccount') }}</el-button>
					</div>
					<p>{{ label('accountHelp') }}</p>
					<div v-for="(account, index) in editor.config.accounts" :key="index" class="account-row">
						<el-form-item :label="label('username')"><el-input v-model="account.username" :placeholder="account.alias || label('username')" /></el-form-item>
						<el-form-item :label="label('organization')"><el-input v-model="account.expectedOrg" /></el-form-item>
						<el-form-item :label="label('password')"><el-input v-model="accountPasswords[index]" type="password" autocomplete="new-password"
							:placeholder="label(account.credentialRef ? 'configured' : 'notConfigured')" /></el-form-item>
						<el-button link type="danger" @click="removeAccount(index)">{{ label('removeAccount') }}</el-button>
					</div>
				</section>
				<el-divider v-if="hasCsharp" content-position="left">{{ label('csharp') }}</el-divider>
				<template v-if="hasCsharp">
					<el-form-item data-check-field="csharp.root" :label="label('csharpRoot')"><el-input v-model="editor.config.csharp.root" @change="resetCsharp">
						<template #append><el-button @click="chooseDirectory('csharp')">{{ label('chooseDirectory') }}</el-button></template>
					</el-input></el-form-item>
					<el-button @click="chooseSolution">{{ label('solution') }} (.sln)</el-button>
					<el-button :disabled="!editor.config.csharp.root"  :loading="scanningCsharp" @click="scanCsharp(true)">{{ label(editor.profileId ? 'rescan' : 'scan') }}</el-button>
					<div class="editor-grid scan-fields">
						<el-form-item data-check-field="csharp.solution" :label="label('solution')"><el-select v-model="editor.config.csharp.solution" filterable allow-create clearable
							@change="changeSolution">
							<el-option v-for="solution in solutionOptions" :key="solution" :value="solution" :label="solution" />
						</el-select></el-form-item>
						<el-form-item data-check-field="csharp.buildConfig" :label="label('buildConfig')"><el-select v-model="editor.config.csharp.buildConfig" filterable allow-create
							@change="buildEdited = true; rescanCsharpSelection()">
							<el-option v-for="config in buildOptions" :key="config" :value="config" :label="config" />
						</el-select></el-form-item>
						<el-form-item data-check-field="csharp.platform" :label="label('solutionPlatform')"><el-select v-model="editor.config.csharp.platform" clearable filterable allow-create
							@change="rescanCsharpSelection">
							<el-option v-for="platform in platformOptions" :key="platform" :value="platform" :label="platform" />
						</el-select></el-form-item>
					</div>
					<el-alert v-if="platformWarning" type="warning" :title="platformWarning" />
					<el-alert v-for="item in csharpScan?.diagnostics" :key="item" :title="item" type="info" :closable="false" />
				</template>
				<template v-if="editor.config.components.includes('WebApiHost')">
					<el-divider content-position="left">WebApiHost</el-divider>
					<div data-check-field="api.projectFile">
						<HostFields :model-value="editor.config.api" @update:model-value="setHost(editor.config.api, $event)" :hosts="hosts" :build-config="editor.config.csharp.buildConfig"
							:platform="editor.config.csharp.platform" />
					</div>
				</template>
				<template v-if="editor.config.components.includes('WebClient')">
					<el-divider content-position="left">WebClient</el-divider>
					<div class="editor-grid">
						<el-form-item :label="label('mode')"><el-select v-model="editor.config.web.mode">
							<el-option value="Local" label="Local" /><el-option value="Remote" label="Remote" />
						</el-select></el-form-item>
					</div>
					<div data-check-field="web.projectFile">
						<HostFields :model-value="editor.config.web" :hosts="hosts"
							:build-config="editor.config.csharp.buildConfig" :platform="editor.config.csharp.platform"
							@update:model-value="setHost(editor.config.web, $event)" />
					</div>
					<div v-if="editor.config.web.mode === 'Remote' || editor.config.web.backend" data-check-field="web.backend">
						<BackendFields v-model="editor.config.web.backend" />
					</div>
				</template>
				<template v-if="editor.config.components.includes('PDA')">
					<el-divider content-position="left">PDA</el-divider>
					<el-form-item :label="label('pdaRoot')"><el-input data-check-field="pda.root" v-model="editor.config.pda.root" @change="resetPda">
						<template #append><el-button @click="chooseDirectory('pda')">{{ label('chooseDirectory') }}</el-button></template>
					</el-input></el-form-item>
					<el-button :disabled="!editor.config.pda.root" :loading="scanningPda" @click="scanPda">{{ label(editor.profileId ? 'rescan' : 'scan') }}</el-button>
					<div class="editor-grid scan-fields">
						<el-form-item data-check-field="pda.script" :label="label('pdaScript')"><el-select v-model="editor.config.pda.script" filterable allow-create clearable
							@change="pdaScriptSelected = true">
							<el-option v-for="script in pdaScripts" :key="script" :value="script" :label="script" />
						</el-select></el-form-item>
						<el-form-item data-check-field="pda.loginFile" :label="label('loginFile')"><el-input v-model="editor.config.pda.loginFile" /></el-form-item>
						<el-form-item data-check-field="pda.homeRoute" :label="label('homeRoute')"><el-input v-model="editor.config.pda.homeRoute" /></el-form-item>
					</div>
					<el-alert v-if="pdaScan && (!pdaScripts.length || editor.config.pda.script !== 'dev')" type="warning" :title="label('unmatchedTemplate')" />
					<small>{{ label('pendingCheck') }}</small>
					<el-alert v-for="item in pdaScan?.diagnostics" :key="item" :title="item" type="info" :closable="false" />
					<div data-check-field="pda.backend"><BackendFields v-model="editor.config.pda.backend" /></div>
					<el-alert type="warning" :closable="false" :title="label('pdaWarning')" />
				</template>
				<el-form-item data-check-field="existingLocalApi" :label="label('localExisting')">
					<el-switch :model-value="!!editor.config.existingLocalApi" @update:model-value="toggleLocalApi" />
				</el-form-item>
				<div v-if="editor.config.existingLocalApi" class="editor-grid">
					<el-form-item :label="label('backendUrl')"><el-input v-model="editor.config.existingLocalApi.url" /></el-form-item>
					<el-form-item :label="label('localConfig')"><el-input v-model="editor.config.existingLocalApi.evidenceSource.path" /></el-form-item>
				</div>
				<el-divider content-position="left">{{ label('connections') }}</el-divider>
				<el-form-item data-check-field="database" :label="label('databaseMapping')"><el-switch :model-value="!!editor.config.database" @update:model-value="toggleDatabase" /></el-form-item>
				<el-alert v-if="editor.config.database && editor.config.database.environment !== '测试'" type="error" :closable="false" :title="label('testDatabaseOnly')" />
				<template v-else-if="editor.config.database">
					<div v-for="(mapping, index) in databaseMappings" :key="index" class="database-row">
						<el-form-item :label="label('databaseAliases')">
							<el-input v-if="'alias' in mapping" v-model="mapping.alias" placeholder="WebClient/hangfire" />
							<span v-else>{{ label('primaryDatabase') }}</span>
						</el-form-item>
						<el-form-item :label="label('databaseConnector')" :data-check-field="index ? undefined : 'database.connectorId'">
							<el-select :model-value="mapping.connectorId" :clearable="!!index" filterable
								:placeholder="index ? label('inheritConnector') : label('databaseConnector')"
								@update:model-value="selectDatabaseConnector(mapping, $event)">
								<el-option v-for="item in databaseConnectors" :key="item.id" :value="item.id" :label="item.endpoint" />
							</el-select>
						</el-form-item>
						<el-form-item :label="label('databaseProject')" :data-check-field="index ? undefined : 'database.project'">
							<el-select :model-value="mapping.project" filterable clearable :disabled="!databaseConnectorId(mapping)"
								:loading="catalogFor(mapping)?.loading" :placeholder="label('databaseProject')"
								@update:model-value="selectDatabaseProject(mapping, $event)">
								<el-option v-for="item in catalogFor(mapping)?.projects" :key="item.name" :label="item.name" :value="item.name"
									:disabled="!supportedDatabase(item.databaseType)">
									{{ item.name }} · {{ displayDatabaseType(item.databaseType) }}
								</el-option>
							</el-select>
						</el-form-item>
						<el-form-item :label="label('databaseEnvironment')" data-check-field="database.environment">
							{{ label('databaseTest') }}
						</el-form-item>
						<el-form-item :label="label('databaseType')" data-check-field="database.databaseType">
							{{ displayDatabaseType(selectedDatabase(mapping)?.databaseType) }}
						</el-form-item>
						<el-button v-if="index" type="danger" link @click="editor.config.database.aliasTargets?.splice(index - 1, 1)">{{ label('removeDatabaseAlias') }}</el-button>
						<el-button v-else :disabled="!mapping.connectorId" :loading="catalogFor(mapping)?.loading"
							@click="refreshDatabaseProjects()">{{ label('refreshRuns') }}</el-button>
						<small v-if="catalogFor(mapping)?.error" role="alert">{{ catalogFor(mapping)?.error }}</small>
						<small v-else-if="mapping.project && catalogFor(mapping) && !catalogFor(mapping)?.loading && !selectedDatabase(mapping)" role="alert">{{ label('missingDatabaseProject') }}</small>
					</div>
					<el-button @click="(editor.config.database.aliasTargets ??= []).push({ alias: '', project: '' })">{{ label('addDatabaseAlias') }}</el-button>
				</template>
			</el-form>
		</el-card>
		</main>
		</div>
		<ConnectorDialog v-model="connectorsOpen" :items="databaseConnectors" @saved="updateConnector" />
	</section>
</template>

<script setup lang="ts" name="testEnvironment">
import { shallowRef, computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRoute, useRouter } from 'vue-router';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ElMessage, ElMessageBox } from 'element-plus';
import { open, save } from '@tauri-apps/plugin-dialog';
import { db } from '@/database/sqlite';
import { useProjectDb } from '@/database/project';
import { testEnvironmentDb } from '@/database/testEnvironment';
import { cmdInvoke } from '@/utils/command';
import { h } from 'vue';
import type { ProjectDraft, DraftRoots, McpEndpoint, ProfileTemplate } from '@/types/testEnvironment';
import { displayEnvironment } from '@/utils/other';
import type {
	Account, DatabaseProject, LoginTarget, Component, ConnectorItem, Environment, HostChoice, ProfileConfig, ProfileDetail, ProfileDraft, ProfileFilter,
	ProfileItem, PublishCandidate, ScannedHost, ScanResult, SecretChange,
	CheckSummary, RecoveryDetail, ResourceDecision, ResourceRecoveryDetail, RunLog, RunSummary, StartRequest, WorkspaceHold,
} from '@/types/testEnvironment';
import BackendFields from './BackendFields.vue';
import ConnectorDialog from './ConnectorDialog.vue';
import HostFields from './HostFields.vue';

type EditorConfig = ProfileConfig & {
	csharp: NonNullable<ProfileConfig['csharp']>;
	web: NonNullable<ProfileConfig['web']>;
	accounts: Account[];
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
const accountPasswords = ref<string[]>([]);
const csharpScan = ref<ScanResult>();
const pdaScan = ref<ScanResult>();
const scanningCsharp = ref(false);
const scanningPda = ref(false);
const pdaScriptSelected = ref(false);
const publishCandidates = shallowRef<PublishCandidate[]>([]);
const loadingPublish = ref(false);
const buildEdited = ref(false);
let publishRequest = 0;
let suggestedPaths: string | undefined;

function pathSelection(config: EditorConfig) {
	const { csharp, web, api } = config;
	return JSON.stringify([csharp, web.projectFile, web.launchProfile, api.projectFile, api.launchProfile]);
}

function clearSuggestedPaths(config: EditorConfig) {
	++csharpRequest;
	scanningCsharp.value = false;
	csharpScan.value = undefined;
	for (const host of [config.web, config.api]) {
		host.projectFile = '';
		host.launchProfile = '';
	}
	config.csharp.root = '';
	config.csharp.solution = '';
	config.csharp.platform = undefined;
	config.csharp.buildConfig = 'Debug';
	suggestedPaths = undefined;
}

function changePublishEnvironment() {
	const config = editor.value?.config;
	if (!config || imported.value) return;
	if (suggestedPaths && suggestedPaths === pathSelection(config)) {
		clearSuggestedPaths(config);
	}
	suggestedPaths = undefined;
	void loadPublishCandidates(true);
}
const runsOpen = ref(false);
const runBusy = ref(false);
const runError = ref('');
const runProfileFilter = ref<string>();
let detailGeneration = 0;
type RunForm = Omit<StartRequest, 'requestId' | 'expectedRevision' | 'webAutoLogin'>;
type Client = 'web' | 'pda';
const runForm = ref<RunForm>();
const runRevision = ref<number>();
const runConfig = ref<ProfileConfig>();
const requestConflict = ref(false);
let checkGeneration = 0;
let prepareGeneration = 0;
let historyGeneration = 0;
const requiredClients = new Map<string, Component[]>();
const runCheck = ref<CheckSummary>();

const allRuns = ref<RunSummary[]>([]);
const runs = computed(() => allRuns.value.filter(r => !runProfileFilter.value || r.profileId === runProfileFilter.value));
const activeRuns = computed(() => allRuns.value.filter(run => run.cleanup !== 'Complete')
	.sort((a,b) => Number(b.status === 'NeedsAttention') - Number(a.status === 'NeedsAttention')));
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

watch(() => [editor.value?.config.csharp.root, editor.value?.config.csharp.solution,
	editor.value?.config.csharp.buildConfig, editor.value?.config.csharp.platform], (_now, old) => {
	// Root or selection edits invalidate pending scans even when changed back before the response.
	if (!old || !scanningCsharp.value) return;
	++csharpRequest;
	scanningCsharp.value = false;
}, { flush: 'sync' });
watch(() => editor.value?.config.pda.root, () => {
	++pdaRequest;
	scanningPda.value = false;
}, { flush: 'sync' });

const hasCsharp = computed(() => !!editor.value?.config.components.some((component) => component !== 'PDA'));
const hosts = computed(() => csharpScan.value?.hosts ?? []);
const platformMappings = computed(() => hosts.value.flatMap(host => host.platformMappings ?? []));
const buildOptions = computed(() => uniqueOptions(['Debug', 'Release', ...platformMappings.value.map((item) => item.solutionConfig)], editor.value?.config.csharp.buildConfig));
const platformOptions = computed(() => {
	const config = editor.value?.config;
	if (!config) return [];
	const files = config.components.filter(c => c !== 'PDA').map(c => c === 'WebClient' ? config.web.projectFile : config.api.projectFile);
	const options = files.map(file => {
		const found = hosts.value.filter(host => file && matchPath(host.projectFile, file));
		return found.length === 1 ? (found[0].platformMappings ?? [])
			.filter(item => item.solutionConfig.toLowerCase() === config.csharp.buildConfig.toLowerCase())
			.map(item => item.solutionPlatform) : [];
	});
	return (options[0] ?? []).filter((value, index, all) => all.findIndex(p => p.toLowerCase() === value.toLowerCase()) === index &&
		options.every(group => group.some(p => p.toLowerCase() === value.toLowerCase())));
});
watch(platformOptions, options => {
	const cs = editor.value?.config.csharp;
	if (cs && !cs.platform && options.length === 1) cs.platform = options[0];
});
const platformWarning = computed(() => {
	const config = editor.value?.config;
	if (!csharpScan.value || !config || !config.csharp.solution ||
		config.components.includes('WebClient') && !config.web.projectFile ||
		config.components.includes('WebApiHost') && !config.api.projectFile) return '';
	if (!platformOptions.value.length) return label('noPlatform');
	if (!platformOptions.value.some(p => p.toLowerCase() === config.csharp.platform?.toLowerCase())) return label('selectPlatform');
	return '';
});
const solutionOptions = computed(() => uniqueOptions(csharpScan.value?.solutions ?? [], editor.value?.config.csharp.solution));
const pdaScripts = computed(() => pdaScan.value?.scripts.filter(script => script === 'dev') ?? []);
const databaseConnectors = computed(() => connectors.value.filter((item) => item.kind === 'database-mcp'));

watch([editor, () => filter.value.projectId], () => {
	++publishRequest;
	loadingPublish.value = false;
}, { deep: true, flush: 'sync' });
watch(() => [editor.value?.projectId, editor.value?.environment] as const, ([project, env], old) => {
	if (project !== old?.[0] || env !== old?.[1]) publishCandidates.value = [];
}, { flush: 'sync' });

function running(run: RunSummary) {
	return !['Stopped', 'Failed', 'NeedsAttention'].includes(run.status);
}

const runErrorText = (error: unknown) => error instanceof Error ? error.message : String(error);

watch(() => [runRevision.value, filter.value.projectId,
	runForm.value?.webBackendSource, runForm.value?.pdaBackendSource, runForm.value?.profileId, runForm.value?.components.join(), runForm.value?.webClientMode, runForm.value?.webAccountAlias, runForm.value?.pdaAccountAlias], () => {
	++checkGeneration;
	runCheck.value = undefined;
}, { flush: 'sync' });

const consumers = computed(() => {
	const result: Client[] = [];
	const form = runForm.value;
	if (form?.components.includes('WebClient') && form.webClientMode === 'Remote') result.push('web');
	if (form?.components.includes('PDA')) result.push('pda');
	return result;
});

function effectiveSource(client: Client) {
	return runForm.value?.[client === 'web' ? 'webBackendSource' : 'pdaBackendSource'] ?? runConfig.value?.[client]?.backend?.source;
}

const reuseOnly = computed(() => consumers.value.length > 0 && consumers.value.every(c => effectiveSource(c) === 'existingApi'));
const needsApi = computed(() => consumers.value.some(c => effectiveSource(c) === 'runApi'));

function selectSource(client: Client, source?: StartRequest['webBackendSource']) {
	const form = runForm.value;
	if (!form) return;
	form[client === 'web' ? 'webBackendSource' : 'pdaBackendSource'] = source || undefined;
	if (needsApi.value && !form.components.includes('WebApiHost')) form.components.push('WebApiHost');
	else if (reuseOnly.value) form.components = form.components.filter(c => c !== 'WebApiHost');
}

function backendAddress(client: Client) {
	if (effectiveSource(client) !== 'existingApi') return '';
	const saved = runConfig.value?.[client]?.backend;
	const override = runForm.value?.[client === 'web' ? 'webBackendSource' : 'pdaBackendSource'];
	if (saved?.source === 'existingApi' && saved.url && (!override || saved.evidenceSource?.kind === 'localConfig')) {
		return saved.url + ' · ' + (saved.evidenceSource?.kind === 'localConfig' ? saved.evidenceSource.path : label('sharedTestApi'));
	}
	const target = runConfig.value?.existingLocalApi;
	return target && target.url && target.evidenceSource.path ? target.url + ' · ' + target.evidenceSource.path : '';
}

const loginClients = computed<Client[]>(() => {
	const form = runForm.value;
	const clients: Client[] = [];
	if (form?.components.includes('WebClient')) clients.push('web');
	if (form?.components.includes('PDA')) clients.push('pda');
	return clients;
});

function loginTarget(client: Client): LoginTarget | undefined {
	if (client === 'web' && runForm.value?.webClientMode === 'Local') return 'webLocal';
	const source = effectiveSource(client);
	if (source === 'runApi') return client === 'web' ? 'webRun' : 'pdaRun';
	if (source !== 'existingApi') return;
	if (client === 'pda' && !runForm.value?.pdaBackendSource &&
		/^http:\/\/10\.2\.200\.50:8030(?:\/|$)/.test(runConfig.value?.pda?.backend?.url ?? '')) return 'pdaShared';
	return client === 'web' ? 'webExisting' : 'pdaExisting';
}

const loginOptions = computed(() => {
	const options: Record<Client, Account[]> = { web: [], pda: [] };
	for (const client of loginClients.value) {
		const target = loginTarget(client);
		if (target) options[client] = (runConfig.value?.accounts ?? []).filter(a =>
			a.credentialRef && a.alias.trim() && a.username.trim() && a.expectedOrg.trim() && a.allowedTargets?.includes(target));
	}
	return options;
});

watch(loginOptions, options => {
	const form = runForm.value;
	if (!form) return;
	for (const client of loginClients.value) {
		const key = client === 'web' ? 'webAccountAlias' : 'pdaAccountAlias';
		if (!options[client].some(a => a.alias === form[key]))
			form[key] = options[client].length === 1 ? options[client][0].alias : undefined;
	}
}, { flush: 'sync' });

const missingAccount = computed(() => loginClients.value.find(client =>
	!loginOptions.value[client].some(a => a.alias === runForm.value?.[client === 'web' ? 'webAccountAlias' : 'pdaAccountAlias'])));


const prerequisiteError = computed(() => {
	const form = runForm.value;
	if (!form?.components.length) return label('components');
	if (needsApi.value && !form.components.includes('WebApiHost')) return label('restoreApi');
	if (consumers.value.some(c => !effectiveSource(c) || (effectiveSource(c) === 'existingApi' && !backendAddress(c)))) return label('configureBackend');
	return '';
});
const dependencyError = computed(() => {
	if (prerequisiteError.value) return prerequisiteError.value;
	const client = missingAccount.value;
	if (client) return (client === 'web' ? 'WebClient' : 'PDA') + ' · ' +
		label(loginOptions.value[client].length ? 'chooseAccount' : 'accountRequired');
	return '';
});

function runSelection(form: RunForm): Omit<StartRequest, 'requestId' | 'expectedRevision'> {
	const web = form.components.includes('WebClient');
	return {
		profileId: form.profileId,
		components: components.filter((component) => form.components.includes(component)),
		webClientMode: web ? form.webClientMode || undefined : undefined,
		webAutoLogin: web ? true : undefined,
		webBackendSource: web && form.webClientMode === 'Remote' ? form.webBackendSource : undefined,
		pdaBackendSource: form.components.includes('PDA') ? form.pdaBackendSource : undefined,
		webAccountAlias: web ? form.webAccountAlias?.trim() || undefined : undefined,
		pdaAccountAlias: form.components.includes('PDA') ? form.pdaAccountAlias?.trim() || undefined : undefined,
	};
}

async function checkRun(startAfter = false) {
	const form = runForm.value;
	if (!form || runBusy.value || (startAfter && pendingStart.value)) return;
	if (dependencyError.value) { runError.value = dependencyError.value; return; }
	runBusy.value = true;
	runError.value = '';
	runCheck.value = undefined;
	const generation = ++checkGeneration;
	const revision = runRevision.value;
	try {
		const selection = runSelection(form);
		const result = await testEnvironmentDb.check(selection);
		if (generation !== checkGeneration || !runForm.value ||
			JSON.stringify(selection) !== JSON.stringify(runSelection(runForm.value))) return;
		if (result.profileId !== selection.profileId || result.revision !== revision || revision !== runRevision.value)
			throw new Error(label('revisionChanged'));
		runCheck.value = result;
		if (startAfter && result.canStart && !pendingStart.value)
			await submitRun(false, { ...selection, expectedRevision: result.revision, requestId: crypto.randomUUID() });
	} catch (error) { if (generation === checkGeneration) runError.value = runErrorText(error); }
	finally { runBusy.value = false; }
}

async function locateCheck(profileId: string, field: string) {
	runsOpen.value = false;
	if (editor.value?.profileId !== profileId) {
		if (dirty.value && !(await confirmSwitch())) return;
		if (!(await openProfile(profileId))) return;
		filter.value.projectId = editor.value?.projectId;
		if (runForm.value?.profileId !== profileId) await prepareStart(profileId);
	}
	await nextTick();
	const nodes = document.querySelectorAll<HTMLElement>('[data-check-field]');
	if (/^(web\.account|pda\.accounts)/.test(field)) field = 'accounts';
	const element = Array.from(nodes).find(el => el.dataset.checkField === field) ??
		Array.from(nodes).find(el => el.dataset.checkField?.split('.')[0] === field.split('.')[0]);
	element?.closest('details')?.setAttribute('open', '');
	element?.querySelectorAll('details').forEach(item => { item.open = true; });
	await nextTick();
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
	const generation = ++historyGeneration;
	try {
		const rows = await testEnvironmentDb.runs();
		if (generation !== historyGeneration || disposed) return;
		allRuns.value = rows;
	} catch (error) { if (generation === historyGeneration) runError.value = runErrorText(error); }
	await loadRunDetails();
}

const progressStages = ['OpeningSolution','WebHomeIdentity','WebForm','WebClick','WebResponse','WebNavigation','WebMenu','ContinueWeb','Building','StartingDebugger','WaitingForLoginPage','WebLogin','PdaLogin','Observation','AwaitingRetry','RetryRequested','Verify','Start','Preflight','Verified','Cleanup','Finished','Recovery','Accepted'];
function stageLabel(stage: string) {
	return progressStages.includes(stage) ? label('progress.' + stage) : stage;
}

function retryCheck(run: RunSummary) {
	if (run.status !== 'Verifying' || run.stage !== 'AwaitingRetry') return;
	const check = run.checks[run.checks.length - 1];
	if (check && check.status !== 'Verified' && check.checkedUtc) return check;
}

function canContinueWeb(run: RunSummary) {
	return retryCheck(run)?.source === 'WebLogin' &&
		run.resources?.some(resource => resource.component === 'WebBrowser' && resource.phase === 'Running');
}

async function retryLogin(run: RunSummary, continueWeb = false) {
	const check = retryCheck(run);
	if (!check || runBusy.value || (continueWeb && !canContinueWeb(run))) return;
	await runAction(() => testEnvironmentDb.retryLogin(run.runId, check.checkedUtc, continueWeb));
}

function ready(run: RunSummary) {
	if (run.status !== 'Ready' || !run.readiness || !run.resources.length) return false;
	const clients = run.clients ?? [];
	if (requiredClients.get(run.runId)?.some(component => !clients.some(c => c.component === component && c.sessionRef))) return false;
	if (clients.some(client => !client.sessionRef)) return false;
	if (run.components.includes('PDA') && !clients.some(c => c.component === 'PDA')) return false;
	return run.readiness !== 'LoggedInTestable' || !!clients.length;
}

async function inspectRun(run: RunSummary) {
	runProfileFilter.value = run.profileId;
	runsOpen.value = true;
	await selectRun(run);
}

async function loadRunDetails() {
	const id = selectedRun.value?.runId;
	if (!id || loadingRunDetails || disposed) return;
	const generation = detailGeneration;
	loadingRunDetails = true;
	try {
		const [state, page] = await Promise.all([testEnvironmentDb.status(id), testEnvironmentDb.logs(id, nextCursor)]);
		if (generation !== detailGeneration || id !== selectedRun.value?.runId) return;
		selectedRun.value = state;
		const index = allRuns.value.findIndex(item => item.runId === id);
		if (index >= 0) allRuns.value[index] = { ...state, clients: undefined };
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
	finally { if (generation === detailGeneration) loadingRunDetails = false; }
}

async function selectRun(run?: RunSummary) {
	detailGeneration++;
	loadingRunDetails = false;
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
	runProfileFilter.value = profileId;
	runError.value = '';
	await selectRun();
	runsOpen.value = true;
	await updateRuns();
}

async function prepareStart(profileId: string, saved?: ProfileDetail, preserve = false) {
	const generation = ++prepareGeneration;
	++checkGeneration;
	const old = preserve && runForm.value?.profileId === profileId ? runForm.value : undefined;
	runForm.value = undefined;
	runCheck.value = undefined;
	try {
		const { config, revision } = saved ?? await testEnvironmentDb.get(profileId);
		if (generation !== prepareGeneration || disposed) return;
		runConfig.value = config;
		runRevision.value = revision;
		runForm.value = {
			profileId, components: old ? old.components.filter(c => config.components.includes(c)) : [...config.components],
			webClientMode: old?.webClientMode ?? config.web?.mode,
			webBackendSource: old?.webBackendSource, pdaBackendSource: old?.pdaBackendSource,
			webAccountAlias: old?.webAccountAlias,
			pdaAccountAlias: old?.pdaAccountAlias,
		};
		if (!old && reuseOnly.value) runForm.value.components = runForm.value.components.filter(c => c !== 'WebApiHost');
	} catch (error) { if (generation === prepareGeneration) showError(error); }
}

function clearPending(id: string) {
	if (pendingStart.value?.requestId !== id) return;
	pendingStart.value = undefined;
	requestConflict.value = false;
	try { sessionStorage.removeItem(pendingKey); } catch { /* storage unavailable */ }
}

async function resolveConflict() {
	const pending = pendingStart.value;
	if (!pending) return;
	await openHistory(pending.profileId);
	try {
		await ElMessageBox.confirm(label('confirmRelease'), label('releaseRequest'));
		clearPending(pending.requestId);
	} catch { return; }
}

async function submitRun(retry: boolean, checked?: StartRequest) {
	if (retry ? runBusy.value || requestConflict.value : pendingStart.value || !runCheck.value?.canStart) return;
	const request = retry ? pendingStart.value : checked;
	if (!request) return;
	pendingStart.value = request;
	try { sessionStorage.setItem(pendingKey, JSON.stringify(request)); } catch { /* Keep the in-memory request. */ }
	await runAction(async () => {
		try {
			const accepted = await testEnvironmentDb.start(request);
			requiredClients.set(accepted.runId, request.components.filter(c => c === 'PDA' || c === 'WebClient' && !!request.webAutoLogin));
			clearPending(request.requestId);
			return accepted;
		} catch (error) {
			const code = (error as { code?: string })?.code ?? '';
			if (['InvalidInput', 'InvalidProfile', 'MissingProject', 'RevisionConflict', 'MissingDependency',
				'InvalidAccount', 'InvalidEndpoint', 'InvalidConnector', 'CredentialUnavailable'].includes(code)) clearPending(request.requestId);
			if (code === 'RequestConflict') requestConflict.value = true;
			throw error;
		}
	}, request.profileId);
}

async function runAction(action: () => Promise<RunSummary>, profileId?: string) {
	runBusy.value = true;
	runError.value = '';
	const generation = prepareGeneration;
	const detail = detailGeneration;
	try {
		const result = await action();
		if (disposed) return;
		allRuns.value = [result, ...allRuns.value.filter(run => run.runId !== result.runId)];
		if (generation === prepareGeneration && detail === detailGeneration && (!profileId || profileId === runForm.value?.profileId))
			await inspectRun(result);
		await updateRuns();
		if (projectsLoaded.value) await refreshProfiles();
	} catch (error) { if (generation === prepareGeneration) runError.value = runErrorText(error); }
	finally { runBusy.value = false; }
}

function recoveryMessage(run: RunSummary) {
	const detail = [...(run.checks ?? [])].reverse().find(check => check.source === 'Recovery' && check.status !== 'Verified');
	return (run.attention?.code === 'OwnershipUnknown' && detail?.message) || run.attention?.message || label('recoveryPending');
}

async function recheckRun(run: RunSummary) {
	if (runBusy.value) return;
	await runAction(async () => {
		const result = await testEnvironmentDb.retryRecovery(run.runId);
		if (result.cleanup === 'Complete') ElMessage.success(label('recoveryComplete'));
		else ElMessage.warning(recoveryMessage(result));
		return result;
	});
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

watch(() => [runsOpen.value, selectedRun.value?.runId, selectedRun.value?.status], () => {
	if (typeof window === 'undefined') return;
	if (runsRefresh !== undefined) window.clearInterval(runsRefresh);
	runsRefresh = selectedRun.value && running(selectedRun.value) ? window.setInterval(() => {
		if (!runBusy.value) void loadRunDetails();
	}, 1500) : undefined;
});
onUnmounted(() => {
	++detailGeneration;
	++checkGeneration;
	++prepareGeneration;
	++listRequest;
	++editorRequest;
	++csharpRequest;
	++pdaRequest;
	window.clearInterval(runsRefresh);
});

function uniqueOptions(values: string[], current?: string) {
	return Array.from(new Set(current ? [...values, current] : values));
}

function matchingHosts(component: 'WebClient' | 'WebApiHost') {
	const hosts = csharpScan.value?.hosts ?? [];
	const name = `${component.toLowerCase()}.csproj`;
	const matching = hosts.filter((host) => {
		const file = host.projectFile.split(/[\\/]/).pop()?.toLowerCase();
		return file === name || file?.endsWith(`.${name}`);
	});
	return matching;
}

function showError(error: unknown) {
	ElMessage.error(error instanceof Error ? error.message : label('operationFailed'));
}

function projectName(id: number) {
	const project = projects.value.find(item => item.id === id);
	return project ? project.name || String(id) : `${label('missingProject')} #${id}`;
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
		accounts: config.accounts ?? [],
		csharp: config.csharp ?? { root: '', solution: '', buildConfig: 'Debug' },
		web: {
			...emptyHost(), mode: 'Local', ...config.web, autoLogin: true,
		},
		api: config.api ?? emptyHost(),
		pda: config.pda ?? { root: '', script: 'dev', loginFile: 'src/assets/js/devLogin.js', homeRoute: '/#/home/homepage', accounts: [] },
	};
}

function clearSecrets() {
	accountPasswords.value = [];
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
				const { components, csharp, web, pda } = template;
				const target = editor.value;
				const projectId = target?.projectId ?? filter.value.projectId;
				if (!projectId) return;
				const config: EditorConfig = target ? JSON.parse(JSON.stringify(target.config)) : toEditorConfig({ components: [] });
				config.components = [...new Set([...config.components, ...components])];
				const accept = async (field: string, current: unknown, next: unknown) => {
					if (current == null || current === '' || current === next || !target || (!dirty.value && !target.profileId)) return true;
					try { await ElMessageBox.confirm(field + ' · ' + current + ' → ' + next, label('importTemplate')); return true; }
					catch { return false; }
				};
				if (csharp) {
					if (config.csharp.solution && !matchPath(config.csharp.solution, csharp.solution) &&
						await accept('solution', config.csharp.solution, csharp.solution)) {
						config.csharp.solution = '';
						Object.assign(config.api, emptyHost());
						Object.assign(config.web, emptyHost());
					}
					for (const key of ['api', 'web'] as const) {
						const incoming = template[key];
						const host = config[key];
						if (!incoming || !host.projectFile) continue;
						if (!matchPath(host.projectFile, incoming.projectFile)) {
							if (await accept(key, host.projectFile, incoming.projectFile)) Object.assign(host, emptyHost());
						} else if (host.launchProfile !== incoming.launchProfile && await accept(key, host.launchProfile, incoming.launchProfile)) {
							host.launchProfile = '';
						}
					}
					if (await accept('buildConfig', config.csharp.buildConfig, csharp.buildConfig)) config.csharp.buildConfig = csharp.buildConfig;
					if (csharp.platform && await accept('platform', config.csharp.platform, csharp.platform)) config.csharp.platform = csharp.platform;
				}
				if (web) {
					if (await accept('mode', config.web.mode, web.mode)) config.web.mode = web.mode;
					if (web.account && !config.accounts.some(a => a.alias === web.account?.alias))
						config.accounts.push({ ...emptyAccount(), ...web.account });
					if (web.backendSource && !config.web.backend) config.web.backend = { source: web.backendSource };
				}
				if (pda) {
					if (!target?.config.components.includes('PDA') || config.pda.script !== pda.script && await accept('script', config.pda.script, pda.script)) config.pda.script = '';
					if (await accept('loginFile', config.pda.loginFile, pda.loginFile)) config.pda.loginFile = pda.loginFile;
					if (await accept('homeRoute', config.pda.homeRoute, pda.homeRoute)) config.pda.homeRoute = pda.homeRoute;
					config.pda.backend ??= { source: pda.backendSource };
					for (const account of pda.accounts) if (!config.accounts.some(a => a.alias === account.alias))
						config.accounts.push({ ...emptyAccount(), ...account });
				}
				if (generation !== editorRequest) return;
				clearEditor();
				imported.value = template;
				editor.value = { environment: 1, name: projectName(projectId), ...target, projectId, config };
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
	++publishRequest;
	loadingPublish.value = false;
	publishCandidates.value = [];
	buildEdited.value = false;
	suggestedPaths = undefined;
	choosingAiRoots.value = false;
	cancelDraft();
	archiveIds.value = [];
	comparisons.value = [];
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
	suggestedPaths = undefined;
	publishCandidates.value = [];
	imported.value = undefined;
	editor.value = {
		profileId: profile.profileId, expectedRevision: profile.revision, projectId: profile.projectId,
		environment: profile.environment, name: profile.name, config: toEditorConfig(JSON.parse(JSON.stringify(profile.config))),
	};
	pdaScriptSelected.value = !!profile.config.pda?.script;
	dirty.value = false;
}

function newProfile() {
	clearEditor();
	const projectId = filter.value.projectId;
	editor.value = { projectId, environment: 1, name: projectId ? projectName(projectId) : '', config: toEditorConfig({ components: [] }) };
	dirty.value = false;
}

async function openProfile(profileId: string, isCurrent = () => true) {
	clearEditor();
	const request = editorRequest;
	try {
		const profile = await testEnvironmentDb.get(profileId);
		if (request !== editorRequest || !isCurrent()) return false;
		showProfile(profile);
		const cs = profile.config.csharp;
		if (profile.config.components.some(c => c !== 'PDA' && (!cs?.root || !cs.solution ||
			!profile.config[c === 'WebClient' ? 'web' : 'api']?.projectFile ||
			!profile.config[c === 'WebClient' ? 'web' : 'api']?.launchProfile))) {
			void loadPublishCandidates(true);
		}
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
		const rows = await testEnvironmentDb.list({});
		if (request === listRequest) {
			profiles.value = rows;
			const latest = rows.find(item => item.profileId === runForm.value?.profileId);
			if (runForm.value && (!latest || latest.revision !== runRevision.value)) {
				++checkGeneration;
				runCheck.value = undefined;
			}
		}
		return request === listRequest;
	} catch (error) {
		if (request === listRequest) loadError.value = error instanceof Error ? error.message : label('operationFailed');
		return false;
	} finally {
		if (request === listRequest) loadingProfiles.value = false;
	}
}

const search = ref('');
const projectsLoaded = ref(false);
const byProject = computed(() => {
	const groups = new Map<number, ProfileItem[]>();
	for (const row of profiles.value) {
		const group = groups.get(row.projectId) ?? [];
		group.push(row);
		groups.set(row.projectId, group);
	}
	return groups;
});
const rows = computed(() => byProject.value.get(filter.value.projectId ?? -1) ?? []);
const visibleProjects = computed(() => projects.value.filter(p => [p.name, p.code, p.id].join(' ').toLowerCase().includes(search.value.trim().toLowerCase())));
const orphans = computed(() => projectsLoaded.value && !loadError.value ? profiles.value.filter(p => !projects.value.some(item => item.id === p.projectId)) : []);
const comparisons = ref<ProfileDetail[]>([]);
const archiveIds = ref<string[]>([]);
const dirty = ref(false);
watch([editor, accountPasswords], () => { dirty.value = !!editor.value; }, { deep: true, flush: 'sync' });

function projectStatus(id: number) {
	const records = byProject.value.get(id) ?? [];
	const run = activeRuns.value.find(item => records.some(row => row.profileId === item.profileId));
	if (run) return 'statuses.' + run.status;
	return !records.length ? 'unset' : records.length > 1 ? 'organize' : records[0].missingFields.length ? 'incomplete' : 'configuredProject';
}

async function confirmSwitch() {
	try {
		await ElMessageBox.confirm(label('unsaved'), label('projectSettings'), {
			confirmButtonText: label('discardSwitch'), cancelButtonText: label('keepEditing'), type: 'warning',
		});
		return true;
	} catch { return false; }
}

async function selectProject(id: number) {
	if (busy.value || loadError.value || (dirty.value && !(await confirmSwitch()))) return;
	clearEditor();
	++prepareGeneration;
	filter.value.projectId = id;
	runForm.value = undefined;
	runError.value = '';
	if (rows.value.length === 1) await prepareStart(rows.value[0].profileId);
	else if (!rows.value.length && !route.query.draftRequest) void loadPublishCandidates(true);
}

async function startScan() {
	newProfile();
	if (!editor.value) return;
	editor.value.config.components = [...components];
	await chooseDirectory('csharp');
	await scanCsharp(true);
}

async function reloadPage() {
	await initializePage();
	if (!dirty.value && filter.value.projectId) await selectProject(filter.value.projectId);
}

async function selectPrimary(row: ProfileItem) {
	if (dirty.value && !(await confirmSwitch())) return;
	if (!(await openProfile(row.profileId))) return;
	const epoch = editorRequest;
	try {
		const details = await Promise.all(rows.value.map(r => testEnvironmentDb.get(r.profileId)));
		if (epoch === editorRequest) {
			if (details.find(item => item.profileId === row.profileId)?.revision !== editor.value?.expectedRevision)
				throw new Error(label('revisionChanged'));
			comparisons.value = details;
		}
	} catch (error) { showError(error); }
}

function compareSettings(other: ProfileDetail) {
	const config = editor.value?.config;
	if (!config) return '';
	const safe = (obj: unknown) => JSON.stringify(obj, (key, value) => ['credentialRef', 'identityEvidence'].includes(key) ? undefined : value);
	const target = toEditorConfig(other.config);
	return (Object.keys(target) as (keyof EditorConfig)[]).filter(key => safe(config[key]) !== safe(target[key]))
		.map(key => key + ' · ' + (safe(config[key]) ?? '—') + ' ↔ ' + (safe(target[key]) ?? '—')).join('\n');
}

async function rebind(row: ProfileItem) {
	const projectId = filter.value.projectId;
	if (!projectId || busy.value || !orphans.value.includes(row)) return;
	busy.value = true;
	try {
		if (rows.value.length) {
			const { template } = await testEnvironmentDb.previewProfile(row.profileId);
			const targets = await Promise.all(rows.value.map(item => testEnvironmentDb.previewProfile(item.profileId)));
			await ElMessageBox.confirm(h('pre', { style: 'max-height:50vh;overflow:auto' },
				JSON.stringify([template, ...targets.map(t => t.template)], null, 2)), label('reviewTemplate'));
			return;
		}
		if (dirty.value && !(await confirmSwitch())) return;
		const { profileId, revision, environment, name, config } = await testEnvironmentDb.get(row.profileId);
		await ElMessageBox.confirm([row.name, '→', projectName(projectId), config.csharp?.root, config.pda?.root, label('clearBindings')].join(' '), label('rebind'));
		const saved = await testEnvironmentDb.save({ draft: { profileId, expectedRevision: revision, projectId, environment, name, config },
			rebindFromProjectId: row.projectId, secrets: [] });
		clearEditor();
		showProfile(saved);
		await refreshProfiles();
		await prepareStart(profileId);
	} catch (error) { if (error !== 'cancel' && error !== 'close') showError(error); }
	finally { busy.value = false; }
}

async function removeAccount(index: number) {
	try { await ElMessageBox.confirm(label('removeAccount'), label('projectAccounts')); } catch { return; }
	editor.value?.config.accounts.splice(index, 1);
	accountPasswords.value.splice(index, 1);
}

function toggleLocalApi(enabled: boolean | string | number) {
	if (editor.value) editor.value.config.existingLocalApi = enabled ? { url: '', evidenceSource: { kind: 'localConfig', path: '' } } : undefined;
}

async function saveProfile(checkAfter = false) {
	const current = editor.value;
	if (!current || busy.value) return;
	busy.value = true;
	const request = editorRequest;
	try {
		if (!current.projectId || !current.name.trim()) throw new Error(label('profileRequired'));
		const { components: enabled, csharp, web, api, pda, database } = current.config;
		const config: ProfileConfig = { components: enabled, database: databaseForSave(database), existingLocalApi: current.config.existingLocalApi };
		const original = runForm.value?.profileId === current.profileId ? runConfig.value : comparisons.value.find(item => item.profileId === current.profileId)?.config;
		const removed = original?.components.filter(component => !enabled.includes(component)) ?? [];
		if (removed.length || archiveIds.value.length) {
			try { await ElMessageBox.confirm([...removed, ...archiveIds.value].join(', '), label('confirmRemoval')); }
			catch { return; }
		}
		const secrets: SecretChange[] = [];
		if (hasCsharp.value) config.csharp = { ...csharp, platform: csharp.platform || undefined };
		if (enabled.includes('WebApiHost')) config.api = api;
		if (enabled.includes('WebClient')) config.web = { ...web, autoLogin: true, account: undefined };
		if (enabled.includes('PDA')) config.pda = { ...pda, accounts: [], script: pda.script || '' };
		// Keep saved aliases stable for existing MCP clients. New accounts use the username.
		const aliases = new Set(current.config.accounts.map(a => a.alias.trim()).filter(Boolean));
		const identities = new Set<string>();
		config.accounts = current.config.accounts.map((account, index) => {
			const username = account.username.trim();
			const expectedOrg = account.expectedOrg.trim();
			const password = accountPasswords.value[index];
			const previous = original?.accounts?.find(a => a.alias === account.alias);
			const changed = previous && (previous.username !== username || previous.expectedOrg !== expectedOrg);
			if ((password || !account.alias) && (!username || !expectedOrg)) throw new Error(label('accountHelp'));
			if (!password && (!account.alias || changed && account.credentialRef)) throw new Error(label('accountPasswordRequired'));
			const key = JSON.stringify([username, expectedOrg]);
			if (username && identities.has(key) && (!previous || changed)) throw new Error(label('uniqueAlias'));
			if (username) identities.add(key);
			let alias = account.alias.trim();
			if (!alias) {
				alias = aliases.has(username) ? username + '@' + expectedOrg : username;
				if (aliases.has(alias)) throw new Error(label('uniqueAlias'));
				aliases.add(alias);
			}
			if (password) secrets.push({ scope: 'project', alias, password });
			return { alias, username, expectedOrg };
		});
		const draft: ProfileDraft = { ...current, projectId: current.projectId, name: current.name.trim(), config };
		const consolidate = archiveIds.value.length ? {
			records: comparisons.value.map(({ profileId, revision }) => ({ profileId, revision })), archiveIds: [...archiveIds.value],
		} : undefined;
		const result = await testEnvironmentDb.save({ draft, secrets, consolidate });
		if (request !== editorRequest) return;
		clearSecrets();
		showProfile(result);
		archiveIds.value = [];
		comparisons.value = [];
		await refreshProfiles();
		ElMessage.success(label('saved'));
		if (rows.value.length > 1) { clearEditor(); return; }
		await prepareStart(result.profileId, result, !checkAfter);
		if (checkAfter) {
			await nextTick();
			if (dependencyError.value) return ElMessage.warning(dependencyError.value);
			await checkRun(false);
			if (!runCheck.value?.canStart) ElMessage.warning(label('savedFailed'));
		}
	} catch (error) {
		showError(error);
	} finally {
		if (request === editorRequest && accountPasswords.value.length) clearSecrets();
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
		if (current === editor.value) { clearEditor(); runForm.value = undefined; }
		await refreshProfiles();
		ElMessage.success(label('archived'));
	} catch (error) {
		showError(error);
	} finally {
		busy.value = false;
	}
}

async function chooseSolution() {
	const current = editor.value;
	if (!current) return;
	try {
		const file = await open({ multiple: false, filters: [{ name: 'Solution', extensions: ['sln'] }] });
		if (!file || current !== editor.value) return;
		const index = Math.max(file.lastIndexOf('/'), file.lastIndexOf('\\'));
		if (current.config.csharp.solution && !(await confirmSwitch())) return;
		if (current !== editor.value) return;
		resetCsharp();
		current.config.csharp.root = file.slice(0, index === 2 ? 3 : index);
		current.config.csharp.solution = file.slice(index + 1);
		await scanCsharp(true);
	} catch (error) { showError(error); }
}

async function chooseDirectory(scope: 'csharp' | 'pda') {
	const current = editor.value;
	if (!current) return;
	try {
		const dir = await open({ multiple: false, directory: true });
		if (!dir || current !== editor.value) return;
		if (current.config[scope].root && current.config[scope].root !== dir && !(await confirmSwitch())) return;
		if (current !== editor.value || current.config[scope].root === dir) return;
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
	++csharpRequest;
	csharpScan.value = undefined;
	resetHostChoices();
	void scanCsharp();
}

function rescanCsharpSelection() {
	if (editor.value?.config.csharp.solution && csharpScan.value) void scanCsharp();
}

function applyHostCandidate(choice: HostChoice, hosts: ScannedHost[]) {
	if (!choice.projectFile && hosts.length === 1) choice.projectFile = hosts[0].projectFile;
	const launches = hosts.find((host) => matchPath(host.projectFile, choice.projectFile))?.launch ?? [];
	const candidates = launches.filter(item => item.aspnetcoreEnvironment === (choice.expectedEnvironment || 'Development'));
	if (!choice.launchProfile && candidates.length === 1) choice.launchProfile = candidates[0].name;
}

function setHost(choice: HostChoice, value: HostChoice) {
	if (value.projectFile && value.projectFile !== choice.projectFile) applyHostCandidate(value, hosts.value);
	Object.assign(choice, value);
}

function matchPath(a: string, b: string) {
	return a.replaceAll('\\', '/').toLowerCase() === b.replaceAll('\\', '/').toLowerCase();
}

function matchTemplateHost(choice: HostChoice, hosts: ScannedHost[], target?: ProfileTemplate['api']) {
	if (!target || choice.projectFile && (choice.launchProfile || !matchPath(choice.projectFile, target.projectFile))) return;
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
		if (request !== csharpRequest || current !== editor.value || current.config.csharp.root !== root || current.config.csharp.solution !== solution || current.config.csharp.platform !== platform || current.config.csharp.buildConfig !== buildConfig) return;
		scanningCsharp.value = false;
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
			matchTemplateHost(current.config.web, hosts.value, template.web);
			matchTemplateHost(current.config.api, hosts.value, template.api);
			return;
		}
		if (!solution) {
			if (result.solutions.length !== 1) return;
			current.config.csharp.solution = result.solutions[0];
		}
		for (const component of current.config.components) {
			if (component === 'PDA') continue;
			const choice = component === 'WebClient' ? current.config.web : current.config.api;
			const candidates = matchingHosts(component);
			if (probePowerShell && candidates.length === 1 && choice.projectFile && !matchPath(choice.projectFile, candidates[0].projectFile)) {
				try {
					await ElMessageBox.confirm(choice.projectFile + ' → ' + candidates[0].projectFile, label('replaceValue'));
					if (request !== csharpRequest || current !== editor.value) return;
					Object.assign(choice, emptyHost());
				} catch { continue; }
			}
			if (request !== csharpRequest || current !== editor.value) return;
			applyHostCandidate(choice, candidates);
			if (probePowerShell && choice.launchProfile) {
				const suggestion = { ...choice, launchProfile: '' };
				applyHostCandidate(suggestion, candidates);
				if (suggestion.launchProfile && suggestion.launchProfile !== choice.launchProfile) {
					try {
						await ElMessageBox.confirm(choice.launchProfile + ' → ' + suggestion.launchProfile, label('replaceValue'));
						if (request !== csharpRequest || current !== editor.value) return;
						choice.launchProfile = suggestion.launchProfile;
					} catch { continue; }
				}
			}
		}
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
		if (result.scripts.includes('dev') && current.config.pda.script !== 'dev') {
			if (current.config.pda.script) {
				try { await ElMessageBox.confirm(current.config.pda.script + ' → dev', label('replaceValue')); }
				catch { return; }
			}
			if (request === pdaRequest && current === editor.value) current.config.pda.script = 'dev';
		}
		pdaScriptSelected.value = current.config.pda.script === 'dev' && result.scripts.includes('dev');
	} catch (error) {
		if (request === pdaRequest) showError(error);
	} finally {
		if (request === pdaRequest) scanningPda.value = false;
	}
}

function applyPublishCandidate(item: PublishCandidate, automatic = false) {
	const current = editor.value;
	if (!current || imported.value || !publishCandidates.value.includes(item)) return;
	const { csharp, web, api } = current.config;
	const wasDirty = dirty.value;
	if (suggestedPaths && suggestedPaths === pathSelection(current.config) && !automatic && !matchPath(csharp.solution, item.solution)) {
		clearSuggestedPaths(current.config);
	}
	const same = (a: string, b: string) => !a || matchPath(a.replace(/[\\/]+$/, ''), b);
	if (!same(csharp.root, item.root) || !same(csharp.solution, item.solution) ||
		(item.web && !same(web.projectFile, item.web)) || (item.api && !same(api.projectFile, item.api))) {
		if (!automatic) ElMessage.warning(label('publishConflict'));
		return;
	}
	const blank = !csharp.root && !csharp.solution && !csharp.platform && !web.projectFile && !web.launchProfile && !api.projectFile && !api.launchProfile;
	++csharpRequest;
	scanningCsharp.value = false;
	csharp.root ||= item.root;
	csharp.solution ||= item.solution;
	if (!csharp.buildConfig || (blank && !current.profileId && !buildEdited.value)) csharp.buildConfig = item.buildConfig;
	csharpScan.value = item.scan;
	const enableDiscovered = !current.profileId && blank && !current.config.components.length;
	for (const [component, file, choice] of [
		['WebClient', item.web, web], ['WebApiHost', item.api, api],
	] as const) {
		if (!file) continue;
		if (enableDiscovered) current.config.components.push(component);
		if (!current.config.components.includes(component)) continue;
		choice.projectFile ||= file;
		applyHostCandidate(choice, item.scan.hosts.filter(host => matchPath(host.projectFile, file)));
	}
	if (blank && !current.profileId && !buildEdited.value) {
		if (!csharp.platform && platformOptions.value.length === 1) csharp.platform = platformOptions.value[0];
		suggestedPaths = pathSelection(current.config);
	}
	if (automatic && !current.profileId && !wasDirty) dirty.value = false;
}

async function loadPublishCandidates(automatic = false) {
	const current = editor.value;
	const projectId = current?.projectId ?? filter.value.projectId;
	if (!projectId || imported.value || (current && current.projectId !== filter.value.projectId)) return;
	const environment = current?.environment ?? 1;
	const request = ++publishRequest;
	const epoch = editorRequest;
	loadingPublish.value = true;
	const valid = () => request === publishRequest && epoch === editorRequest && current === editor.value &&
		projectId === filter.value.projectId && !disposed && !busy.value && !draftPreview.value && !waitingForDraft.value;
	try {
		const candidates = await testEnvironmentDb.publishCandidates(projectId, environment);
		if (!valid()) return;
		if (!candidates.length) {
			publishCandidates.value = [];
			if (!automatic) ElMessage.info(label('noPublishCandidates'));
			return;
		}
		if (!current) {
			if (rows.value.length) return;
			newProfile();
		}
		publishCandidates.value = candidates;
		const config = editor.value!.config;
		const matches = candidates.filter(item => (!config.csharp.root || matchPath(config.csharp.root, item.root)) &&
			(!config.csharp.solution || matchPath(config.csharp.solution, item.solution)));
		if (matches.length === 1) applyPublishCandidate(matches[0], automatic);
		else if (!matches.length && !automatic) ElMessage.warning(label('publishConflict'));
	} catch (error) {
		if (valid() && !automatic) showError(error);
	} finally {
		if (request === publishRequest) loadingPublish.value = false;
	}
}

type MainDatabase = NonNullable<ProfileConfig['database']>;
type DatabaseMapping = MainDatabase | NonNullable<MainDatabase['aliasTargets']>[number];
type Catalog = { loading: boolean; projects: DatabaseProject[]; error?: string };
const catalogs = ref<Record<string, Catalog>>({});
const databaseMappings = computed<DatabaseMapping[]>(() => {
	const main = editor.value?.config.database;
	return main ? [main, ...(main.aliasTargets ?? [])] : [];
});
const databaseConnectorId = (mapping: DatabaseMapping) => mapping.connectorId || editor.value?.config.database?.connectorId || '';
const catalogFor = (mapping: DatabaseMapping) => catalogs.value[databaseConnectorId(mapping)];
const selectedDatabase = (mapping: DatabaseMapping) => catalogFor(mapping)?.projects.find(p => p.name === mapping.project);
const supportedDatabase = (type: string) => ['SqlServer', 'Oracle'].includes(type);
const displayDatabaseType = (type?: string) => type === 'SqlServer' ? 'SQL Server' : type || '—';

function selectDatabaseProject(mapping: DatabaseMapping, name?: string) {
	mapping.project = name || '';
	mapping.databaseType = selectedDatabase(mapping)?.databaseType || '';
}

function selectDatabaseConnector(mapping: DatabaseMapping, id?: string) {
	if (mapping.connectorId === id) return;
	mapping.connectorId = id || '';
	selectDatabaseProject(mapping);
	if (!('alias' in mapping)) {
		for (const item of mapping.aliasTargets ?? []) {
			if (!item.connectorId) selectDatabaseProject(item);
		}
	}
}

let catalogGeneration = 0;
async function refreshDatabaseProjects() {
	const generation = ++catalogGeneration;
	const current = editor.value;
	const main = current?.config.database;
	catalogs.value = {};
	if (!main || !current) return;
	const ids = [...new Set(databaseMappings.value.map(databaseConnectorId).filter(Boolean))];
	await Promise.all(ids.map(async id => {
		catalogs.value[id] = { loading: true, projects: [] };
		try {
			const rows = await testEnvironmentDb.databaseProjects(id);
			if (generation !== catalogGeneration || current !== editor.value || main !== current.config.database || disposed) return;
			const projects = rows.filter(p => p.environment === '测试');
			catalogs.value[id] = { loading: false, projects, error: projects.length ? undefined : label('noTestProjects') };
			if (!main.project && main.connectorId === id && current.projectId) {
				const matches = projects.filter(p => supportedDatabase(p.databaseType) && p.name === projectName(current.projectId!));
				if (matches.length === 1) selectDatabaseProject(main, matches[0].name);
			}
		} catch (error) {
			if (generation === catalogGeneration && !disposed) catalogs.value[id] = { loading: false, projects: [], error: runErrorText(error) };
		}
	}));
}

watch([
	() => editor.value?.config.database,
	() => [...new Set(databaseMappings.value.map(databaseConnectorId))].sort().join(','),
	() => databaseConnectors.value.map(item => item.id + ':' + item.version).join(','),
], () => void refreshDatabaseProjects());

function databaseForSave(main?: MainDatabase): MainDatabase | undefined {
	if (!main) return;
	if (main.environment !== '测试') throw new Error(label('testDatabaseOnly'));
	const resolve = (mapping: DatabaseMapping) => {
		const project = selectedDatabase(mapping);
		if (!project || !supportedDatabase(project.databaseType)) {
			throw new Error(('alias' in mapping ? mapping.alias : label('primaryDatabase')) + ' · ' +
				(catalogFor(mapping)?.error || label('missingDatabaseProject')));
		}
		return project.databaseType;
	};
	const seen = new Set<string>();
	return { ...main, databaseType: resolve(main), aliasTargets: main.aliasTargets?.map(item => {
		const alias = item.alias.trim();
		if (!alias || seen.has(alias.toLowerCase())) throw new Error(label('uniqueDatabaseAlias'));
		seen.add(alias.toLowerCase());
		return { ...item, alias, connectorId: item.connectorId || undefined, databaseType: resolve(item) };
	}) };
}

function toggleDatabase(enabled: boolean | string | number) {
	if (!editor.value) return;
	editor.value.config.database = enabled ? { connectorId: databaseConnectors.value.length === 1 ? databaseConnectors.value[0].id : '', project: '', environment: '测试', databaseType: '' } : undefined;
}

function updateConnector(item: ConnectorItem) {
	connectors.value = [...connectors.value.filter((existing) => existing.id !== item.id), item];
	ElMessage.success(label('saved'));
}

async function initializePage() {
	void updateRuns();
	projectsLoaded.value = false;
	try {
		await db();
		const result = await useProjectDb().getProjectList({ maxResultCount: Number.MAX_SAFE_INTEGER, skipCount: 0, code: null, name: null, sorting: null });
		if (result.code !== 0) throw new Error(label('operationFailed'));
		if (disposed) return;
		projects.value = result.data.data.filter((item) => item.id !== null);
		projectsLoaded.value = true;
		if (!projects.value.some(p => p.id === filter.value.projectId)) filter.value.projectId = (projects.value.find(p => p.isDefault) ?? projects.value[0])?.id ?? undefined;
	} catch {
		projects.value = [];
		loadError.value = label('projectsUnavailable');
		return;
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

watch(() => route.path, path => {
	if (path !== '/testEnvironment') {
		++checkGeneration;
		++prepareGeneration;
		++detailGeneration;
		runCheck.value = undefined;
	}
});
const pageReady = initializePage().then(async () => {
	if (route.query.openRequest) return;
	if (filter.value.projectId && !editor.value && !runForm.value) await selectProject(filter.value.projectId);
});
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
	if (!isCurrent() || dirty.value || busy.value || !projectsLoaded.value || loadError.value) return acknowledge(false);
	let opened: boolean;
	if (typeof profileId === 'string') {
		opened = await openProfile(profileId, isCurrent);
		if (opened && editor.value?.projectId) {
			filter.value.projectId = editor.value.projectId;
			runForm.value = undefined;
			await prepareStart(profileId);
		}
	} else {
		clearEditor();
		opened = await refreshProfiles();
	}
	await nextTick();
	acknowledge(opened && isCurrent());
}, { immediate: true });
type Suggestion = { key: string; before: string; value: string; unsupported?: boolean };
type Preview = {
	draftId: string; draft: ProjectDraft; original?: ProfileDetail; base: EditorConfig;
	fields: Suggestion[]; selected: string[]; confirmed: boolean;
};
const choosingAiRoots = ref(false);
const draftPreview = shallowRef<Preview>();

function beginIdentification() {
	newProfile();
	choosingAiRoots.value = true;
}

function suggestionLabel(key: string) {
	const [group, field] = key.split('.');
	if (!field) return label(group);
	if (field === 'root') return label(group + 'Root');
	if (field === 'platform') return label('solutionPlatform');
	if (field === 'script') return label('pdaScript');
	return (group === 'web' ? 'Web · ' : group === 'api' ? 'API · ' : '') + label(field);
}

const waitingForDraft = shallowRef<{ correlationId: string; roots: DraftRoots }>();
const applyingDraft = ref(false);
let deliveryGeneration = 0;

function cancelDraft() {
	++deliveryGeneration;
	waitingForDraft.value = undefined;
	draftPreview.value = undefined;
}
watch([editor, accountPasswords, archiveIds, () => filter.value.projectId], cancelDraft, { deep: true, flush: 'sync' });
onUnmounted(cancelDraft);

function editorRoots(config: EditorConfig): DraftRoots {
	return { csharp: config.csharp.root || undefined, pda: config.pda.root || undefined };
}

async function copyIdentification() {
	const current = editor.value;
	if (!current?.projectId) return;
	const roots = editorRoots(current.config);
	if (!roots.csharp && !roots.pda) return ElMessage.warning(label('aiNeedsRoot'));
	cancelDraft();
	const generation = deliveryGeneration;
	try {
		await ElMessageBox.confirm(Object.values(roots).filter(Boolean).join('\n'), label('aiShare'));
		if (generation !== deliveryGeneration) return;
		const correlationId = crypto.randomUUID();
		const parameters = { correlationId, projectId: current.projectId, roots, profileId: current.profileId, expectedRevision: current.expectedRevision };
		await navigator.clipboard.writeText(label('aiPrompt') + ' ' + JSON.stringify(parameters));
		if (generation === deliveryGeneration) waitingForDraft.value = { correlationId, roots };
	} catch (error) {
		if (error !== 'cancel' && error !== 'close') ElMessage.error(label('operationFailed'));
	}
}

async function sameDraftRevision(draft: ProjectDraft) {
	const records = await testEnvironmentDb.list({ projectId: draft.projectId });
	return draft.profileId
		? records.some(row => row.projectId === draft.projectId && row.profileId === draft.profileId && row.revision === draft.expectedRevision)
		: !records.length && draft.expectedRevision === undefined;
}

function suggestionFields(draft: ProjectDraft, base: EditorConfig) {
	const fields: Suggestion[] = [];
	const add = (key: string, before: string | undefined, value?: string, unsupported = false) => {
		if (value) fields.push({ key, before: before ?? '', value, unsupported });
	};
	const s = draft.suggestions;
	add('components', base.components.join(', '), s.components?.join(', '));
	add('csharp.root', base.csharp.root, draft.roots?.csharp);
	for (const key of ['solution', 'buildConfig', 'platform'] as const) add('csharp.' + key, base.csharp[key], s[key]);
	for (const host of ['api', 'web'] as const) {
		for (const key of ['projectFile', 'launchProfile'] as const) add(host + '.' + key, base[host][key], s[host]?.[key]);
	}
	add('web.mode', base.web.mode, s.web?.mode);
	add('pda.root', base.pda.root, draft.roots?.pda);
	add('pda.script', base.pda.script, s.pda?.script);
	add('pda.loginFile', base.pda.loginFile, s.pda?.loginFile, s.pda?.loginFile !== 'src/assets/js/devLogin.js');
	add('pda.homeRoute', base.pda.homeRoute, s.pda?.homeRoute, s.pda?.homeRoute !== '/#/home/homepage');
	return fields;
}

async function receiveProjectDraft(draftId: string): Promise<boolean> {
	const generation = ++deliveryGeneration;
	draftPreview.value = undefined;
	try {
		const draft = await testEnvironmentDb.takeProjectDraft(draftId);
		if (generation !== deliveryGeneration || draft.draftId !== draftId || !projectsLoaded.value || loadError.value ||
			!projects.value.some(p => p.id === draft.projectId) || busy.value) return false;
		const current = editor.value;
		const same = current && current.projectId === draft.projectId && current.profileId === draft.profileId &&
			current.expectedRevision === draft.expectedRevision;
		if (!same && (dirty.value || archiveIds.value.length > 0)) return false;
		if (draft.correlationId) {
			const waiting = waitingForDraft.value;
			if (!same || !waiting || draft.correlationId !== waiting.correlationId ||
				(['csharp', 'pda'] as const).some(k => !matchPath(waiting.roots[k] ?? '', draft.roots?.[k] ?? ''))) return false;
			waitingForDraft.value = undefined;
		}
		if (!await sameDraftRevision(draft)) return false;
		const original = !same && draft.profileId ? await testEnvironmentDb.get(draft.profileId) : undefined;
		if (generation !== deliveryGeneration || busy.value || (original && (original.revision !== draft.expectedRevision ||
			original.projectId !== draft.projectId || original.profileId !== draft.profileId))) return false;
		const base = same ? current.config : toEditorConfig(original?.config ?? { components: [] });
		const fields = suggestionFields(draft, base);
		draftPreview.value = { draftId, draft, original, base, fields, selected: [], confirmed: false };
		await nextTick();
		return generation === deliveryGeneration && draftPreview.value?.draftId === draftId;
	} catch { return false; }
}

function selectSuggestion(field: Suggestion, checked: boolean) {
	const preview = draftPreview.value;
	if (!preview || field.unsupported) return;
	const selected = preview.selected.filter(k => k !== field.key);
	if (checked) selected.push(field.key);
	draftPreview.value = { ...preview, selected, confirmed: false };
}

function confirmDraftRoots(confirmed: boolean) {
	if (draftPreview.value) draftPreview.value = { ...draftPreview.value, confirmed };
}
const draftScanRoots = computed(() => {
	const preview = draftPreview.value;
	if (!preview) return '';
	const config = mergeSuggestions(preview);
	return [
		preview.selected.some(k => /^(csharp|api|web)\./.test(k)) && config.csharp.root,
		preview.selected.some(k => k.startsWith('pda.')) && config.pda.root,
	].filter(Boolean).join(' · ');
});

function mergeSuggestions(preview: Preview) {
	const { base, draft, selected } = preview;
	const s = draft.suggestions;
	const config: EditorConfig = { ...base, csharp: { ...base.csharp }, api: { ...base.api }, web: { ...base.web }, pda: { ...base.pda } };
	if (selected.includes('components')) config.components = Array.from(new Set([...base.components, ...(s.components ?? [])]));
	if (selected.includes('csharp.root')) config.csharp.root = draft.roots!.csharp!;
	for (const key of ['solution', 'buildConfig', 'platform'] as const) {
		if (selected.includes('csharp.' + key)) config.csharp[key] = s[key]!;
	}
	for (const host of ['api', 'web'] as const) {
		for (const key of ['projectFile', 'launchProfile'] as const) {
			if (selected.includes(host + '.' + key)) config[host][key] = s[host]![key]!;
		}
	}
	if (selected.includes('web.mode')) config.web.mode = s.web!.mode!;
	if (selected.includes('pda.root')) config.pda.root = draft.roots!.pda!;
	for (const key of ['script', 'loginFile', 'homeRoute'] as const) {
		if (selected.includes('pda.' + key)) config.pda[key] = s.pda![key]!;
	}
	return config;
}

function validateDraftHosts(config: EditorConfig, scan: ScanResult) {
	const { solution, buildConfig, platform } = config.csharp;
	if (scan.solutions.filter(path => matchPath(path, solution)).length !== 1) return false;
	let matched = false;
	for (const choice of [config.web, config.api]) {
		if (!choice.projectFile && !choice.launchProfile) continue;
		const hosts = scan.hosts.filter(host => matchPath(host.projectFile, choice.projectFile));
		if (hosts.length !== 1) return false;
		const [host] = hosts;
		if (choice.launchProfile && host.launch.filter(l => l.name === choice.launchProfile &&
			l.aspnetcoreEnvironment === (choice.expectedEnvironment || 'Development')).length !== 1) return false;
		const mappings = host.platformMappings.filter(m => m.solutionConfig.toLowerCase() === buildConfig.toLowerCase() &&
			(!platform || m.solutionPlatform.toLowerCase() === platform.toLowerCase()));
		if (!mappings.length || (platform && mappings.length !== 1)) return false;
		matched = true;
	}
	return matched || scan.hosts.some(host => host.platformMappings.some(m =>
		m.solutionConfig.toLowerCase() === buildConfig.toLowerCase() &&
		(!platform || m.solutionPlatform.toLowerCase() === platform.toLowerCase())));
}

async function applyProjectDraft() {
	const preview = draftPreview.value;
	if (route.query.draftRequest || !preview?.confirmed || applyingDraft.value || !preview.selected.length || busy.value) return;
	applyingDraft.value = true;
	const { draft, selected, original } = preview;
	const config = mergeSuggestions(preview);
	const valid = () => preview === draftPreview.value && !busy.value && !disposed;
	try {
		let cs: ScanResult | undefined;
		let pda: ScanResult | undefined;
		if (selected.some(k => /^(csharp|api|web)\./.test(k))) {
			const { root, solution, buildConfig, platform } = config.csharp;
			if (!root || !solution || !buildConfig) return ElMessage.warning(label('aiMismatch'));
			cs = await testEnvironmentDb.scan({ csharpRoot: root, solution, buildConfig, platform, probePowerShell: false });
			if (!valid()) return;
			if (!validateDraftHosts(config, cs)) return ElMessage.warning(label('aiMismatch'));
		}
		if (selected.some(k => k.startsWith('pda.'))) {
			if (!config.pda.root || config.pda.script !== 'dev') return ElMessage.warning(label('aiMismatch'));
			pda = await testEnvironmentDb.scan({ pdaRoot: config.pda.root, probePowerShell: false });
			if (!valid()) return;
			if (pda.scripts.filter(s => s === 'dev').length !== 1) return ElMessage.warning(label('aiMismatch'));
		}
		if (!await sameDraftRevision(draft)) {
			if (valid()) { cancelDraft(); ElMessage.warning(label('revisionChanged')); }
			return;
		}
		if (!valid()) return;
		cancelDraft();
		choosingAiRoots.value = false;
		if (editor.value?.projectId !== draft.projectId || editor.value.profileId !== draft.profileId) {
			clearEditor();
			++prepareGeneration;
			runForm.value = undefined;
			filter.value.projectId = draft.projectId;
			if (original) showProfile(original);
			else newProfile();
		}
		if (!editor.value) return;
		if (cs) { ++csharpRequest; scanningCsharp.value = false; csharpScan.value = cs; }
		if (pda) { ++pdaRequest; scanningPda.value = false; pdaScan.value = pda; pdaScriptSelected.value = true; }
		editor.value.config = config;
		dirty.value = true;
	} catch {
		if (valid()) ElMessage.warning(label('aiMismatch'));
	} finally { applyingDraft.value = false; }
}

watch(() => [route.query.draftRequest, route.query.draftId], async ([requestId, draftId], _, onCleanup) => {
	if (route.path !== '/testEnvironment' || typeof requestId !== 'string' || typeof draftId !== 'string') return;
	let stale = false;
	onCleanup(() => { stale = true; });
	await pageReady;
	const current = () => !stale && !disposed && route.query.draftRequest === requestId && route.query.draftId === draftId;
	const success = current() && await receiveProjectDraft(draftId) && current();
	let accepted = false;
	try {
		const result = await cmdInvoke<boolean>('mcp_action_result', {
			requestId, success, message: success ? '' : label('operationFailed'), code: null,
		});
		accepted = success && current() && result.code === 0 && result.data === true;
	} catch { accepted = false; } finally {
		if (!accepted && draftPreview.value?.draftId === draftId) cancelDraft();
		if (current()) {
			const { draftRequest, draftId: consumed, ...query } = route.query;
			await router.replace({ query });
		}
	}
}, { immediate: true });

</script>

<style scoped>
.ai-preview :deep(.el-checkbox) { white-space: normal; height: auto; min-height: 32px; max-width: 100%; overflow-wrap: anywhere; }
.ai-preview :deep(.el-checkbox__label) { min-width: 0; }
.project-layout { display: grid; grid-template-columns: minmax(175px, 23%) minmax(0, 1fr); align-items: start; gap: 18px; }
.project-layout aside { position: sticky; top: 0; max-height: 72vh; overflow: auto; }
.project-layout main > * { margin-bottom: 12px; }
.project-layout pre { max-height: 150px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; }
.project-row { display: flex; width: 100%; text-align: left; justify-content: space-between; gap: 8px; padding: 12px 8px; border: 0; border-radius: 6px; background: transparent; color: var(--el-text-color-primary); cursor: pointer; overflow-wrap: anywhere; }
.project-row small { flex: none; }
.project-row:hover, .project-row[aria-pressed=true] { background: var(--el-color-primary-light-9); color: var(--el-color-primary); }
@media (max-width: 760px) { .project-layout { grid-template-columns: minmax(0, 1fr); } .project-layout aside { position: static; max-height: 180px; } }
.test-environment { width: 100%; gap: 12px; overflow: auto; container-type: inline-size; }
.main-toolbar .toolbar-menu { display: none; }
.test-environment-toolbar > .el-button + .el-button { margin-left: 0; }
@container (max-width: 980px) {
	.main-toolbar .toolbar-menu { display: inline-flex; }
	.main-toolbar > .el-button { display: none; }
}
@container (max-width: 760px) {
	.project-layout { grid-template-columns: minmax(0, 1fr); }
	.project-layout aside { position: static; max-height: 180px; }
}
.test-environment > :deep(.el-table), .test-environment > :deep(.el-alert) { flex: none; }
.test-environment-toolbar { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
.test-environment-toolbar h2 { margin: 0; margin-right: auto; }
.test-endpoint-error { color: var(--el-color-danger); }
.test-environment-toolbar :deep(.el-select) { width: 220px; }
.test-environment-actions { margin-left: auto; display: flex; flex-wrap: nowrap; gap: 8px; max-width: 100%; }
.test-environment-actions :deep(.el-button + .el-button) { margin-left: 0; }
.test-environment-editor { flex: none; }
.editor-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 0 12px; }
.scan-fields { margin-top: 12px; }
.project-layout main { min-width: 0; container-type: inline-size; }
.run-start-form { padding: 16px 18px; border: 1px solid var(--el-border-color-light); background: var(--el-bg-color); border-radius: 6px; }
.run-start-form h3 { margin: 0 0 14px; font-size: 16px; }
.run-start-form :deep(.el-form-item) { margin-bottom: 12px; min-width: 0; }
.run-start-form :deep(.el-form-item__label) { margin-bottom: 4px; }
.run-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(190px, 1fr)); gap: 0 16px; }
.run-grid:has(> :only-child) { grid-template-columns: minmax(0, 320px); }
.run-notice, .account-header, .run-actions { display: flex; align-items: center; gap: 10px; justify-content: space-between; }
.run-notice { padding: 8px 12px; border-radius: 4px; background: var(--el-color-warning-light-9); color: var(--el-text-color-primary); }
.run-notice span { min-width: 0; overflow-wrap: anywhere; }
.run-notice .el-button, .account-header .el-button { flex-shrink: 0; }
.run-actions { justify-content: flex-end; margin-top: 12px; }
.run-actions :deep(.el-button + .el-button) { margin-left: 0; }
.database-row { display: grid; grid-template-columns: minmax(0, 1.2fr) minmax(0, 1.2fr) minmax(0, 1.2fr) auto auto auto; align-items: end; gap: 12px; margin-bottom: 16px; }
.database-row :deep(.el-form-item) { min-width: 0; margin-bottom: 0; }
.database-row > small { grid-column: 1 / -1; color: var(--el-color-danger); overflow-wrap: anywhere; }
.database-row > .el-button { height: 32px; }
@container (max-width: 880px) { .database-row { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
@container (max-width: 550px) { .database-row { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
.project-accounts { margin: 6px 0 20px; padding: 14px; border: 1px solid var(--el-border-color); border-radius: 6px; }
.project-accounts p { margin: 6px 0; line-height: 1.6; color: var(--el-text-color-secondary); font-size: 13px; }
.account-row { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)) auto; gap: 12px; align-items: end; margin-top: 12px; padding-top: 12px; border-top: 1px solid var(--el-border-color-lighter); }
.account-row :deep(.el-form-item) { min-width: 0; margin-bottom: 0; }
.account-row > .el-button { height: 32px; justify-self: end; }
@container (max-width: 680px) {
	.account-row { grid-template-columns: repeat(2, minmax(0, 1fr)); }
}
.test-environment-actions .compact-menu { display: none; }
.test-environment-actions .el-button { flex-shrink: 0; }
@container (max-width: 740px) {
	.run-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); }
	.test-environment-actions .compact-menu { display: inline-flex; }
	.test-environment-actions .secondary-action { display: none; }
	.test-environment-actions :deep(.el-button) { padding-inline: 10px; }
}
@container (max-width: 510px) {
	.run-grid { grid-template-columns: minmax(0, 1fr); }
	.run-actions, .test-environment-actions { gap: 6px; }
	.run-actions :deep(.el-button), .test-environment-actions :deep(.el-button) { padding-inline: 8px; }
	.run-notice { gap: 6px; padding-inline: 8px; }
	.account-header { flex-wrap: wrap; }
	.test-environment-actions { flex-basis: 100%; justify-content: flex-end; }
}
.publish-candidates { margin-bottom: 16px; }
.publish-choice { display: flex; gap: 6px 16px; flex-wrap: wrap; align-items: center; text-align: left; padding: 10px 12px; margin-top: 6px; width: 100%; color: var(--el-text-color-primary); background: var(--el-fill-color-light); border: 1px solid var(--el-border-color); border-radius: 5px; cursor: pointer; overflow-wrap: anywhere; }
.publish-choice span { color: var(--el-text-color-secondary); }
.publish-choice:hover, .publish-choice[aria-pressed=true] { border-color: var(--el-color-primary); color: var(--el-color-primary); background: var(--el-color-primary-light-9); }
.test-environment-editor :deep(.el-alert) { margin-bottom: 8px; }
.run-start-form, .run-details { margin-top: 12px; }
.run-details .el-alert { margin: 8px 0; }
.run-log, .recovery-list { padding-left: 22px; overflow-wrap: anywhere; }
.retry-reason { color: var(--el-color-warning); overflow-wrap: anywhere; }
.run-log { max-height: 220px; overflow-y: auto; }
.recovery-list li { margin-bottom: 12px; }
.recovery-list span { display: block; margin: 4px 0; }
</style>
