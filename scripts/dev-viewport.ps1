param(
    [string]$DaemonAddr = "127.0.0.1:8765",
    [switch]$Tauri
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$viewportDir = Join-Path $repoRoot "apps\viewport"

$normalizedAddr = $DaemonAddr.Trim()
$normalizedAddr = $normalizedAddr -replace '^(?i)https?://', ''
$normalizedAddr = $normalizedAddr -replace '^(?i)wss?://', ''
$normalizedAddr = $normalizedAddr.TrimEnd('/')
if ($normalizedAddr -match '^([^/]+)/') {
    $normalizedAddr = $Matches[1]
}
if ([string]::IsNullOrWhiteSpace($normalizedAddr)) {
    throw "DaemonAddr must not be empty."
}

$healthUrl = "http://$normalizedAddr/health"

function Test-DaemonHealthy {
    param([Parameter(Mandatory = $true)][string]$Url)
    try {
        $resp = Invoke-RestMethod -Uri $Url -Method Get -TimeoutSec 2
        return ($null -ne $resp -and $resp.status -eq "ok")
    } catch {
        return $false
    }
}

$envScript = Join-Path $PSScriptRoot "env.ps1"
if ((Test-Path $envScript) -and (-not (Get-Command cargo -ErrorAction SilentlyContinue) -or -not (Get-Command cl.exe -ErrorAction SilentlyContinue) -or [string]::IsNullOrWhiteSpace($env:OCCT_PREFIX))) {
    . $envScript
}
if ([string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
    $env:CARGO_TARGET_DIR = Join-Path $repoRoot "target"
}

$daemonProc = $null
try {
    if (Test-DaemonHealthy -Url $healthUrl) {
        Write-Host "Using already-running cad-engine daemon at http://$normalizedAddr"
    } else {
        Write-Host "Starting cad-engine daemon at http://$normalizedAddr ..."
        $daemonProc = Start-Process -FilePath "cargo" `
            -ArgumentList @("run", "-p", "cad-cli", "--", "daemon", "--addr", $normalizedAddr) `
            -WorkingDirectory $repoRoot `
            -NoNewWindow `
            -PassThru

        $deadline = (Get-Date).AddSeconds(120)
        $ready = $false
        while ((Get-Date) -lt $deadline) {
            if ($daemonProc.HasExited) {
                throw "cad-cli daemon exited early with code $($daemonProc.ExitCode)."
            }
            if (Test-DaemonHealthy -Url $healthUrl) {
                $ready = $true
                break
            }
            Start-Sleep -Milliseconds 250
        }
        if (-not $ready) {
            throw "Timed out waiting for cad-engine daemon health at $healthUrl"
        }
        Write-Host "cad-engine daemon is healthy at $healthUrl"
    }

    $env:CAD_DAEMON_ADDR = $normalizedAddr

    Push-Location $viewportDir
    try {
        if ($Tauri) {
            Write-Host "Launching Tauri v2 desktop viewport (CAD_DAEMON_ADDR=$normalizedAddr)..."
            & npx.cmd tauri dev
        } else {
            if ($normalizedAddr -ne "127.0.0.1:8765") {
                Write-Host "Open http://127.0.0.1:5173/?daemon=$normalizedAddr in your browser."
            }
            Write-Host "Launching Vite dev server..."
            & npm.cmd run dev
        }
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    } finally {
        Pop-Location
    }
} finally {
    if ($null -ne $daemonProc -and -not $daemonProc.HasExited) {
        Write-Host "Stopping spawned cad-engine daemon (PID $($daemonProc.Id))..."
        & taskkill.exe /PID $daemonProc.Id /T /F *> $null
        if (-not $daemonProc.HasExited) {
            Stop-Process -Id $daemonProc.Id -Force -ErrorAction SilentlyContinue
        }
    }
}
