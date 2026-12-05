# Windows-service smoke test (run from an ELEVATED PowerShell, after
# `cargo build --release`):
#   --install -> sc start -> wait for /health -> POST /ocr -> sc stop (graceful)
#   -> --uninstall (twice: the second run covers the "not installed" branch).
#
# Config delivery: the SCM starts the service with CWD=System32, so every path
# must be absolute. This build of sc.exe has no `config ... env`, and the SCM
# hands a service its environment from the machine (registry) environment, so
# we deliver the config as MACHINE env vars via `setx /M`. The service process
# reads them at start (verified empirically). They are removed again on exit
# (see the finally block) so the machine is left clean.
#
# Note: in service mode the process logs next to the exe (base dir = exe dir),
# so the log lives under target\release\logs, not under the project root.
#
# Robustness notes (learned from live runs):
# - This script must NOT depend on the CWD or on $PSScriptRoot: when launched
#   as `powershell -Command "& '<path>\service_smoke.ps1'"` the CWD is
#   System32 and $PSScriptRoot is empty. The project directory is derived
#   from $PSCommandPath (which is set for an invoked script file) and is the
#   base for ALL absolute paths.
# - Machine env vars are removed with `reg delete` (`setx name /D` is not a
#   valid setx invocation and leaves the variable in place).
# - `sc.exe` on this machine prints localized labels, so the state is parsed
#   from the LAST line ("STATE : <n>  <WORD>"), never with a first-match regex
#   (the first ": number word" in the output is the TYPE line).
# - Every step is appended (flushed) to svc_smoke_run.log in the project dir,
#   so diagnostics survive even if the outer console capture is lost.
#
# Usage (elevated): powershell -ExecutionPolicy Bypass -File service_smoke.ps1
$ErrorActionPreference = "Stop"

# --- resolve the project directory robustly (CWD may be System32) ---
$scriptFile = $PSCommandPath
if (-not $scriptFile) { $scriptFile = Join-Path $PSScriptRoot "service_smoke.ps1" }
if (-not $scriptFile -or -not (Test-Path $scriptFile)) {
    # Last resort: we are CWD-relative (invoked as a plain command from here).
    $scriptFile = Join-Path (Get-Location).Path "service_smoke.ps1"
}
if (-not (Test-Path $scriptFile)) {
    throw "cannot locate service_smoke.ps1 (CWD=$(Get-Location), PSCommandPath='$PSCommandPath')"
}
$absRoot = Split-Path (Resolve-Path $scriptFile).Path -Parent
Set-Location $absRoot

$svc = "DocWorks"
$port = 8989
$base = "http://127.0.0.1:$port"

# All artifacts live in the project dir, never in the CWD.
$bin = Join-Path $absRoot "target\release\docworks.exe"
if (-not (Test-Path $bin)) {
    throw "release binary not found: $bin  (run `cargo build --release` first)"
}
$svcLog = Join-Path $absRoot "target\release\logs\docworks.log"
$bodyFile = Join-Path $absRoot "svc_smoke_body.json"
$respFile = Join-Path $absRoot "svc_smoke.json"
$runLog = Join-Path $absRoot "svc_smoke_run.log"

# Step logger: console + self-flushing file (Add-Content opens and closes the
# file per call, so nothing is lost on a later throw).
function Say([string]$msg) {
    Write-Host $msg
    Add-Content -Path $runLog -Value $msg -Encoding utf8
}

# Machine env vars we set below are removed on exit, even on failure.
$machineEnvNames = @()

# Current service state as "<n> <WORD>" (e.g. "4 RUNNING", "1 STOPPED"),
# parsed from the LAST line of `sc query` (the localized label line).
function Get-SvcState([string]$name) {
    $lines = (& sc.exe query $name 2>&1 | Out-String) -split "`r?`n"
    for ($i = $lines.Count - 1; $i -ge 0; $i--) {
        if ($lines[$i] -match ":\s*(\d+)\s+(\w+)\s*$") { return ($Matches[1] + " " + $Matches[2]) }
    }
    return ""
}

function Wait-ForState([string]$want, [int]$seconds) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
        if ((Get-SvcState $svc) -eq $want) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return $false
}

try {
    if (Test-Path $runLog) { Remove-Item $runLog -Force }
    Say "=== service smoke: $svc on port $port (project: $absRoot) ==="

    # --- clean state: best-effort stop (also clears a stale START_PENDING
    # left by a previous killed run) then uninstall ---
    & sc.exe stop $svc *> $null
    $u = & $bin --uninstall 2>&1
    Say ("uninstall (pre-cleanup, exit $LASTEXITCODE): " + (($u | Out-String).Trim()))

    # --- install ---
    $i = & $bin --install 2>&1
    Say ("install (exit $LASTEXITCODE): " + (($i | Out-String).Trim()))
    if ($LASTEXITCODE -ne 0) { throw "--install failed (exit $LASTEXITCODE)" }

    # --- deliver config as machine env vars (setx /M; sc has no `config env`) ---
    $envPairs = @(
        "DOCWORKS_FILE_ROOT=$absRoot",
        "DOCWORKS_FONTS_DIR=$absRoot\fonts",
        "DOCWORKS_OCR_MODELS_DIR=$absRoot\models",
        "DOCWORKS_OCR_POOL_SIZE=1",
        "DOCWORKS_PORT=$port",
        "RUST_LOG=info",
        "DOCWORKS_PDFIUM_PATH=$absRoot\pdfium\bin\pdfium.dll"
    )
    foreach ($p in $envPairs) {
        $eq = $p.IndexOf("=")
        $name = $p.Substring(0, $eq)
        $val  = $p.Substring($eq + 1)
        & setx /M $name $val *> $null
        if ($LASTEXITCODE -ne 0) { throw "setx /M $name failed (exit $LASTEXITCODE)" }
        $machineEnvNames += $name
    }
    Say "  OK   machine env configured: $($machineEnvNames -join ', ')"
    # Give the SCM a beat to observe the registry env change before it spawns
    # the service (empirically instant, but cheap insurance against flakes).
    Start-Sleep -Seconds 1

    # --- start and wait for /health ---
    $scStart = & sc.exe start $svc 2>&1
    Say ("sc start (exit $LASTEXITCODE): " + (($scStart | Out-String).Trim()))
    if ($LASTEXITCODE -ne 0) {
        Get-Content $svcLog -Tail 30 -ErrorAction SilentlyContinue | ForEach-Object { Say ("  | " + $_) }
        throw "sc start failed (exit $LASTEXITCODE)"
    }

    $deadline = (Get-Date).AddSeconds(240)
    $healthy = $false
    while ((Get-Date) -lt $deadline) {
        try {
            $h = & curl.exe -s --max-time 5 -o NUL -w "%{http_code}" "$base/health"
            if ($h -eq "200") { $healthy = $true; break }
        } catch {}
        Start-Sleep -Seconds 2
    }
    if (-not $healthy) {
        Say "  FAIL service never became healthy; state: $(Get-SvcState $svc); last log lines:"
        Get-Content $svcLog -Tail 30 -ErrorAction SilentlyContinue | ForEach-Object { Say ("  | " + $_) }
        throw "service smoke failed at health check"
    }
    Say "  OK   GET /health is 200 (state: $(Get-SvcState $svc))"

    # --- one real endpoint: OCR on a fixture image ---
    [IO.File]::WriteAllText($bodyFile, '{"file":"tests/fixtures/sample_invoice.png"}', [Text.UTF8Encoding]::new($false))
    $code = & curl.exe -s --max-time 180 -o $respFile -w "%{http_code}" -X POST -H "Content-Type: application/json" -d "@$bodyFile" "$base/ocr"
    if ($code -ne "200") {
        $body = if (Test-Path $respFile) { (Get-Content $respFile -Raw -ErrorAction SilentlyContinue) } else { "(no response body)" }
        Get-Content $svcLog -Tail 30 -ErrorAction SilentlyContinue | ForEach-Object { Say ("  | " + $_) }
        throw "POST /ocr expected 200, got $code (curl exit $LASTEXITCODE); body: $body"
    }
    $ocr = (Get-Content $respFile -Raw -ErrorAction SilentlyContinue)
    if (-not ($ocr -match '"text"')) {
        throw "POST /ocr returned 200 but no 'text' field: $ocr"
    }
    Say "  OK   POST /ocr returned OCR text (first 100 chars): $(($ocr.Substring(0, [Math]::Min(100, $ocr.Length))).Replace("`n", " "))"

    # --- graceful stop: `sc stop` must be answered (the service flips SHUTDOWN
    # and exits the serve loop cleanly, no SCM timeout / forced kill) ---
    $scStop = & sc.exe stop $svc 2>&1
    Say ("sc stop (exit $LASTEXITCODE): " + (($scStop | Out-String).Trim()))
    if ($LASTEXITCODE -ne 0) {
        Get-Content $svcLog -Tail 30 -ErrorAction SilentlyContinue | ForEach-Object { Say ("  | " + $_) }
        throw "sc stop failed (exit $LASTEXITCODE) - service does not accept Stop"
    }
    if (-not (Wait-ForState "1 STOPPED" 60)) {
        Say "  FAIL state after 60 s: $(Get-SvcState $svc)"
        Get-Content $svcLog -Tail 30 -ErrorAction SilentlyContinue | ForEach-Object { Say ("  | " + $_) }
        throw "service did not reach STOPPED within 60 s (state: $(Get-SvcState $svc))"
    }
    Say "  OK   service stopped gracefully (STATE: 1 STOPPED)"

    # --- log file must exist under the exe dir (service base dir) ---
    if ((Test-Path $svcLog) -and ((Get-Content $svcLog -Tail 40 -ErrorAction SilentlyContinue) -join " " -match "docworks слушает адрес")) {
        Say "  OK   log file: $svcLog (contains startup lines)"
    } else {
        Say "  WARN log file missing or without startup lines: $svcLog"
    }

    # --- uninstall, then again to cover the "not installed" branch ---
    $u1 = & $bin --uninstall 2>&1
    Say ("uninstall (exit $LASTEXITCODE): " + (($u1 | Out-String).Trim()))
    if ($LASTEXITCODE -ne 0) { throw "--uninstall failed (exit $LASTEXITCODE)" }
    $u2 = & $bin --uninstall 2>&1
    Say ("uninstall again / not-installed branch (exit $LASTEXITCODE): " + (($u2 | Out-String).Trim()))
    if ($LASTEXITCODE -ne 0) { throw "second --uninstall (not-installed branch) failed" }

    Remove-Item $respFile, $bodyFile -ErrorAction SilentlyContinue
    Say "SERVICE SMOKE OK"
}
finally {
    # Always leave the machine clean: unregister the service (idempotent) and
    # remove the machine env vars we set above. `setx /M name /D` is NOT a valid
    # deletion - use `reg delete` on the machine environment key instead.
    try { & $bin --uninstall *> $null } catch {}
    foreach ($n in $machineEnvNames) {
        try {
            & reg delete "HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment" /v $n /f *> $null
        } catch {}
    }
}
