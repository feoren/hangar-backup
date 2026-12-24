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

# 3073 = a function of a library in the MSI (1) + deferred (1024) + no impersonation (2048); 64 more: a
# failure is ignored. A program started directly (3090, 3154) would open a console window as the system.
$actions = @{}
Get-Rows 'SELECT `Action`, `Type`, `Source`, `Target` FROM `CustomAction`' 4 | ForEach-Object { $actions[$_[0]] = @([int]$_[1], $_[2], $_[3]) }
foreach ($name in $actions.Keys) {
    Assert (($actions[$name][0] -band 0x3F) -notin 2, 18, 34, 50) "$name starts no program directly"
}
foreach ($expected in @(@('SetUp', 3073), @('Remove', 3137), @('RemoveWithData', 3073))) {
    $name, $type = $expected
    $found = $actions[$name]
    Assert ($found[0] -eq $type -and $found[1] -like 'Wix4UtilCA_*' -and $found[2] -eq 'WixQuietExec') "$name runs without a window as the system"
}
$commands = @{}
Get-Rows 'SELECT `Source`, `Target` FROM `CustomAction` WHERE `Type`=51' 2 | ForEach-Object { $commands[$_[0]] = $_[1] }
Assert ($commands.SetUp -eq '"[#AgentProgram]" install --from-package') 'sets up with the installed files'
Assert ($commands.Remove -eq '"[#AgentProgram]" uninstall') 'removes the service, keeps the connection'
Assert ($commands.RemoveWithData -eq '"[#AgentProgram]" uninstall --delete-data') 'purges only when asked'

$conditions = @{}
Get-Rows 'SELECT `Action`, `Condition`, `Sequence` FROM `InstallExecuteSequence`' 3 | ForEach-Object { $conditions[$_[0]] = @($_[1], [int]$_[2]) }
Assert ($conditions.Remove[0] -match 'NOT UPGRADINGPRODUCTCODE') 'an upgrade removes no service'
Assert ($conditions.SetUp[1] -gt $conditions.InstallFiles[1]) 'set-up runs after the files are there'
Assert ($conditions.Remove[1] -lt $conditions.RemoveFiles[1]) 'removal runs before the files go'
Assert ($conditions.ContainsKey('RemoveExistingProducts')) 'replaces an earlier version'
