param(
  [string]$Vault = (Join-Path $env:USERPROFILE 'My Drive\AI memory')
)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path $Vault)) { throw "Vault not found: $Vault . Run: .\install.ps1 -Vault 'D:\path\to\vault'" }
$ProjectDir = $PSScriptRoot
$InstallDir = Join-Path $env:USERPROFILE '.graphrag'
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Write-Host 'Building release...'
Push-Location $ProjectDir
cargo build --release
Pop-Location
$Exe = Join-Path $ProjectDir 'target\release\mcp_server.exe'
Copy-Item $Exe (Join-Path $InstallDir 'mcp_server.exe') -Force
Write-Host 'mcp_server.exe installed'
$CodexDir = Join-Path $env:USERPROFILE '.codex'
New-Item -ItemType Directory -Force -Path $CodexDir | Out-Null
$Cfg = Join-Path $CodexDir 'config.toml'
if (Test-Path $Cfg) { Copy-Item $Cfg "$Cfg.bak" -Force }
$Lines = @()
if (Test-Path $Cfg) { $Lines = Get-Content $Cfg }
$New = @(); $Skip = $false
foreach ($l in $Lines) {
  # drop our old [mcp_servers.graphrag] table and its sub-tables (e.g. .env)
  if ($l -match '^\s*\[mcp_servers\.graphrag(\.[^\]]*)?\]') { $Skip = $true; continue }
  if ($Skip -and $l -match '^\s*\[') { $Skip = $false }
  if (-not $Skip) { $New += $l }
}
$New += ''
$New += '[mcp_servers.graphrag]'
$ExePath = (Join-Path $InstallDir 'mcp_server.exe').Replace('\','/')
$New += "command = `"$ExePath`""
$New += 'args = []'
$New += ''
$New += '[mcp_servers.graphrag.env]'
$VaultPath = (Resolve-Path $Vault).Path.Replace('\','/')
$New += "GRAPHRAG_VAULT = `"$VaultPath`""
$Utf8 = New-Object System.Text.UTF8Encoding $false
[System.IO.File]::WriteAllLines($Cfg, $New, $Utf8)
Write-Host 'Codex config updated:' $Cfg
Write-Host 'Vault:' $VaultPath
Write-Host 'Check: codex mcp list'
