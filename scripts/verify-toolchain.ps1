$ErrorActionPreference = "Stop"

. (Join-Path $PSScriptRoot "env.ps1")

function Assert-Tool {
    param(
        [Parameter(Mandatory = $true)][string]$Command,
        [string[]]$Arguments = @()
    )
    if (-not (Get-Command $Command -ErrorAction SilentlyContinue)) {
        throw "Required toolchain command '$Command' not found on PATH"
    }
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $global:LASTEXITCODE = 0
    try {
        $output = & $Command @Arguments
        $ok = $?
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    if (-not $ok -or $code -ne 0) {
        throw "Toolchain check failed for '$Command' (ok=$ok, exitCode=$code)"
    }
    $output | ForEach-Object { Write-Host $_ }
}

Assert-Tool "rustc" @("--version")
Assert-Tool "cargo" @("--version")
Assert-Tool "cl"
Assert-Tool "cmake" @("--version")

Write-Host "OCCT_PREFIX=$env:OCCT_PREFIX"
Write-Host "OCCT_DIR=$env:OCCT_DIR"
Write-Host "LIBCLANG_PATH=$env:LIBCLANG_PATH"
Write-Host "TOOLCHAIN OK"
exit 0
