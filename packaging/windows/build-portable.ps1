param(
    [string]$Version = "0.1.3-alpha",
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"

$Root = Resolve-Path "$PSScriptRoot\..\.."
Set-Location $Root

if (-not $SkipBuild) {
    cargo build --release --bins
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$Dist = Join-Path $Root "dist"
$StageName = "retrono-$Version-windows-x64-portable"
$Stage = Join-Path $Dist $StageName
$Zip = Join-Path $Dist "$StageName.zip"

if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
if (Test-Path $Zip) { Remove-Item -Force $Zip }
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "data\artwork") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "data\backups") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $Stage "data\tmp") | Out-Null

Copy-Item "target\release\retrono.exe" $Stage
Copy-Item "target\release\retrono-server.exe" $Stage
Copy-Item "target\release\retrono-bridge.exe" $Stage
Copy-Item "README.md" $Stage
Copy-Item "LICENSE" $Stage
Copy-Item "NOTICE" $Stage
Copy-Item "THIRD_PARTY_LICENSES.md" $Stage
Set-Content -Path (Join-Path $Stage "portable.marker") -Value "retrono-portable=1" -NoNewline

Compress-Archive -Path "$Stage\*" -DestinationPath $Zip -CompressionLevel Optimal
Remove-Item -Recurse -Force $Stage
Write-Host "Created portable package: $Zip"
