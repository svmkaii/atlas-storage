$ErrorActionPreference = 'Stop'
if (-not $IsWindows -and $PSVersionTable.PSEdition -eq 'Core') { throw 'Exécuter sur Windows' }
Set-Location (Split-Path $PSScriptRoot -Parent)
& (Join-Path $PSScriptRoot 'check.ps1')
npm run desktop:build
if ($LASTEXITCODE -ne 0) { throw 'Packaging échoué' }
$artifacts = Get-ChildItem 'target/release/bundle/nsis/*.exe', 'target/release/bundle/msi/*.msi'
if ($artifacts.Count -lt 2) { throw 'Les installateurs NSIS et MSI attendus ne sont pas tous présents' }
$artifacts | Get-FileHash -Algorithm SHA256 | ForEach-Object {
    '{0}  {1}' -f $_.Hash.ToLowerInvariant(), (Split-Path $_.Path -Leaf)
} | Set-Content -Encoding utf8 'target/release/bundle/SHA256SUMS.txt'
Write-Host 'Installateurs non signés : target/release/bundle/{nsis,msi} ; empreintes dans SHA256SUMS.txt.'
Write-Host 'Tester installation, WebView2 et désinstallation dans une machine Windows isolée avant distribution.'
