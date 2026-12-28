param(
    [string]$Version = '',
    [string]$Message = '',
    [switch]$NoPush
)
$ErrorActionPreference = 'Stop'
$repo = 'minhhoang140800/Glance'
$root = $PSScriptRoot
Set-Location -LiteralPath $root
$utf8 = [Text.UTF8Encoding]::new($false)

# 0. Prepare local Rust GNU + MinGW + Inno Setup environment (same as scripts/env.sh)
$mingwBin = if ($env:GLANCE_MINGW) { $env:GLANCE_MINGW } else { 'D:\GlanceTools\mingw64\bin' }
$rustBin = if ($env:GLANCE_RUST) { $env:GLANCE_RUST } else { Get-ChildItem -Directory 'C:\Program Files\Rust stable GNU *' | Sort-Object { [version]($_.Name -replace '^Rust stable GNU ', '') } | Select-Object -Last 1 | ForEach-Object { Join-Path $_.FullName 'bin' } }
$innoDirs = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6'),
    'C:\Program Files (x86)\Inno Setup 6',
    'C:\Program Files\Inno Setup 6'
)
$iscc = $innoDirs | ForEach-Object { Join-Path $_ 'ISCC.exe' } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $iscc) { $iscc = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source }
if (-not $iscc) { throw 'ISCC.exe (Inno Setup 6) not found.' }

$env:PATH = "$mingwBin;$rustBin;$(Split-Path -Parent $iscc);$env:PATH"
$env:CC = 'x86_64-w64-mingw32-gcc'
$env:CXX = 'x86_64-w64-mingw32-g++'
$env:AR = 'ar'
$glanceTools = if ($env:GLANCE_TOOLS) { $env:GLANCE_TOOLS } else { 'D:/GlanceTools' }
Copy-Item -LiteralPath (Join-Path $root 'scripts\nomanifest.specs') -Destination (Join-Path $glanceTools 'nomanifest.specs') -Force
$env:RUSTFLAGS = "-C link-self-contained=no -C link-arg=-static -C target-feature=+crt-static -C link-arg=-specs=$glanceTools/nomanifest.specs"

# 1. Determine target version (X.Y.Z)
$cargoPath = Join-Path $root 'Cargo.toml'
$cargoToml = [IO.File]::ReadAllText($cargoPath)
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"(\d+\.\d+\.\d+)"') {
    throw 'Could not read [workspace.package] version from Cargo.toml.'
}
$currentVer = $Matches[1]

$publishedVer = ''
$gh = (Get-Command gh.exe -ErrorAction SilentlyContinue).Source
if ($gh) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $latestTag = (& $gh release view --repo $repo --json tagName --jq '.tagName' 2>$null)
    $ErrorActionPreference = $prevEap
    if ($latestTag -match '^v(\d+\.\d+\.\d+)$') { $publishedVer = $Matches[1] }
}

if ($Version) {
    $Version = $Version.Trim().TrimStart('v', 'V')
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Invalid version '$Version'. Expected X.Y.Z (e.g. 0.1.18)." }
} elseif ($publishedVer -and ([version]$currentVer -le [version]$publishedVer)) {
    $parts = $publishedVer.Split('.') | ForEach-Object { [int]$_ }
    $Version = "$($parts[0]).$($parts[1]).$($parts[2] + 1)"
    Write-Host "Auto-bumping version: $currentVer -> $Version (latest on GitHub: v$publishedVer)" -ForegroundColor Cyan
} else {
    $Version = $currentVer
}

$tag = "v$Version"
Write-Host "==> Preparing Glance $tag..." -ForegroundColor Cyan

# 2. Sync Cargo.toml and Cargo.lock
if ($Version -ne $currentVer) {
    $updatedToml = [Regex]::Replace(
        $cargoToml,
        '(?ms)(^\[workspace\.package\].*?^\s*version\s*=\s*")\d+\.\d+\.\d+(")',
        "`${1}$Version`${2}",
        1
    )
    [IO.File]::WriteAllText($cargoPath, $updatedToml, $utf8)
}
& cargo update --workspace --offline
if ($LASTEXITCODE -ne 0) { throw 'cargo update --workspace --offline failed.' }

# 3. Build release binary and Inno Setup installer locally
$env:CARGO_TARGET_DIR = 'target'
& cargo build --locked --release -p glance
if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed.' }

$distDir = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$exePath = Join-Path $root 'target\release\glance.exe'
$basePath = Join-Path $root 'target\base.id'
$packPath = Join-Path $distDir 'glance.exe.lzms'
$manifestPath = Join-Path $distDir 'Glance-Update.json'
$baseRun = Start-Process -FilePath $exePath -ArgumentList '--base-id', 'installer\redist', 'installer\glance.iss', 'target\base.id' -WorkingDirectory $root -Wait -PassThru
if ($baseRun.ExitCode -ne 0) { throw 'glance.exe --base-id failed. See the Glance log.' }
$baseId = [IO.File]::ReadAllText($basePath).Trim()
if ($baseId -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid base id.' }
$packRun = Start-Process -FilePath $exePath -ArgumentList '--pack', 'target\release\glance.exe', 'dist\glance.exe.lzms' -WorkingDirectory $root -Wait -PassThru
if ($packRun.ExitCode -ne 0) { throw 'glance.exe --pack failed. See the Glance log.' }
$manifest = [ordered]@{
    version = $Version
    base = $baseId
    pack = 'glance.exe.lzms'
    pack_sha256 = (Get-FileHash -LiteralPath $packPath -Algorithm SHA256).Hash.ToLowerInvariant()
    exe_sha256 = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash.ToLowerInvariant()
    exe_size = (Get-Item -LiteralPath $exePath).Length
}
[IO.File]::WriteAllText($manifestPath, (($manifest | ConvertTo-Json -Compress) + "`n"), $utf8)

& $iscc "/DAppVersion=$Version" "/DBaseId=$baseId" (Join-Path $root 'installer\glance.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup build failed.' }

$setupPath = Join-Path $distDir 'Glance-Setup.exe'
$shaPath = Join-Path $distDir 'Glance-Setup.exe.sha256'
if (-not (Test-Path -LiteralPath $setupPath)) { throw 'dist\Glance-Setup.exe was not created.' }

$sha256 = (Get-FileHash -LiteralPath $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText($shaPath, "$sha256  Glance-Setup.exe`n", $utf8)
Write-Host "Built Glance-Setup.exe ($([math]::Round((Get-Item $setupPath).Length / 1MB, 2)) MB) | SHA-256: $sha256" -ForegroundColor Green

if ($NoPush) {
    Write-Host 'Build ready (-NoPush set, skipping Git push & GitHub Release).' -ForegroundColor Yellow
    return
}

# 4. Commit & push to main
if (-not $Message) { $Message = "Glance $Version" }
& git add -A
$status = & git status --porcelain
if ($status) {
    & git commit -m $Message
    if ($LASTEXITCODE -ne 0) { throw 'git commit failed.' }
}
& git push origin main
if ($LASTEXITCODE -ne 0) { throw 'git push origin main failed.' }

# 5. Create GitHub Release immediately (0s CI wait)
if (-not $gh) { throw 'gh CLI not found. Install GitHub CLI to publish instant releases.' }
$prevEap = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
& $gh auth status 2>&1 | Out-Null
$ghAuthed = ($LASTEXITCODE -eq 0)
$ErrorActionPreference = $prevEap
if (-not $ghAuthed) { throw 'gh CLI is not signed in. Run: gh auth login' }

$prevEap = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
& $gh release view $tag --repo $repo 2>&1 | Out-Null
$relExists = ($LASTEXITCODE -eq 0)
if ($relExists) {
    & $gh release upload $tag $setupPath $shaPath $packPath $manifestPath --repo $repo --clobber
} else {
    & $gh release create $tag $setupPath $shaPath $packPath $manifestPath --repo $repo --target main --generate-notes
}
$ghExit = $LASTEXITCODE
$ErrorActionPreference = $prevEap
if ($ghExit -ne 0) { throw "Failed to publish GitHub Release $tag." }

Write-Host "==> Published Glance $tag! App can Check for updates immediately." -ForegroundColor Green
