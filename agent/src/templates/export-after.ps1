# Hangar Backup: empties the export of KIND after the backup.
$out = Join-Path $PSScriptRoot '..\export\KIND'
if (-not (Test-Path -LiteralPath $out)) { exit 0 }
Get-ChildItem -LiteralPath $out -Force | Remove-Item -Force -Recurse -ErrorAction SilentlyContinue
# What is left is told, and the program runs again.
if (Get-ChildItem -LiteralPath $out -Force) { exit 1 }
exit 0
