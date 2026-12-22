# Build the single-file Windows installer: release\Mooring-Setup-<version>.exe
#
# Why not NSIS: the product ships a dark, rounded, DPI-aware window and NSIS draws stock Win32
# controls. WPF compiles to one exe with csc, which the Visual Studio Build Tools on this box
# already ship, so the installer can use the same palette and controls as the app itself.
#
# Payload: the exe cargo built (target\release\mooring-app.exe) is embedded as a managed
# resource and copied to the install folder as Mooring.exe.
#
#   powershell -File crates\mooring-app\installer-win\build-installer.ps1
#   powershell -File ... -SkipBuild        # reuse target\release\mooring-app.exe
#   powershell -File ... -OutDir D:\tmp    # write the setup somewhere else
#
# ASCII only, on purpose: PowerShell 5.1 reads BOM-less UTF-8 as GBK, and a Chinese comment
# turns into mojibake that breaks parsing in ways that look like logic bugs.

param(
    [switch]$SkipBuild,
    [string]$OutDir = '',
    [string]$PayloadExe = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$root = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$crate = Join-Path $root 'crates\mooring-app'
$src = Join-Path $crate 'installer-win'
$releaseDir = if ($OutDir) { $OutDir } else { Join-Path $root 'release' }
$work = Join-Path $root 'target\installer-win'

function Step([string]$text) { Write-Host ''; Write-Host "== $text" -ForegroundColor Cyan }

# ---------------------------------------------------------------- version ----
Step 'read product version'
# The version lives in the workspace root; each crate inherits it via version.workspace = true.
$manifest = Join-Path $root 'Cargo.toml'
$version = $null
$inSection = $false
foreach ($line in Get-Content -LiteralPath $manifest) {
    if ($line -match '^\s*\[') { $inSection = ($line -match '^\s*\[workspace\.package\]') }
    if ($inSection -and $line -match '^\s*version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') {
        $version = $Matches[1]
        break
    }
}
if (-not $version) { throw "cannot read [workspace.package] version from $manifest" }
Write-Host "  version: $version"

# ---------------------------------------------------------------- payload ----
if (-not $PayloadExe) { $PayloadExe = Join-Path $root 'target\release\mooring-app.exe' }
if (-not $SkipBuild) {
    Step 'build the app (release)'
    Push-Location $root
    try {
        & cargo build -p mooring-app --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}
if (-not (Test-Path -LiteralPath $PayloadExe)) { throw "payload not found: $PayloadExe" }
Write-Host ("  payload: {0} ({1:N0} KB)" -f $PayloadExe, ((Get-Item $PayloadExe).Length / 1KB))

# ---------------------------------------------------------------- rclone ----
Step 'locate rclone'
$lockPath = Join-Path $root 'scripts\rclone.lock'
$lockText = Get-Content -LiteralPath $lockPath -Raw -Encoding UTF8
if ($lockText -notmatch '"version"\s*:\s*"([^"]+)"') { throw "cannot read rclone version from $lockPath" }
$rcloneVersion = $Matches[1]
$rcloneExe = Join-Path $root ("target\rclone\{0}\windows-amd64\rclone-v{0}-windows-amd64\rclone.exe" -f $rcloneVersion)
if (-not (Test-Path -LiteralPath $rcloneExe)) {
    throw "rclone.exe not found: $rcloneExe (run python scripts/fetch_rclone.py verify)"
}
$licenseFile = Join-Path $root 'scripts\rclone-LICENSE.txt'
if (-not (Test-Path -LiteralPath $licenseFile)) { throw "rclone license missing: $licenseFile" }
Write-Host ("  rclone: v{0} ({1:N0} KB)" -f $rcloneVersion, ((Get-Item -LiteralPath $rcloneExe).Length / 1KB))

# Compress before embedding: the setup is downloaded, and a 9 MB exe inside an uncompressed
# resource makes a 9 MB installer. GZip brings it back to what an NSIS build weighs.
Step 'compress payload'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$gzPayload = Join-Path $work 'Mooring.exe.gz'
$inStream = [IO.File]::OpenRead($PayloadExe)
$outStream = [IO.File]::Create($gzPayload)
$gzip = New-Object IO.Compression.GZipStream($outStream, [IO.Compression.CompressionMode]::Compress, $true)
$inStream.CopyTo($gzip)
$gzip.Dispose(); $outStream.Dispose(); $inStream.Dispose()
Write-Host ("  packed: {0:N0} KB" -f ((Get-Item $gzPayload).Length / 1KB))
$gzRclone = Join-Path $work 'rclone.exe.gz'
$inStream = [IO.File]::OpenRead($rcloneExe)
$outStream = [IO.File]::Create($gzRclone)
$gzip = New-Object IO.Compression.GZipStream($outStream, [IO.Compression.CompressionMode]::Compress, $true)
$inStream.CopyTo($gzip)
$gzip.Dispose(); $outStream.Dispose(); $inStream.Dispose()
Write-Host ("  packed rclone: {0:N0} KB" -f ((Get-Item $gzRclone).Length / 1KB))

# ---------------------------------------------------------------- compile ----
Step 'locate csc'
$csc = $null
$roslyn = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\MSBuild\Current\Bin\Roslyn\csc.exe'
if (Test-Path -LiteralPath $roslyn) { $csc = $roslyn }
if (-not $csc) {
    $fallback = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
    if (Test-Path -LiteralPath $fallback) { $csc = $fallback }
}
if (-not $csc) { throw 'csc.exe not found: install the .NET Framework 4.x targeting pack or VS Build Tools' }
Write-Host "  csc: $csc"

$framework = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$wpf = Join-Path $framework 'WPF'

Step 'generate version stub'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$stamp = Get-Date -Format 'yyyy-MM-dd HH:mm'
$verCs = Join-Path $work 'Version.g.cs'
@"
// generated by build-installer.ps1 - do not edit
[assembly: System.Reflection.AssemblyVersion("$version.0")]
[assembly: System.Reflection.AssemblyFileVersion("$version.0")]
[assembly: System.Reflection.AssemblyProduct("Mooring")]
[assembly: System.Reflection.AssemblyTitle("Mooring Setup")]
[assembly: System.Reflection.AssemblyDescription("Mooring installer")]

internal static class BuildInfo
{
    public const string Version = "$version";
    public const string Built = "$stamp";
}
"@ | Set-Content -LiteralPath $verCs -Encoding UTF8
Write-Host "  $verCs"

Step 'compile installer'
if (-not (Test-Path -LiteralPath $releaseDir)) { New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null }
$out = Join-Path $releaseDir ("Mooring-Setup-{0}.exe" -f $version)
$sources = @(
    (Join-Path $src 'Program.cs'),
    (Join-Path $src 'InstallerCore.cs'),
    (Join-Path $src 'Ui.cs'),
    (Join-Path $src 'SetupWindow.cs'),
    (Join-Path $src 'SetupWindow.Shell.cs'),
    (Join-Path $src 'SetupWindow.Welcome.cs'),
    (Join-Path $src 'SetupWindow.Progress.cs'),
    (Join-Path $src 'SetupWindow.Result.cs'),
    (Join-Path $src 'SetupWindow.Cancel.cs'),
    $verCs
)

$cscArgs = @(
    '/nologo',
    '/target:winexe',
    '/platform:anycpu',
    '/optimize+',
    '/codepage:65001',
    ("/out:" + $out),
    ('/win32icon:' + (Join-Path $crate 'icons\icon.ico')),
    ('/win32manifest:' + (Join-Path $src 'app.manifest')),
    ('/resource:' + $gzPayload + ',payload.Mooring.exe.gz'),
    ('/resource:' + $gzRclone + ',payload.rclone.exe.gz'),
    ('/resource:' + $licenseFile + ',rclone-LICENSE.txt'),
    ('/reference:' + (Join-Path $wpf 'PresentationFramework.dll')),
    ('/reference:' + (Join-Path $wpf 'PresentationCore.dll')),
    ('/reference:' + (Join-Path $wpf 'WindowsBase.dll')),
    ('/reference:' + (Join-Path $framework 'System.Xaml.dll')),
    ('/reference:' + (Join-Path $framework 'System.dll')),
    ('/reference:' + (Join-Path $framework 'System.Core.dll')),
    ('/reference:' + (Join-Path $framework 'System.Windows.Forms.dll')),
    ('/reference:' + (Join-Path $framework 'System.Drawing.dll'))
) + $sources

& $csc @cscArgs
if ($LASTEXITCODE -ne 0) { throw "csc failed ($LASTEXITCODE)" }

Step 'verify packaged resources'
$raw = [IO.File]::ReadAllBytes($out)
$asm = [System.Reflection.Assembly]::Load($raw)
$names = $asm.GetManifestResourceNames()
foreach ($need in @('payload.Mooring.exe.gz', 'payload.rclone.exe.gz', 'rclone-LICENSE.txt')) {
    if ($names -notcontains $need) { throw "packaged artifact missing: $need" }
}
$stream = $asm.GetManifestResourceStream('payload.rclone.exe.gz')
$gzip = New-Object IO.Compression.GZipStream($stream, [IO.Compression.CompressionMode]::Decompress)
$sha = [Security.Cryptography.SHA256]::Create()
$embeddedHash = (($sha.ComputeHash($gzip) | ForEach-Object { $_.ToString('x2') }) -join '')
$gzip.Dispose(); $stream.Dispose(); $sha.Dispose()
$sourceHash = (Get-FileHash -LiteralPath $rcloneExe -Algorithm SHA256).Hash.ToLower()
if ($embeddedHash -ne $sourceHash) { throw "embedded rclone hash mismatch: $embeddedHash != $sourceHash" }
Write-Host '  packaged resources verified: payload.Mooring.exe.gz, payload.rclone.exe.gz, rclone-LICENSE.txt'

Step 'done'
$file = Get-Item -LiteralPath $out
$hash = (Get-FileHash -LiteralPath $out -Algorithm SHA256).Hash.ToLower()
Write-Host ("  setup      : {0}" -f $file.FullName)
Write-Host ("  size       : {0:N0} bytes" -f $file.Length)
Write-Host ("  sha256     : {0}" -f $hash)
Write-Host ''
Write-Host '  preview    : Mooring-Setup.exe --screenshot out.png --preview welcome'
