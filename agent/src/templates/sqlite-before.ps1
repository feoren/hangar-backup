# Hangar Backup: copies SQLite databases in a consistent state before the backup.
# The job backs up the folder "export\sqlite" beside "hooks".
# Put sqlite3.exe beside this program. This runs as the system, so no program is taken from the
# PATH, where others may have put one.
# Name your databases here, for example: @('C:\apps\notes\notes.db')
$databases = @()
$ErrorActionPreference = 'Stop'
if ($databases.Count -eq 0) { exit 2 }
$sqlite = Join-Path $PSScriptRoot 'sqlite3.exe'
if (-not (Test-Path -LiteralPath $sqlite -PathType Leaf)) { exit 7 }
$out = Join-Path $PSScriptRoot '..\export\sqlite'
New-Item -ItemType Directory -Force $out | Out-Null
$number = 0
foreach ($database in $databases) {
    if (-not (Test-Path -LiteralPath $database -PathType Leaf)) { exit 3 }
    # No link, neither the database nor its folder: whoever may write there could name one that
    # only the system may read.
    foreach ($item in $database, (Split-Path -Parent $database)) {
        if ((Get-Item -LiteralPath $item -Force).LinkType -in 'SymbolicLink', 'Junction') { exit 4 }
    }
    $number++
    $copy = Join-Path $out "$number.db"
    # Read-only: a database opened for writing plays back the journal that lies beside it, which
    # whoever may write there could have made up to delete another file. After a crash of the
    # application this fails until the application has cleaned up itself.
    & $sqlite -readonly -bail -cmd '.timeout 30000' $database ".backup '$copy'"
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
