# Windows lib tests need Common Controls v6 for TaskDialogIndirect.
param([switch]$Live)
$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
$oldData = $env:MNEMO_DATA_DIR
try {
    $env:MNEMO_DATA_DIR = Join-Path $env:TEMP ("mnemo-tests-" + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $env:MNEMO_DATA_DIR | Out-Null
    $mt = Get-ChildItem "${env:ProgramFiles(x86)}/Windows Kits/10/bin/*/x64/mt.exe" | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$mt) { throw "Install Windows SDK (mt.exe)" }
    $manifest = Join-Path $env:MNEMO_DATA_DIR "tests.manifest"
    '<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency></assembly>' | Set-Content -Encoding ascii $manifest
    $build = cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-run --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw "cargo test failed to build" }
    $exe = $build | ForEach-Object { ConvertFrom-Json $_ } | Where-Object { $_.executable -and $_.target.name -eq "mnemo_lib" } | Select-Object -ExpandProperty executable -First 1
    if (!$exe) { throw "Test executable missing" }
    & $mt.FullName -manifest $manifest "-outputresource:$exe;#1"
    if ($LASTEXITCODE) { throw "mt.exe failed" }
    & $exe --test-threads=2
    if ($LASTEXITCODE) { throw "Unit tests failed" }
    if ($Live) {
        & $exe viking --include-ignored --test-threads=1
        if ($LASTEXITCODE) { throw "OpenViking tests failed" }
    }
} finally {
    $env:MNEMO_DATA_DIR = $oldData
    Pop-Location
}
