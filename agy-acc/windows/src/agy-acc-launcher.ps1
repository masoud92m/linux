# Antigravity Account Manager (agy-acc) — PowerShell Launcher & Tab Completion
$ErrorActionPreference = 'Continue'
$InstallDir = $PSScriptRoot
$ExePath = Join-Path $InstallDir 'agy-acc.exe'

# Ensure agy-acc directory is in current session PATH immediately
$pathParts = ($env:Path -split ';') | Where-Object { $_ -ne '' }
if (-not ($pathParts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') })) {
    $env:Path = "$InstallDir;$env:Path"
}

# Define fast session alias/function so 'agy-acc' works immediately in this window
function global:agy-acc {
    & $ExePath @args
}

# Register Fish-like Tab Completion for PowerShell 5.1+ / 7+
if (Get-Command Register-ArgumentCompleter -ErrorAction SilentlyContinue) {
    $completer = {
        param($wordToComplete, $commandAst, $cursorPosition)
        $tokens = $commandAst.CommandElements | ForEach-Object { $_.ToString() }
        $subcommands = @('status', 'ls', 'backup', 'new', 'logout', 'switch', 'use', 'export', 'restore', 'rename', 'delete', 'uninstall', 'help')
        $flags = @('-y', '--yes')

        if ($wordToComplete -like '-*') {
            foreach ($f in $flags) {
                if ($f -like "$wordToComplete*") {
                    [System.Management.Automation.CompletionResult]::new($f, $f, 'ParameterName', 'Skip confirmation prompts')
                }
            }
            return
        }

        $nonFlagTokens = @($tokens | Select-Object -Skip 1 | Where-Object { $_ -notlike '-*' })
        if ($nonFlagTokens.Count -eq 0 -or ($nonFlagTokens.Count -eq 1 -and $wordToComplete -ne '' -and $nonFlagTokens[0] -eq $wordToComplete)) {
            foreach ($sc in $subcommands) {
                if ($sc -like "$wordToComplete*") {
                    [System.Management.Automation.CompletionResult]::new($sc, $sc, 'ParameterValue', $sc)
                }
            }
            return
        }

        $sub = $nonFlagTokens[0].ToLowerInvariant()
        if ($sub -in @('switch', 'use', 'sw', 'delete', 'rm', 'remove', 'rename', 'mv')) {
            $backupRoot = Join-Path $env:LOCALAPPDATA 'agy-accounts'
            if (Test-Path $backupRoot) {
                Get-ChildItem -Path $backupRoot -Directory -ErrorAction SilentlyContinue | ForEach-Object {
                    $name = $_.Name
                    if ($name -like "$wordToComplete*") {
                        $quoted = if ($name -match '\s') { "'$name'" } else { $name }
                        [System.Management.Automation.CompletionResult]::new($quoted, $name, 'ParameterValue', $name)
                    }
                }
            }
        }
    }
    Register-ArgumentCompleter -Native -CommandName @('agy-acc', 'agy-acc.exe') -ScriptBlock $completer
}

$Host.UI.RawUI.WindowTitle = 'Antigravity Account Manager (agy-acc)'

# Launch interactive TUI (or pass through arguments if any were given)
& $ExePath @args
