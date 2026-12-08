# Build agy-acc-setup.exe directly on Windows using built-in .NET Framework csc.exe (zero extra tools needed)
$ErrorActionPreference = 'Stop'
$ScriptDir = $PSScriptRoot
$SrcDir = Join-Path $ScriptDir 'src'
$FwDir = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
if (-not (Test-Path $FwDir)) {
    $FwDir = Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319'
}
$Csc = Join-Path $FwDir 'csc.exe'

Write-Host '=== Building agy-acc for Windows ===' -ForegroundColor Cyan

& $Csc /nologo /optimize+ /target:exe /platform:anycpu `
    /r:"$FwDir\System.dll" `
    /r:"$FwDir\System.Core.dll" `
    /r:"$FwDir\System.IO.Compression.dll" `
    /win32icon:"$SrcDir\agy-acc.ico" `
    /win32manifest:"$SrcDir\app.manifest" `
    /out:"$SrcDir\agy-acc.exe" `
    "$SrcDir\AgyAcc.cs"
if ($LASTEXITCODE -ne 0) { throw 'Failed to compile AgyAcc.cs' }

& $Csc /nologo /optimize+ /target:winexe /platform:anycpu `
    /r:"$FwDir\System.dll" `
    /r:"$FwDir\System.Core.dll" `
    /r:"$FwDir\System.Drawing.dll" `
    /r:"$FwDir\System.Windows.Forms.dll" `
    /win32icon:"$SrcDir\agy-acc.ico" `
    /win32manifest:"$SrcDir\app.manifest" `
    /resource:"$SrcDir\agy-acc.exe,agy-acc.exe" `
    /resource:"$SrcDir\agy-acc.ico,agy-acc.ico" `
    /resource:"$SrcDir\agy-acc-launcher.ps1,agy-acc-launcher.ps1" `
    /out:"$ScriptDir\agy-acc-setup.exe" `
    "$SrcDir\Installer.cs"
if ($LASTEXITCODE -ne 0) { throw 'Failed to compile Installer.cs' }

Remove-Item "$SrcDir\agy-acc.exe" -Force -ErrorAction SilentlyContinue
Write-Host "Built successfully: $ScriptDir\agy-acc-setup.exe" -ForegroundColor Green
