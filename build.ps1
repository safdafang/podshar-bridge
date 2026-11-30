$ErrorActionPreference = 'Stop'

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$flags = @(
    "--remap-path-prefix=$cargoHome=/cargo",
    "--remap-path-prefix=$rustupHome=/rustup",
    "--remap-path-prefix=$PSScriptRoot=/podshar"
)
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f

Push-Location (Join-Path $PSScriptRoot 'src-tauri')
try {
    $ErrorActionPreference = 'Continue'
    npx -y @tauri-apps/cli@2 build
    if ($LASTEXITCODE -ne 0) { throw "build failed: $LASTEXITCODE" }
} finally {
    Pop-Location
}
