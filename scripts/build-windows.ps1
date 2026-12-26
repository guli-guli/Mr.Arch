$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $Root

cargo build --release --locked -p mrarch-app -p mrarch-cli -p mrarch-server
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$StageDir = Join-Path $Root "release\Mr.Arch-0.2.0-windows-x86_64"
$ZipPath  = Join-Path $Root "release\Mr.Arch-0.2.0-windows-x86_64.zip"

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item "$Root\target\release\mrarch-app.exe"    "$StageDir\mrarch-app.exe"
Copy-Item "$Root\target\release\mrarch.exe"        "$StageDir\mrarch.exe"
Copy-Item "$Root\target\release\mrarch-server.exe" "$StageDir\mrarch-server.exe"
Copy-Item "$Root\README.md"                        "$StageDir\README.md"
Copy-Item "$Root\LICENSE-MIT"                      "$StageDir\LICENSE-MIT"
Copy-Item "$Root\LICENSE-APACHE"                   "$StageDir\LICENSE-APACHE"

& "$StageDir\mrarch-app.exe" --smoke-check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -Force

Write-Host "Packaged Windows release: $ZipPath"
