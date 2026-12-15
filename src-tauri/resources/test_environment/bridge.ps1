$ErrorActionPreference = 'Stop'
$utf8 = [System.Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = $utf8
[Console]::OutputEncoding = $utf8

function Initialize-VsAutomation {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $interop = @(& $vswhere -latest -requires Microsoft.Component.MSBuild -find 'Common7\IDE\PublicAssemblies\Microsoft.VisualStudio.Interop.dll')
    if ($LASTEXITCODE -ne 0 -or $interop.Count -ne 1) { throw 'DTE interop unavailable' }
    Add-Type -Path $interop[0]
    Add-Type -ReferencedAssemblies $interop[0] -TypeDefinition @'
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using EnvDTE;
using EnvDTE80;

public static class VsAutomation {
    [DllImport("ole32.dll")]
    private static extern int GetRunningObjectTable(int reserved, out IRunningObjectTable table);
    [DllImport("ole32.dll")]
    private static extern int CreateBindCtx(int reserved, out IBindCtx context);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern System.IntPtr CommandLineToArgvW(string commandLine, out int length);
    [DllImport("kernel32.dll")]
    private static extern System.IntPtr LocalFree(System.IntPtr memory);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool TerminateProcess(System.IntPtr process, uint exitCode);

    public static void TerminateVerifiedTarget(int pid, long created) {
        using (var process = System.Diagnostics.Process.GetProcessById(pid)) {
            var handle = process.Handle;
            if (process.StartTime.ToFileTimeUtc() != created)
                throw new System.InvalidOperationException("Process identity changed.");
            if (!TerminateProcess(handle, 1))
                throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        }
    }

    public static Dictionary<int, object> Find() {
        var instances = new Dictionary<int, object>();
        IRunningObjectTable table;
        IBindCtx context;
        Marshal.ThrowExceptionForHR(GetRunningObjectTable(0, out table));
        Marshal.ThrowExceptionForHR(CreateBindCtx(0, out context));
        IEnumMoniker iterator;
        table.EnumRunning(out iterator);
        var item = new IMoniker[1];
        while (iterator.Next(1, item, System.IntPtr.Zero) == 0) {
            string name;
            item[0].GetDisplayName(context, null, out name);
            if (!name.StartsWith("!VisualStudio.DTE.")) continue;
            int pid;
            if (!int.TryParse(name.Substring(name.LastIndexOf(':') + 1), out pid)) continue;
            object instance;
            if (table.GetObject(item[0], out instance) == 0) instances.Add(pid, instance);
        }
        return instances;
    }

    public sealed class ProjectIdentity {
        public string Path { get; set; }
        public string UniqueName { get; set; }
        public string Configuration { get; set; }
        public string Platform { get; set; }
        public string DebugProfile { get; set; }
    }

    public static ProjectIdentity FindProject(object solution, object active, string path) {
        foreach (Project project in ((_Solution)solution).Projects) {
            var found = Locate(project, Path.GetFullPath(path));
            if (found == null) continue;
            var result = new ProjectIdentity { Path = found.FullName, UniqueName = found.UniqueName };
            if (active != null) {
                var context = Context(active, result.UniqueName);
                if (context != null) {
                    result.Configuration = context.ConfigurationName;
                    result.Platform = context.PlatformName;
                }
            }
            try {
                result.DebugProfile = found.Properties.Item("ActiveDebugProfile").Value as string;
            } catch (COMException) { }
            return result;
        }
        return null;
    }

    public static void SelectDebugProject(object instance, string path) {
        var dte = (DTE2)instance;
        Project target = null;
        foreach (Project project in dte.Solution.Projects) {
            target = Locate(project, Path.GetFullPath(path));
            if (target != null) break;
        }
        if (target == null) throw new System.InvalidOperationException("Debug project is unavailable.");

        var folders = new Stack<string>();
        for (var node = target; node != null; node = node.ParentProjectItem == null ? null : node.ParentProjectItem.ContainingProject)
            folders.Push(node.Name);
        var explorer = dte.ToolWindows.SolutionExplorer;
        folders.Push(explorer.UIHierarchyItems.Item(1).Name);
        var item = explorer.GetItem(string.Join("\\", folders.ToArray()));
        var selectedProject = item.Object as Project;
        if (selectedProject == null || !SameProjectPath(selectedProject, path))
            throw new System.InvalidOperationException("Solution Explorer project does not match.");
        dte.Windows.Item(EnvDTE.Constants.vsWindowKindSolutionExplorer).Activate();
        item.Select(vsUISelectionType.vsUISelectionTypeSelect);
        var items = explorer.SelectedItems as System.Array;
        var selected = items != null && items.Length == 1
            ? items.GetValue(items.GetLowerBound(0)) as UIHierarchyItem : null;
        var projectSelection = selected == null ? null : selected.Object as Project;
        if (projectSelection == null || !SameProjectPath(projectSelection, path))
            throw new System.InvalidOperationException("Debug project selection changed.");
    }

    private static bool SameProjectPath(Project project, string path) {
        return !string.IsNullOrEmpty(project.FullName) && Path.IsPathRooted(project.FullName)
            && string.Equals(Path.GetFullPath(project.FullName), Path.GetFullPath(path),
                System.StringComparison.OrdinalIgnoreCase);
    }

    private static Project Locate(Project project, string path) {
        try {
            if (!string.IsNullOrEmpty(project.FullName) && Path.IsPathRooted(project.FullName)
                && string.Equals(Path.GetFullPath(project.FullName), path, System.StringComparison.OrdinalIgnoreCase)) {
                return project;
            }
            if (project.Kind == "{66A26720-8FB5-11D2-AA7E-00C04F688DDE}") {
                foreach (ProjectItem item in project.ProjectItems) {
                    if (item.SubProject == null) continue;
                    var found = Locate(item.SubProject, path);
                    if (found != null) return found;
                }
            }
        } catch (COMException) { }
        return null;
    }

    public static string Platform(object config) {
        return ((SolutionConfiguration2)config).PlatformName;
    }

    public static void Activate(object build, string configuration, string platform) {
        SolutionConfiguration selected = null;
        foreach (SolutionConfiguration candidate in ((SolutionBuild)build).SolutionConfigurations) {
            if (candidate.Name != configuration ||
                !string.Equals(Platform(candidate), platform, System.StringComparison.OrdinalIgnoreCase)) continue;
            if (selected != null) throw new System.InvalidOperationException();
            selected = candidate;
        }
        if (selected == null) throw new System.InvalidOperationException();
        selected.Activate();
    }

    public static SolutionContext Context(object config, string uniqueName) {
        foreach (SolutionContext entry in ((SolutionConfiguration)config).SolutionContexts) {
            if (string.Equals(entry.ProjectName, uniqueName, System.StringComparison.OrdinalIgnoreCase)) return entry;
        }
        return null;
    }

    public static string ManagedEntryPoint(string commandLine) {
        if (string.IsNullOrWhiteSpace(commandLine)) return null;
        int length;
        var argv = CommandLineToArgvW(commandLine, out length);
        if (argv == System.IntPtr.Zero) return null;
        try {
            int entry = 1;
            if (length < 2) return null;
            string value = Marshal.PtrToStringUni(Marshal.ReadIntPtr(argv, entry * System.IntPtr.Size));
            if (value == "exec" && ++entry < length) {
                value = Marshal.PtrToStringUni(Marshal.ReadIntPtr(argv, entry * System.IntPtr.Size));
            }
            return Path.IsPathRooted(value) && string.Equals(Path.GetExtension(value), ".dll",
                System.StringComparison.OrdinalIgnoreCase) ? value : null;
        } finally { LocalFree(argv); }
    }

    private static readonly System.Guid WindowsPortSupplier =
        new System.Guid("708C1ECA-FF48-11D2-904F-00C04FA302A1");

    public static bool IsLocalDebuggee(object processObject) {
        var process = processObject as Process2;
        if (process == null) return false;
        try {
            var selected = process.Transport;
            System.Guid transport;
            if (selected == null || !System.Guid.TryParse(selected.ID, out transport) ||
                transport != WindowsPortSupplier) return false;
            var qualifier = (process.TransportQualifier ?? string.Empty).Trim();
            return qualifier.Length == 0
                || string.Equals(qualifier, System.Environment.MachineName, System.StringComparison.OrdinalIgnoreCase)
                || string.Equals(qualifier, "localhost", System.StringComparison.OrdinalIgnoreCase)
                || qualifier == "127.0.0.1" || qualifier == "::1" || qualifier == "[::1]";
        } catch (COMException) {
            return false;
        }
    }
}
'@
}

function Process-Identity([int]$processId) {
    $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
    if ($null -eq $process) { return $null }
    @{
        pid = $process.Id
        created = $process.StartTime.ToFileTimeUtc().ToString([Globalization.CultureInfo]::InvariantCulture)
        path = $process.Path
    }
}

function Path-Equals([string]$left, [string]$right) {
    if ([string]::IsNullOrWhiteSpace($left) -or [string]::IsNullOrWhiteSpace($right)) { return $false }
    return [IO.Path]::GetFullPath($left) -ieq [IO.Path]::GetFullPath($right)
}

function Observe-Vs($dte, $process, [string]$projectPath) {
    $solution = $dte.Solution
    $build = $solution.SolutionBuild
    $active = $build.ActiveConfiguration
    $debugger = $dte.Debugger
    $debugged = $debugger.DebuggedProcesses
    $debugTargetCount = [int]$debugged.Count
    $debugTargets = foreach ($debug in $debugged) {
        if (-not [VsAutomation]::IsLocalDebuggee($debug)) { continue }
        $identity = Process-Identity ([int]$debug.ProcessID)
        if ($null -ne $identity) {
            if ([IO.Path]::GetFileName($identity.path) -ieq 'dotnet.exe') {
                $cim = Get-CimInstance Win32_Process -Filter "ProcessId = $($identity.pid)" -ErrorAction Stop
                $identity.dllPath = [VsAutomation]::ManagedEntryPoint($cim.CommandLine)
            }
            $identity
        }
    }
    $dirty = @($dte.Documents | Where-Object { -not $_.Saved } | ForEach-Object { $_.FullName })
    $project = if ($solution.IsOpen) { [VsAutomation]::FindProject($solution, $active, $projectPath) } else { $null }
    @{
        vsPid = $process.pid
        vsCreated = $process.created
        solutionPath = [string]$solution.FullName
        emptyWindow = (-not $solution.IsOpen -and [string]::IsNullOrEmpty($solution.FullName) -and
            $solution.Projects.Count -eq 0 -and $dte.Documents.Count -eq 0)
        projectPath = $project.Path
        uniqueName = if ($null -ne $project) { [string]$project.UniqueName } else { $null }
        debugMode = [int]$debugger.CurrentMode
        dirtyDocuments = $dirty
        startupProjects = @($build.StartupProjects | Where-Object { $null -ne $_ })
        configuration = if ($null -ne $active) { [string]$active.Name } else { $null }
        platform = if ($null -ne $active) { [VsAutomation]::Platform($active) } else { $null }
        projectConfiguration = $project.Configuration
        projectPlatform = $project.Platform
        suppressUi = [bool]$dte.SuppressUI
        debugProfile = if ([string]::IsNullOrWhiteSpace($project.DebugProfile)) { $null } else { $project.DebugProfile }
        buildState = [int]$build.BuildState
        buildErrors = [int]$build.LastBuildInfo
        debugTargetCount = $debugTargetCount
        targets = @($debugTargets)
    }
}

function Assert-Idle($state) {
    if ($state.debugMode -ne 1 -or $state.debugTargetCount -ne 0 -or $state.targets.Count -ne 0 -or
        $state.dirtyDocuments.Count -ne 0 -or $state.buildState -eq 2) { throw 'Visual Studio busy' }
}

function Assert-Context($state, $context) {
    $startup = if ($context.startupProject) { $context.startupProject } else { $context.uniqueName }
    if ($state.configuration -cne $context.configuration -or
        $state.platform -ine $context.platform -or
        $state.projectConfiguration -cne $context.projectConfiguration -or
        ($state.projectPlatform -replace ' ', '') -ine ($context.projectPlatform -replace ' ', '') -or
        $state.startupProjects.Count -ne 1 -or $state.startupProjects[0] -ine $startup) {
        throw 'Visual Studio context changed'
    }
    if (($context.requireDebugProfile -or $state.debugProfile) -and $state.debugProfile -cne $context.debugProfile) {
        throw 'Debug profile changed'
    }
}

function Invoke-VsAction($request) {
    if ($request.runId -isnot [string] -or $request.runId -notmatch '^[a-f0-9-]{36}$' -or
        $request.component -cnotin @('WebApiHost','WebClient') -or
        $request.solutionPath -isnot [string] -or $request.projectPath -isnot [string] -or
        -not [IO.Path]::IsPathRooted($request.solutionPath) -or -not [IO.Path]::IsPathRooted($request.projectPath)) {
        throw 'Invalid Visual Studio request'
    }
    $allowed = @('op','runId','component','solutionPath','projectPath','vsPid','vsCreated')
    switch -CaseSensitive ($request.op) {
        'openSolution' { $allowed += @('create','probeSpec') }
        'closeOwnedVs' { $allowed += 'emptyOnly' }
        'setBuildContext' { $allowed += @('context','fields','original') }
        'build' { $allowed += 'context' }
        'startDebug' { $allowed += @('context','existingTarget') }
        'stopDebug' { $allowed += @('hostPid','hostCreated','allowedPeer','preservePeer') }
        'restoreFields' { $allowed += @('fields','original') }
    }
    if ($request.op -cnotin @('inspectVs','inspectDebug')) {
        $allowed += 'dispatchId'
        if ($request.dispatchId -isnot [string] -or $request.dispatchId -notmatch '^[a-f0-9-]{36}$') {
            throw 'Invalid dispatch'
        }
    }
    foreach ($property in $request.PSObject.Properties) {
        if ($property.Name -cnotin $allowed) { throw 'Unexpected Visual Studio field' }
    }
    if ($request.op -ceq 'openSolution' -and $request.create -eq $true) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        $devenv = @(& $vswhere -latest -requires Microsoft.Component.MSBuild -find 'Common7\IDE\devenv.exe')
        if ($LASTEXITCODE -ne 0 -or $devenv.Count -ne 1 -or -not [IO.File]::Exists($devenv[0])) { throw 'VS unavailable' }
        if (-not [IO.Path]::IsPathRooted($request.probeSpec)) { throw 'Startup check unavailable' }
        $activityLog = Join-Path ([IO.Path]::GetDirectoryName($request.probeSpec)) 'vs-activity.xml'
        $child = Start-Process -FilePath $devenv[0] -ArgumentList @('/Log', ('"' + $activityLog + '"')) -WindowStyle Normal -PassThru
        return @{ process = (Process-Identity $child.Id); state = $null; instances = @() }
    }
    Initialize-VsAutomation
    $instances = [VsAutomation]::Find()
    if ($request.op -ceq 'inspectVs' -and $null -eq $request.vsPid) {
        $states = foreach ($candidate in ($instances.Keys | Sort-Object)) {
            try {
                $process = Process-Identity $candidate
                if ($null -eq $process -or [IO.Path]::GetFileName($process.path) -ine 'devenv.exe') { continue }
                Observe-Vs $instances[$candidate] $process $request.projectPath
            } catch {}
        }
        return @{ instances = @($states); process = $null; state = $null }
    }
    if ($request.vsPid -isnot [int] -or $request.vsPid -le 0 -or
        $request.vsCreated -isnot [string] -or $request.vsCreated -notmatch '^[1-9][0-9]{0,18}$') {
        throw 'Invalid identity'
    }
    $process = Process-Identity $request.vsPid
    if ($null -eq $process -or $process.created -cne $request.vsCreated) {
        return @{ process = $null; state = $null; instances = @() }
    }
    if ([IO.Path]::GetFileName($process.path) -ine 'devenv.exe') { throw 'Identity changed' }
    $dte = $null
    if ($instances.ContainsKey($request.vsPid)) { $dte = $instances[$request.vsPid] }
    if ($null -eq $dte) { return @{ process = $process; state = $null; instances = @() } }
    $state = Observe-Vs $dte $process $request.projectPath
    if ($request.op -cin @('inspectVs','inspectDebug')) {
        return @{ process = $process; state = $state; instances = @() }
    }
    if ($request.op -ceq 'closeOwnedVs' -and $request.emptyOnly -eq $true) {
        Assert-Idle $state
        if (!$state.emptyWindow -or $dte.Solution.IsOpen -or $dte.Documents.Count -ne 0 -or
            $dte.Solution.Projects.Count -ne 0 -or $dte.Solution.FullName) { throw 'VS no longer empty' }
        $null = $dte.Quit()
        return @{ process = (Process-Identity $request.vsPid); state = $null; instances = @() }
    }
    if ($request.op -ceq 'openSolution') {
        Assert-Idle $state
        if ($state.solutionPath) { throw 'Visual Studio already has a solution' }
        $null = $dte.Solution.Open($request.solutionPath)
        $dte.MainWindow.Visible = $true
    } else {
        if (-not (Path-Equals $state.solutionPath $request.solutionPath) -or
            -not (Path-Equals $state.projectPath $request.projectPath)) { throw 'Solution or project changed' }
        $build = $dte.Solution.SolutionBuild
        switch -CaseSensitive ($request.op) {
            'setBuildContext' {
                Assert-Idle $state
                if (-not (Fields-Match $state $request.original)) { throw 'Visual Studio fields changed' }
                if ($request.context.uniqueName -ine $state.uniqueName) { throw 'Project changed' }
                Set-Fields $dte $request.fields
                Assert-Context (Observe-Vs $dte $process $request.projectPath) $request.context
            }
            'build' {
                Assert-Idle $state
                Assert-Context $state $request.context
                $null = $build.BuildProject("$($request.context.configuration)|$($request.context.platform)", $state.uniqueName, $true)
                return @{ process = $process; state = $null; instances = @() }
            }
            'startDebug' {
                try {
                    if ($null -eq $request.existingTarget) {
                        Assert-Idle $state
                    } else {
                        $expected = $request.existingTarget
                        if ($state.debugMode -ne 3 -or $state.buildState -eq 2 -or $state.dirtyDocuments.Count -ne 0 -or
                            $state.debugTargetCount -ne 1 -or $state.targets.Count -ne 1 -or
                            $state.targets[0].pid -ne $expected.pid -or $state.targets[0].created -cne $expected.created) {
                            throw 'Existing debug target changed'
                        }
                    }
                    Assert-Context $state $request.context
                    if ($null -ne $request.existingTarget) {
                        [VsAutomation]::SelectDebugProject($dte, $request.projectPath)
                    }
                } catch {
                    return @{ process = $process; state = $null; instances = @();
                        dispatch = @{ id = $request.dispatchId; accepted = $false; started = $null } }
                }
                $started = [DateTime]::UtcNow.ToFileTimeUtc().ToString([Globalization.CultureInfo]::InvariantCulture)
                if ($null -eq $request.existingTarget) {
                    $null = $dte.ExecuteCommand('Debug.Start')
                } else {
                    $null = $dte.ExecuteCommand('ClassViewContextMenus.ClassViewProject.Debug.Startnewinstance')
                }
                return @{ process = $process; state = $null; instances = @();
                    dispatch = @{ id = $request.dispatchId; accepted = $true; started = $started } }
            }
            'stopDebug' {
                $peer = $request.allowedPeer
                if ($state.dirtyDocuments.Count -ne 0 -or $state.debugTargetCount -ne $state.targets.Count) {
                    throw 'Debug targets changed'
                }
                $debugger = $dte.Debugger
                $processes = $debugger.DebuggedProcesses
                $target = $null
                foreach ($candidate in $processes) {
                    if (-not [VsAutomation]::IsLocalDebuggee($candidate)) { throw 'Non-local debug target' }
                    $identity = Process-Identity ([int]$candidate.ProcessID)
                    if ($null -eq $identity) { throw 'Process identity changed' }
                    if ($identity.pid -eq $request.hostPid -and $identity.created -ceq $request.hostCreated) {
                        if ($null -ne $target) { throw 'Duplicate debug target' }
                        $target = $candidate
                    } elseif ($null -eq $peer -or $identity.pid -ne $peer.pid -or $identity.created -cne $peer.created) {
                        throw 'Unexpected debug target'
                    }
                }
                if ($null -eq $target) { throw 'Debug target is not the controlled local process' }
                $identity = Process-Identity ([int]$target.ProcessID)
                if ($null -eq $identity -or $identity.created -cne $request.hostCreated) { throw 'Process identity changed' }
                if ($request.preservePeer -eq $true) {
                    if ($null -eq $peer -or $peer.pid -eq $request.hostPid) { throw 'Invalid external target' }
                    $null = $target.Detach($false)
                    $deadline = [DateTime]::UtcNow.AddSeconds(5)
                    do {
                        $after = Observe-Vs $dte $process $request.projectPath
                        $peerOnly = $after.debugMode -cin @(2, 3) -and $after.debugTargetCount -eq 1 -and
                            $after.targets.Count -eq 1 -and $after.targets[0].pid -eq $peer.pid -and
                            $after.targets[0].created -ceq $peer.created
                        if ($peerOnly) { break }
                        Start-Sleep -Milliseconds 200
                    } while ([DateTime]::UtcNow -lt $deadline)
                    if (!$peerOnly) { throw 'Existing API debugging session changed during detach' }
                    $remaining = Process-Identity $identity.pid
                    if ($null -ne $remaining -and $remaining.created -ceq $identity.created) {
                        [VsAutomation]::TerminateVerifiedTarget($identity.pid, [long]$identity.created)
                    }
                } else {
                    $null = $target.Terminate($true)
                }
                return @{ process = $process; state = $null; instances = @() }
            }
            'restoreFields' {
                Assert-Idle $state
                if (-not (Fields-Match $state $request.fields)) { throw 'Visual Studio fields changed' }
                Set-Fields $dte $request.original
            }
            'closeOwnedVs' {
                Assert-Idle $state
                $null = $dte.Quit()
                return @{ process = (Process-Identity $request.vsPid); state = $null; instances = @() }
            }
            default { throw 'Unknown Visual Studio operation' }
        }
    }
    return @{ process = $process; state = (Observe-Vs $dte $process $request.projectPath); instances = @() }
}

function Fields-Match($state, $fields) {
    return ($state.configuration -ceq $fields.configuration -and $state.platform -ieq $fields.platform -and
        $state.suppressUi -eq $fields.suppressUi -and
        (@($state.startupProjects) -join "`n") -ceq (@($fields.startupProjects) -join "`n"))
}

function Set-Fields($dte, $fields) {
    $build = $dte.Solution.SolutionBuild
    if ($fields.configuration -and $fields.platform) {
        [VsAutomation]::Activate($build, [string]$fields.configuration, [string]$fields.platform)
    }
    $build.StartupProjects = [object[]]$fields.startupProjects
    $dte.SuppressUI = [bool]$fields.suppressUi
}

try {
    $request = [Console]::In.ReadToEnd() | Microsoft.PowerShell.Utility\ConvertFrom-Json
    if ($request.op -isnot [string]) { exit 2 }
    switch -CaseSensitive ($request.op) {
        'probe' {
            if ($request.path -isnot [string]) { exit 2 }
            $reply = @{
                path = $request.path
                psMajor = $PSVersionTable.PSVersion.Major
                psMinor = $PSVersionTable.PSVersion.Minor
            }
        }
        'parseSql' {
            if ($request.connections -isnot [array] -or $request.connections.Count -gt 128) { exit 2 }
            $i = 0
            $bindings = foreach ($connection in $request.connections) {
                if ($connection -isnot [string]) { exit 2 }
                try {
                    if ($request.PSObject.Properties['oracle'] -and $request.oracle[$i] -eq $true) {
                        $builder = [System.Data.Common.DbConnectionStringBuilder]::new()
                        [System.Data.Common.DbConnectionStringBuilder].GetProperty('ConnectionString').SetValue($builder, $connection)
                        $source = [string]$builder['Data Source']
                        $schema = [string]$builder['User Id']
                        if (!$source -or !$schema) { throw 'Invalid Oracle connection' }
                        @{ dataSource = $source; database = $schema }
                    } else {
                        $builder = [System.Data.SqlClient.SqlConnectionStringBuilder]::new($connection)
                        @{
                            dataSource = [System.Data.SqlClient.SqlConnectionStringBuilder].GetProperty('DataSource').GetValue($builder)
                            database = [System.Data.SqlClient.SqlConnectionStringBuilder].GetProperty('InitialCatalog').GetValue($builder)
                        }
                    }
                } catch {
                    $null
                } finally {
                    $i++
                }
            }
            $reply = @{ bindings = @($bindings) }
        }
        'inspectPorts' {
            if ($request.ports -isnot [array] -or $request.ports.Count -gt 128) { exit 2 }
            foreach ($port in $request.ports) {
                if ($port -isnot [int] -or $port -le 0 -or $port -gt 65535) { exit 2 }
            }
            $listeners = foreach ($connection in (Get-NetTCPConnection -State Listen -ErrorAction Stop)) {
                if ($request.ports -notcontains $connection.LocalPort) { continue }
                $process = Get-Process -Id $connection.OwningProcess -ErrorAction Stop
                @{
                    port = [int]$connection.LocalPort
                    address = $connection.LocalAddress
                    pid = $process.Id
                    created = $process.StartTime.ToFileTimeUtc().ToString([Globalization.CultureInfo]::InvariantCulture)
                    path = $process.Path
                }
            }
            $reply = @{ listeners = @($listeners) }
        }
        { $_ -cin @('evaluateBuild','buildProject') } {
            foreach ($field in @('msbuild', 'projectPath', 'solutionPath', 'configuration', 'platform')) {
                if ($request.$field -isnot [string] -or [string]::IsNullOrWhiteSpace($request.$field)) { exit 2 }
            }
            if ([IO.Path]::GetFileName($request.msbuild) -ine 'MSBuild.exe' -or
                [IO.Path]::GetExtension($request.projectPath) -ine '.csproj' -or
                $request.configuration -notmatch '^[\w .-]+$' -or $request.platform -notmatch '^[\w .-]+$') { exit 2 }
            [IO.Directory]::SetCurrentDirectory([IO.Path]::GetDirectoryName($request.solutionPath))
            $projectPlatform = $request.platform
            if ($projectPlatform -ieq 'Any CPU') { $projectPlatform = 'AnyCPU' }
            if ($request.op -ceq 'buildProject') {
                $solutionDir = [IO.Path]::GetDirectoryName($request.solutionPath) + [IO.Path]::DirectorySeparatorChar
                $arguments = @($request.projectPath, '-nologo', '-nr:false', '-t:Build', '-v:quiet',
                    "-p:Configuration=$($request.configuration)", "-p:Platform=$projectPlatform",
                    "-p:SolutionDir=$solutionDir", '-p:BuildProjectReferences=false')
                & $request.msbuild @arguments 2>$null | Out-Null
                $reply = @{ successful = ($LASTEXITCODE -eq 0) }
                break
            }
            $result = & $request.msbuild $request.projectPath '-nologo' '-nr:false' `
                "-p:Configuration=$($request.configuration)" "-p:Platform=$projectPlatform" `
                '-getItem:Content,None' '-getProperty:TargetDir,TargetFramework,TargetPath' 2>$null
            if ($LASTEXITCODE -ne 0) { exit 4 }
            $evaluated = ($result -join "`n") | Microsoft.PowerShell.Utility\ConvertFrom-Json
            $items = foreach ($item in @($evaluated.Items.Content) + @($evaluated.Items.None)) {
                if ($null -eq $item) { continue }
                if ([IO.Path]::GetFileName($item.Identity) -notlike 'appsettings*.json' -and
                    [IO.Path]::GetFileName($item.TargetPath) -notlike 'appsettings*.json') { continue }
                @{
                    identity = [string]$item.Identity
                    targetPath = [string]$item.TargetPath
                    copyToOutputDirectory = [string]$item.CopyToOutputDirectory
                }
            }
            $reply = @{
                targetDir = [string]$evaluated.Properties.TargetDir
                targetPath = [string]$evaluated.Properties.TargetPath
                targetFramework = [string]$evaluated.Properties.TargetFramework
                items = @($items)
            }
        }
        { $_ -cin @('inspectVs','openSolution','setBuildContext','build','startDebug','inspectDebug','stopDebug','restoreFields','closeOwnedVs') } {
            $reply = Invoke-VsAction $request
        }
        'inspectProcess' {
            if ($request.pid -isnot [int] -or $request.pid -le 0) { exit 2 }
            $reply = @{ process = (Process-Identity $request.pid) }
        }
        'inspectLocalDebugger' {
            if ($request.pid -isnot [int] -or $request.pid -le 0 -or
                $request.created -isnot [string] -or $request.created -notmatch '^[1-9][0-9]{0,18}$') { exit 2 }
            Initialize-VsAutomation
            $debuggers = foreach ($instance in [VsAutomation]::Find().GetEnumerator()) {
                try {
                    $studio = Process-Identity $instance.Key
                    if ($null -eq $studio -or [IO.Path]::GetFileName($studio.path) -ine 'devenv.exe') { continue }
                    $debugger = $instance.Value.Debugger
                    if ([int]$debugger.CurrentMode -cnotin @(2, 3)) { continue }
                    foreach ($target in $debugger.DebuggedProcesses) {
                        if ($target.ProcessID -ne $request.pid -or -not [VsAutomation]::IsLocalDebuggee($target)) { continue }
                        $process = Process-Identity $request.pid
                        if ($null -ne $process -and $process.created -ceq $request.created) {
                            @{
                                vsPid = $studio.pid
                                vsCreated = $studio.created
                                hostPid = $process.pid
                                hostCreated = $process.created
                            }
                        }
                    }
                } catch {}
            }
            $reply = @{ debuggers = @($debuggers) }
        }
        'compileStartupProbe' {
            if ($request.path -isnot [string] -or -not [IO.Path]::IsPathRooted($request.path) -or
                [IO.Path]::GetFileName($request.path) -cne 'StartupProbe.dll' -or [IO.File]::Exists($request.path)) { exit 2 }
            $source = Join-Path $PSScriptRoot 'startup_probe.cs'
            $null = Add-Type -Path $source -OutputAssembly $request.path -OutputType Library
            $reply = @{ compiled = [IO.File]::Exists($request.path) }
        }
        'inspectActivity' {
            if ($request.solutionPath -isnot [string] -or $request.projectPath -isnot [string] -or
                -not [IO.Path]::IsPathRooted($request.solutionPath) -or
                -not [IO.Path]::IsPathRooted($request.projectPath)) { exit 2 }
            $processes = @(Get-CimInstance Win32_Process -Filter "Name='devenv.exe' OR Name='MSBuild.exe' OR Name='dotnet.exe' OR Name='csc.exe' OR Name='VBCSCompiler.exe' OR Name='powershell.exe'")
            $visualStudios = foreach ($candidate in $processes) {
                if ($candidate.Name -ieq 'devenv.exe') { Process-Identity $candidate.ProcessId }
            }
            $builders = foreach ($candidate in $processes) {
                if ($candidate.Name -iin @('devenv.exe','powershell.exe')) { continue }
                $command = $candidate.CommandLine
                if (($request.vsPid -and $candidate.ParentProcessId -eq $request.vsPid) -or
                    ($command -and ($command.IndexOf($request.solutionPath, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
                        $command.IndexOf($request.projectPath, [StringComparison]::OrdinalIgnoreCase) -ge 0))) {
                    Process-Identity $candidate.ProcessId
                }
            }
            $helpers = foreach ($candidate in $processes) {
                if ($candidate.Name -ieq 'powershell.exe' -and $candidate.ProcessId -ne $PID -and
                    $candidate.CommandLine -and $candidate.CommandLine.IndexOf($PSCommandPath, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    Process-Identity $candidate.ProcessId
                }
            }
            $reply = @{ visualStudios = @($visualStudios | Where-Object { $null -ne $_ })
                builders = @($builders | Where-Object { $null -ne $_ })
                helpers = @($helpers | Where-Object { $null -ne $_ }) }
        }
        default { exit 2 }
    }
    $reply.op = $request.op
    [Console]::Out.WriteLine(($reply | Microsoft.PowerShell.Utility\ConvertTo-Json -Compress -Depth 12))
} catch { exit 3 }
