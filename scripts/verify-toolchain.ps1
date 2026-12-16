$ErrorActionPreference = "Stop"

. (Join-Path $PSScriptRoot "env.ps1")

function Assert-Tool {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][scriptblock]$Command
    )
    $prevPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $Command
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevPref
    }
    if ($code -ne 0) {
        throw "Toolchain check failed for '$Name' with exit code $code"
    }
    $output | ForEach-Object { Write-Host $_ }
}

Assert-Tool "rustc" { rustc --version }
Assert-Tool "cargo" { cargo --version }
Assert-Tool "cl" { cmd /c "cl 2>&1" }
Assert-Tool "cmake" { cmake --version }

Write-Host "OCCT_PREFIX=$env:OCCT_PREFIX"
Write-Host "OCCT_DIR=$env:OCCT_DIR"
Write-Host "LIBCLANG_PATH=$env:LIBCLANG_PATH"
Write-Host "TOOLCHAIN OK"
exit 0
