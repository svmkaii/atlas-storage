param([switch]$BrowserTests)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
npm ci
if ($LASTEXITCODE -ne 0) { throw 'Installation npm échouée' }
npm run build
if ($LASTEXITCODE -ne 0) { throw 'Compilation frontend échouée' }
npm run test:unit
if ($LASTEXITCODE -ne 0) { throw 'Tests de mesures frontend échoués' }
cargo fmt --all --check
if ($LASTEXITCODE -ne 0) { throw 'Formatage Rust invalide' }
cargo test -p atlas-core --locked
if ($LASTEXITCODE -ne 0) { throw 'Tests moteur échoués' }
cargo check -p atlas-storage --locked
if ($LASTEXITCODE -ne 0) { throw 'Vérification desktop échouée' }
cargo test -p atlas-storage --lib --locked
if ($LASTEXITCODE -ne 0) { throw 'Tests du pont Tauri échoués' }
cargo clippy -p atlas-core -p atlas-storage --all-targets --locked -- -D warnings
if ($LASTEXITCODE -ne 0) { throw 'Vérification Clippy échouée' }
if ($BrowserTests) {
    npx playwright install chromium
    if ($LASTEXITCODE -ne 0) { throw 'Installation du navigateur de test échouée' }
    npm run test:e2e
    if ($LASTEXITCODE -ne 0) { throw 'Tests interface et accessibilité échoués' }
}
