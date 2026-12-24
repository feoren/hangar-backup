# Hangar Backup: starts the containers "docker-before.ps1" stopped. The agent runs it after every
# backup, also a failed one, and after a crash or a restart, until it succeeds.
$list = Join-Path $PSScriptRoot '..\docker-stopped.txt'
if (-not (Test-Path -LiteralPath $list)) { exit 0 }
# Only from Program Files: this runs as the system, and others may put a program on the PATH.
$docker = @('Docker\Docker\resources\bin\docker.exe', 'docker\docker.exe') |
    ForEach-Object { Join-Path $env:ProgramFiles $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1
if (-not $docker) { exit 7 }
# Docker may still be starting after the computer did.
foreach ($try in 1..24) {
    & $docker version | Out-Null
    if ($LASTEXITCODE -eq 0) { break }
    Start-Sleep -Seconds 5
}
& $docker version | Out-Null
if ($LASTEXITCODE -ne 0) { exit 6 }
$failed = 0
$left = @(Get-Content -LiteralPath $list -Encoding UTF8 -ErrorAction Stop | Where-Object { $_ } | Sort-Object -Unique)
# Each name leaves the list as soon as it is done with: one that is stopped by hand later stays so,
# and one that cannot be started holds up no other.
foreach ($name in $left) {
    & $docker inspect $name | Out-Null
    if ($LASTEXITCODE -ne 0) {
        # Removed or renamed: told once, with exit code 8.
        if ($failed -eq 0) { $failed = 8 }
    } else {
        & $docker start $name | Out-Null
        if ($LASTEXITCODE -ne 0) { $failed = 6; continue }
    }
    $rest = @($left | Where-Object { $_ -ne $name })
    # When the new list cannot be written the old one stays: a container must not be forgotten
    # over a full disk. The others still start.
    try {
        $ErrorActionPreference = 'Stop'
        [IO.File]::WriteAllLines("$list.part", [string[]]$rest)
        Move-Item -Force -LiteralPath "$list.part" -Destination $list
        $left = $rest
    } catch { $failed = 6 } finally { $ErrorActionPreference = 'Continue' }
}
if ($left.Count -eq 0) { Remove-Item -Force -LiteralPath $list }
exit $failed
