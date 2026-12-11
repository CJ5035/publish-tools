$ErrorActionPreference = 'Stop'
$utf8 = [System.Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = $utf8
[Console]::OutputEncoding = $utf8
try {
    $request = [Console]::In.ReadToEnd() | Microsoft.PowerShell.Utility\ConvertFrom-Json
    if ($request.op -isnot [string] -or $request.op -cne 'probe' -or $request.path -isnot [string]) { exit 2 }
    [Console]::Out.Write((@{
        op = 'probe'
        path = $request.path
        psMajor = $PSVersionTable.PSVersion.Major
        psMinor = $PSVersionTable.PSVersion.Minor
    } | Microsoft.PowerShell.Utility\ConvertTo-Json -Compress))
} catch { exit 3 }
