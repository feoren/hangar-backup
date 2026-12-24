# Hangar Backup: stops containers before the backup; "docker-after.ps1" starts them again.
# The job backs up the folders the containers keep their data in.
# Name your containers here, for example: @('nextcloud', 'nextcloud-db')
$containers = @()
if ($containers.Count -eq 0) { exit 2 }
# Only from Program Files: this runs as the system, and others may put a program on the PATH.
$docker = @('Docker\Docker\resources\bin\docker.exe', 'docker\docker.exe') |
    ForEach-Object { Join-Path $env:ProgramFiles $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1
if (-not $docker) { exit 7 }
$list = Join-Path $PSScriptRoot '..\docker-stopped.txt'
foreach ($name in $containers) {
    $running = & $docker inspect --format '{{.State.Running}}' $name
    if ($LASTEXITCODE -ne 0) { exit 3 }
    if ($running -ne 'true') { continue }
    # Noted on the disk before it is stopped: whatever happens now, it is started again.
    try {
        $file = [IO.File]::Open($list, 'Append', 'Write')
        $line = [Text.Encoding]::UTF8.GetBytes("$name`n")
        $file.Write($line, 0, $line.Length)
        $file.Flush($true)
        $file.Close()
    } catch { exit 4 }
    & $docker stop $name | Out-Null
    if ($LASTEXITCODE -ne 0) { exit 5 }
}
exit 0
