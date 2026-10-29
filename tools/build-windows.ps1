# Builds the Windows installers of BASIR Station on a Windows 10/11 PC.
#   powershell -ExecutionPolicy Bypass -File tools\build-windows.ps1
# Needs once: Rust (https://rustup.rs, with "Desktop development with C++" from Visual Studio
# Build Tools) and Node.js 20 LTS. WebView2 is already part of Windows 10/11.
# Output: target\release\bundle\nsis\*.exe and target\release\bundle\msi\*.msi
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "Rust is not installed: https://rustup.rs" }
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { throw "Node.js is not installed: https://nodejs.org" }
npm ci
cargo test -p station-core
npx tauri build
Get-ChildItem target\release\bundle\nsis\*.exe, target\release\bundle\msi\*.msi | ForEach-Object { Write-Host "built:" $_.FullName }
