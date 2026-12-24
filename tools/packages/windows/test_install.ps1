# Installs, reinstalls and removes the MSI on a throwaway computer (a CI runner), without a server.
# NEVER run it on a computer that matters: it installs a service.
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'only for CI: this installs a service' }

$base = "$env:ProgramFiles\Hangar Backup"
$agent = "$base\service\hangar-backup-agent.exe"

# Every window that a process of the installation showed while msiexec ran, and the log.
$script:windows = @()
$script:log = ''

function Invoke-Msi([string[]]$Arguments) {
    $log = New-TemporaryFile
    $run = Start-Process msiexec.exe -ArgumentList ($Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")) -PassThru
    while (-not $run.HasExited) {
        $script:windows += @(Get-Process hangar-backup-agent, hangar-backup-tray -ErrorAction SilentlyContinue |
                Where-Object { $_.MainWindowHandle -ne 0 } |
                ForEach-Object { $_.Name })
        Start-Sleep -Milliseconds 50
    }
    $run.WaitForExit()
    $script:log = Get-Content $log -Raw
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
# The quiet launcher writes its name and what the program printed into the log. A runner has no
# desktop of the system's to watch, so the missing window shows only as far as this reaches.
Assert ($script:log -match 'WixQuietExec') 'set up through the launcher without a window'
Assert ($script:log -match 'Installed as') 'and what it printed is in the log'
Assert (-not $script:windows) 'no window of the installation appeared'
# The package starts no icon; it comes with the next sign-in, as whoever signs in.
$icons = @(Get-CimInstance Win32_Process -Filter "Name='hangar-backup-tray.exe'")
Assert (-not $icons) 'no icon was started by the installation'
$run = (Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run').'Hangar Backup'
Assert ($run -like "*$base\hangar-backup-tray.exe*") 'the icon starts at the next sign-in'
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
