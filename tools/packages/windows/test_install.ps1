# Installs, reinstalls and removes the MSI on a throwaway computer (a CI runner), without a server.
# NEVER run it on a computer that matters: it installs a service.
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'only for CI: this installs a service' }

$base = "$env:ProgramFiles\Hangar Backup"
$agent = "$base\service\hangar-backup-agent.exe"

function Invoke-Msi([string[]]$Arguments) {
    $log = New-TemporaryFile
    $run = Start-Process msiexec.exe -ArgumentList ($Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")) -Wait -PassThru
    if ($run.ExitCode -ne 0) {
        Get-Content $log -Tail 80
        throw "msiexec $Arguments ended with $($run.ExitCode)"
    }
}

function Assert($Condition, [string]$What) {
    if (-not $Condition) { throw "failed: $What" }
    Write-Host "ok  $What"
}

Invoke-Msi @('/i', "`"$Msi`"")
$service = Get-CimInstance Win32_Service -Filter "Name='HangarBackupAgent'"
Assert $service 'the service is registered'
Assert ($service.StartMode -eq 'Auto' -and $service.State -eq 'Stopped') 'it waits for the connection'
Assert ($service.PathName -like "*$agent*") 'it runs the installed program'
Assert (Test-Path $agent) 'the program is in place'
Assert (Test-Path "$base\hangar-backup-tray.exe") 'the icon is in place'

# It may end before the start is through.
try { Start-Service HangarBackupAgent } catch { Write-Host $_ }
Start-Sleep -Seconds 10
Assert ((Get-Service HangarBackupAgent).Status -eq 'Stopped') 'without a connection it ends'
Assert ((Get-Content "$base\data\agent.log" -Raw) -match 'not connected') 'and says why'

Invoke-Msi @('/i', "`"$Msi`"", 'REINSTALL=ALL', 'REINSTALLMODE=vomus')
Assert (Test-Path $agent) 'a repair keeps it'

Invoke-Msi @('/x', "`"$Msi`"")
Assert (-not (Get-Service HangarBackupAgent -ErrorAction SilentlyContinue)) 'removing takes the service'
Assert (-not (Test-Path $agent)) 'and the program'
Assert (Test-Path "$base\data") 'the data stays'

Invoke-Msi @('/i', "`"$Msi`"")
Invoke-Msi @('/x', "`"$Msi`"", 'DELETEDATA=1')
Assert (-not (Test-Path "$base\data")) 'DELETEDATA=1 takes the data too'
