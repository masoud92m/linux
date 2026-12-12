# Build portable agy-acc.exe directly on Windows using built-in .NET Framework csc.exe (zero extra tools needed)
$ErrorActionPreference = 'Stop'
$ScriptDir = $PSScriptRoot
$SrcDir = Join-Path $ScriptDir 'src'
$FwDir = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
if (-not (Test-Path $FwDir)) {
    $FwDir = Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319'
}
$Csc = Join-Path $FwDir 'csc.exe'

Write-Host '=== Building portable agy-acc.exe for Windows ===' -ForegroundColor Cyan

& $Csc /nologo /optimize+ /target:exe /platform:anycpu `
    /r:"$FwDir\System.dll" `
    /r:"$FwDir\System.Core.dll" `
    /r:"$FwDir\System.IO.Compression.dll" `
    /win32icon:"$SrcDir\agy-acc.ico" `
    /win32manifest:"$SrcDir\app.manifest" `
    /out:"$ScriptDir\agy-acc.exe" `
    "$SrcDir\AgyAcc.cs"
if ($LASTEXITCODE -ne 0) { throw 'Failed to compile AgyAcc.cs' }

Write-Host "Built successfully: $ScriptDir\agy-acc.exe" -ForegroundColor Green
