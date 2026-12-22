[CmdletBinding()]
param(
    [switch]$IncludeSymbolicLink,
    [switch]$IncludeSparseFile
)

# Ce script ne touche qu'un nouveau dossier aléatoire sous le répertoire Temp.
# Il ne modifie aucune application, partition, clé de registre ni donnée existante.
$ErrorActionPreference = 'Stop'
$fixtureRoot = Join-Path ([IO.Path]::GetTempPath()) ('AtlasStorage-Fixture-' + [guid]::NewGuid().ToString('N'))
if (Test-Path -LiteralPath $fixtureRoot) { throw 'Le dossier de test existe déjà.' }
New-Item -ItemType Directory -Path $fixtureRoot | Out-Null

function Add-TestFile([string]$RelativePath, [byte[]]$Content) {
    $destination = Join-Path $fixtureRoot $RelativePath
    New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($destination)) | Out-Null
    [IO.File]::WriteAllBytes($destination, $Content)
    return $destination
}

$utf8 = [Text.UTF8Encoding]::new($false)
$duplicateBytes = $utf8.GetBytes(('ATLAS fixture de doublon; aucune donnee personnelle.' + "`n") * 2048)
$original = Add-TestFile 'Documents\original.txt' $duplicateBytes
$copy = Add-TestFile 'AutreDossier\copie.txt' $duplicateBytes
$different = Add-TestFile 'Versions\original.txt' ($utf8.GetBytes('Meme nom, contenu different.'))
$save = Add-TestFile 'JeuExemple\Saves\sauvegarde.dat' ($utf8.GetBytes('Sauvegarde de test a conserver.'))
$config = Add-TestFile 'JeuExemple\config.ini' ($utf8.GetBytes('[test]' + "`n" + 'fixture=true'))
$video = Add-TestFile 'Medias\capture.mp4' ([byte[]]::new(1024 * 1024))
$archive = Add-TestFile 'Telechargements\archive.zip' ($utf8.GetBytes('Format factice pour classification par extension; pas une vraie archive.'))
$deepRelative = 'Profondeur'
1..24 | ForEach-Object { $deepRelative = Join-Path $deepRelative ('niveau' + $_) }
$deep = Add-TestFile (Join-Path $deepRelative 'profond.txt') ($utf8.GetBytes('Fichier de profondeur controlee.'))
$hardLink = Join-Path $fixtureRoot 'Documents\lien-physique.txt'
New-Item -ItemType HardLink -Path $hardLink -Target $original | Out-Null

$linkStatus = 'non demande'
if ($IncludeSymbolicLink) {
    try {
        New-Item -ItemType SymbolicLink -Path (Join-Path $fixtureRoot 'LienVersDocuments') -Target (Join-Path $fixtureRoot 'Documents') | Out-Null
        $linkStatus = 'cree'
    } catch { $linkStatus = 'indisponible: activer le mode developpeur ou les droits appropries pour ce test' }
}

$sparseStatus = 'non demande'
if ($IncludeSparseFile) {
    $sparsePath = Add-TestFile 'Allocation\fichier-sparse.bin' ([byte[]]::new(0))
    & fsutil sparse setflag $sparsePath | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Impossible de configurer le fichier sparse de test.' }
    $stream = [IO.File]::Open($sparsePath, [IO.FileMode]::Open, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $stream.SetLength(1GB) } finally { $stream.Dispose() }
    $sparseStatus = 'cree: taille logique 1 Gio, taille allouee a mesurer'
}

$manifest = [ordered]@{
    fixture = $true
    createdAt = [DateTime]::UtcNow.ToString('o')
    root = $fixtureRoot
    duplicates = @($original, $copy)
    sameNameDifferentContent = $different
    hardLink = $hardLink
    protectedPersonalExample = $save
    symbolicLink = $linkStatus
    sparseFile = $sparseStatus
    note = 'Tous les fichiers sont generes; ne pas utiliser les donnees personnelles pour les tests destructifs.'
}
$manifestPath = Join-Path $fixtureRoot 'atlas-fixture.json'
$manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding UTF8
$manifest | ConvertTo-Json -Depth 5
