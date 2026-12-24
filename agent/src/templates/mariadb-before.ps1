# Hangar Backup: exports every MariaDB or MySQL database before the backup.
# The job backs up the folder "export\mariadb" beside "hooks".
# No password belongs in here. If the database asks for one, put a file "my.cnf" beside this
# program, as the manual of the database says.
$ErrorActionPreference = 'Stop'
$out = Join-Path $PSScriptRoot '..\export\mariadb'
New-Item -ItemType Directory -Force $out | Out-Null
$dump = @('MariaDB *\bin\mariadb-dump.exe', 'MariaDB *\bin\mysqldump.exe', 'MySQL\*\bin\mysqldump.exe') |
    ForEach-Object { Get-ChildItem "$env:ProgramFiles\$_" -ErrorAction SilentlyContinue } |
    Sort-Object -Property @{ Descending = $true; Expression = {
            # The version in the name of the folder above "bin": 11.4 is newer than 9.1.
            if ($_.Directory.Parent.Name -match '\d+(\.\d+)+') { [version]$matches[0] } else { [version]'0.0' }
        } }, Name |
    Select-Object -First 1
if (-not $dump) { exit 3 }
# Only the file beside this program is read: others may put one where the program looks by itself,
# such as C:\my.cnf. It has to be the first option.
$own = Join-Path $PSScriptRoot 'my.cnf'
$options = @('--no-defaults')
if (Test-Path -LiteralPath $own) { $options = @("--defaults-file=$own") }
$options += '--all-databases', '--single-transaction', '--routines', '--events', "--result-file=$out\all.sql.part"
& $dump.FullName $options
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Move-Item -Force "$out\all.sql.part" "$out\all.sql"
