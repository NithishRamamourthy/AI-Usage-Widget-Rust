param(
    [switch]$Test,
    [switch]$Smoke,
    [switch]$Run,
    [switch]$Package   # dist\AIUsageWidget-Rust-<version>.zip: the exe with its skins, themes and prompts
)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

# Auto-locate user-space cargo and portable llvm-mingw if not already on PATH
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) {
    $env:PATH = "$cargoBin;$env:PATH"
}

$mingwRoot = Join-Path $env:USERPROFILE '.local\rust-gnu\llvm-mingw'
if (Test-Path $mingwRoot) {
    $mingwBin = Get-ChildItem $mingwRoot -Directory -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName 'bin' } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
    if ($mingwBin) {
        $env:PATH = "$mingwBin;$env:PATH"
    }
}

Push-Location $here
try {
    if ($Test) {
        Write-Host "==> Running Rust unit tests..." -ForegroundColor Cyan
        & cargo test
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "==> Building native release binary (ai-usage-widget.exe)..." -ForegroundColor Cyan
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $exe = Join-Path $here 'target\release\ai-usage-widget.exe'
    Write-Host "==> Built: $exe" -ForegroundColor Green

    if ($Smoke) {
        Write-Host "==> Running offline smoke test (AIW_SMOKE=1)..." -ForegroundColor Cyan
        $env:AIW_SMOKE = '1'
        $env:AIW_SMOKE_MS = '1200'
        & $exe
        $code = $LASTEXITCODE
        Remove-Item Env:\AIW_SMOKE -ErrorAction SilentlyContinue
        Remove-Item Env:\AIW_SMOKE_MS -ErrorAction SilentlyContinue
        if ($code -ne 0) { throw "Smoke run exited with code $code" }
        Write-Host "==> Smoke test passed!" -ForegroundColor Green
    }

    if ($Package) {
        $ver = [regex]::Match((Get-Content (Join-Path $here 'Cargo.toml') -Raw), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
        $dist = Join-Path $here 'dist'
        $stage = Join-Path $dist 'AIUsageWidget'
        if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
        New-Item -ItemType Directory -Force $stage | Out-Null
        Copy-Item $exe $stage
        foreach ($f in 'chat-prompt.md', 'clawd-session-prompt.md', 'tasks-prompt.md', 'README.md', 'LICENSE', 'THIRD_PARTY_NOTICES.md') {
            Copy-Item (Join-Path $here $f) $stage
        }
        Copy-Item (Join-Path $here 'skins') (Join-Path $stage 'skins') -Recurse
        Copy-Item (Join-Path $here 'themes') (Join-Path $stage 'themes') -Recurse
        $zip = Join-Path $dist "AIUsageWidget-Rust-$ver.zip"
        Compress-Archive -Path $stage -DestinationPath $zip
        Copy-Item $exe (Join-Path $dist 'ai-usage-widget.exe')   # the release asset the widget updates itself from
        Write-Host "==> Packaged: $zip" -ForegroundColor Green
    }

    if ($Run) {
        Start-Process -FilePath $exe
    }
} finally {
    Pop-Location
}
