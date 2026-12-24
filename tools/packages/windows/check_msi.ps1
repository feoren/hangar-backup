# Reads the tables of the built MSI and fails when what makes it safe is not there. Installs nothing.
#   pwsh tools/packages/windows/check_msi.ps1 <msi>
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'

$installer = New-Object -ComObject WindowsInstaller.Installer
# 0: read only.
$database = $installer.OpenDatabase((Resolve-Path $Msi).Path, 0)

function Get-Rows([string]$Query, [int]$Columns) {
    $view = $database.OpenView($Query)
    $view.Execute() | Out-Null
    while ($record = $view.Fetch()) {
        , @(1..$Columns | ForEach-Object { $record.StringData($_) })
    }
    $view.Close() | Out-Null
}

function Assert($Condition, [string]$What) {
    if (-not $Condition) { throw "MSI check failed: $What" }
    Write-Host "ok  $What"
}

$properties = @{}
Get-Rows 'SELECT `Property`, `Value` FROM `Property`' 2 | ForEach-Object { $properties[$_[0]] = $_[1] }
Assert ($properties.ALLUSERS -eq '1') 'installs for the whole computer'
Assert ($properties.UpgradeCode -eq '{6F1C0E3B-9A54-4C7E-9E0A-2B7C5D1F8A41}') 'the upgrade code is the fixed one'
Assert ($properties.SecureCustomProperties -match 'DELETEDATA') 'DELETEDATA reaches the elevated part'

$files = @(Get-Rows 'SELECT `FileName` FROM `File`' 1 | ForEach-Object { ($_[0] -split '\|')[-1] })
Assert ((($files | Sort-Object) -join ',') -eq 'hangar-backup-agent.exe,hangar-backup-tray.exe') 'holds the agent and the icon'

# 3090 = program from the installed files (18) + deferred (1024) + no impersonation (2048);
# 64 more: a failure is ignored.
$actions = @{}
Get-Rows 'SELECT `Action`, `Type`, `Target` FROM `CustomAction`' 3 | ForEach-Object { $actions[$_[0]] = @($_[1], $_[2]) }
Assert ($actions.SetUp[0] -eq '3090' -and $actions.SetUp[1] -eq 'install --from-package') 'sets up as the system and fails with it'
Assert ($actions.Remove[0] -eq '3154' -and $actions.Remove[1] -eq 'uninstall') 'removes the service, keeps the connection'
Assert ($actions.RemoveWithData[1] -eq 'uninstall --delete-data') 'purges only when asked'

$conditions = @{}
Get-Rows 'SELECT `Action`, `Condition`, `Sequence` FROM `InstallExecuteSequence`' 3 | ForEach-Object { $conditions[$_[0]] = @($_[1], [int]$_[2]) }
Assert ($conditions.Remove[0] -match 'NOT UPGRADINGPRODUCTCODE') 'an upgrade removes no service'
Assert ($conditions.SetUp[1] -gt $conditions.InstallFiles[1]) 'set-up runs after the files are there'
Assert ($conditions.Remove[1] -lt $conditions.RemoveFiles[1]) 'removal runs before the files go'
Assert ($conditions.ContainsKey('RemoveExistingProducts')) 'replaces an earlier version'
