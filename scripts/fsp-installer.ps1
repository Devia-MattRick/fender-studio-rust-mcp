#Requires -Version 5.1
<#
.SYNOPSIS
    One-line Windows installer for `fsp` (fender-studio-rust-mcp).
.EXAMPLE
    irm https://github.com/Devia-MattRick/fender-studio-rust-mcp/releases/latest/download/fsp-installer.ps1 | iex
#>
$ErrorActionPreference = 'Stop'

$Repo = 'Devia-MattRick/fender-studio-rust-mcp'
$InstallDir = Join-Path $env:LOCALAPPDATA 'fsp\bin'
$ZipUrl = "https://github.com/$Repo/releases/latest/download/fsp-x86_64-pc-windows-msvc.zip"
$TmpZip = Join-Path $env:TEMP "fsp-install-$([guid]::NewGuid().ToString('N')).zip"

Write-Host "Installing fsp (fender-studio-rust-mcp) into $InstallDir..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

Invoke-WebRequest -Uri $ZipUrl -OutFile $TmpZip -UseBasicParsing
Expand-Archive -Path $TmpZip -DestinationPath $InstallDir -Force
Remove-Item -Path $TmpZip -Force -ErrorAction SilentlyContinue

$UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($UserPath -notlike "*$InstallDir*") {
    $NewPath = if ([string]::IsNullOrWhiteSpace($UserPath)) { $InstallDir } else { "$UserPath;$InstallDir" }
    [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
    $env:Path = "$env:Path;$InstallDir"
    Write-Host "Added $InstallDir to User PATH." -ForegroundColor Green
}

Write-Host "`nfsp installed successfully!" -ForegroundColor Green
Write-Host "Next steps (with Fender Studio Pro 8 closed):" -ForegroundColor Yellow
Write-Host "  1. fsp setup --yes"
Write-Host "  2. fsp mcp install --client antigravity   # or claude-desktop / cursor / vscode"
Write-Host "  3. Open Studio Pro 8 -> External Devices -> Add -> studio-one-mcp -> MCP Bridge"
Write-Host "  4. fsp doctor --json"
