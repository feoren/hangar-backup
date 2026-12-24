# Hangar Backup: exports every PostgreSQL database before the backup.
# The job backs up the folder "export\postgresql" beside "hooks".
# No password belongs in here. Put it into pgpass.conf of the account the agent runs as; for the
# service that is C:\Windows\System32\config\systemprofile\AppData\Roaming\postgresql\pgpass.conf
$ErrorActionPreference = 'Stop'
$out = Join-Path $PSScriptRoot '..\export\postgresql'
New-Item -ItemType Directory -Force $out | Out-Null
$dump = Get-ChildItem "$env:ProgramFiles\PostgreSQL\*\bin\pg_dumpall.exe" |
    Sort-Object { [int]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $dump) { exit 3 }
& $dump.FullName --username=postgres --no-password --file="$out\all.sql.part"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Move-Item -Force "$out\all.sql.part" "$out\all.sql"
