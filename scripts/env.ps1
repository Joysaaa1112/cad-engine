$ErrorActionPreference = "Stop"

function Add-PathEntry {
    param([Parameter(Mandatory = $true)][string]$Dir)
    if (-not (Test-Path $Dir)) {
        return
    }
    $normalized = $Dir.TrimEnd('\')
    $entries = @($env:PATH -split ';' | Where-Object { $_ -ne '' -and $_.TrimEnd('\') -ine $normalized })
    $env:PATH = (@($Dir) + $entries) -join ';'
}

# 1. Import x64 MSVC environment from VS 18 Community if cl.exe is not already on PATH
if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $vsDevCmd = "C:\Program Files\Microsoft Visual Studio\18\Community\Common7\Tools\VsDevCmd.bat"
    if (-not (Test-Path $vsDevCmd)) {
        throw "Visual Studio 18 Community VsDevCmd.bat not found at: $vsDevCmd"
    }
    $envLines = cmd /c "`"$vsDevCmd`" -arch=x64 -host_arch=x64 -no_logo >nul && set"
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to initialize MSVC x64 environment via $vsDevCmd (exit code $LASTEXITCODE)"
    }
    foreach ($line in $envLines) {
        $eqIdx = $line.IndexOf('=')
        if ($eqIdx -gt 0) {
            $name = $line.Substring(0, $eqIdx)
            $value = $line.Substring($eqIdx + 1)
            [System.Environment]::SetEnvironmentVariable($name, $value, 'Process')
        }
    }
}

# 2. Ensure Cargo and VS CMake bin directories are on PATH
Add-PathEntry "$env:USERPROFILE\.cargo\bin"
Add-PathEntry "C:\Program Files\Microsoft Visual Studio\18\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"

# 3. Resolve conda OCCT + libclang Library prefix
if (-not [string]::IsNullOrWhiteSpace($env:CONDA_OCCT_LIBRARY)) {
    $occtPrefix = $env:CONDA_OCCT_LIBRARY
} else {
    $condaBase = $null
    if (Get-Command conda -ErrorAction SilentlyContinue) {
        $condaOut = cmd /c "conda info --base 2>nul"
        if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace($condaOut)) {
            $candidate = ($condaOut | Select-Object -First 1).Trim()
            if (Test-Path $candidate) {
                $condaBase = $candidate
            }
        }
        $global:LASTEXITCODE = 0
    }
    if (-not $condaBase) {
        if ($env:CONDA_ROOT -and (Test-Path $env:CONDA_ROOT)) {
            $condaBase = $env:CONDA_ROOT
        } else {
            $condaBase = "D:\Apps\miniconda"
        }
    }
    $occtPrefix = Join-Path $condaBase "envs\cad-engine-deps\Library"
}

$env:OCCT_PREFIX = $occtPrefix
$occtCmakeCandidates = @(
    (Join-Path $occtPrefix "lib\cmake\opencascade"),
    (Join-Path $occtPrefix "cmake")
)
$occtDir = $occtCmakeCandidates | Where-Object { Test-Path (Join-Path $_ "OpenCASCADEConfig.cmake") } | Select-Object -First 1
if (-not $occtDir) {
    $occtDir = $occtCmakeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $occtDir) {
    $occtDir = Join-Path $occtPrefix "lib\cmake\opencascade"
}
$env:OCCT_DIR = $occtDir

$occtBin = Join-Path $occtPrefix "bin"
$env:LIBCLANG_PATH = $occtBin
Add-PathEntry $occtBin

# 4. Fail fast if required OCCT or libclang runtime DLLs are missing
foreach ($dll in @("TKernel.dll", "TKFillet.dll", "libclang.dll")) {
    $dllPath = Join-Path $occtBin $dll
    if (-not (Test-Path $dllPath)) {
        throw "Missing required runtime DLL: $dllPath (OCCT_PREFIX=$occtPrefix). Ensure conda environment 'cad-engine-deps' is created or set CONDA_OCCT_LIBRARY."
    }
}
