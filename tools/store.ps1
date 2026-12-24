# Makes the package for the Microsoft Store: dist/Rewarp-Store.msix.
# Upload it in Partner Center; Microsoft signs it.
#
#   powershell -ExecutionPolicy Bypass -File tools/store.ps1
#   powershell -ExecutionPolicy Bypass -File tools/store.ps1 -Test
#
# -Test makes dist/Rewarp-Test.msix instead, for this PC, as administrator:
#   Add-AppxPackage dist/Rewarp-Test.msix -AllowUnsigned
param([switch]$Test, [string]$Programs = "")
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
Set-Location $root

if (-not $Programs) {
    cargo build --release --locked --bin rewarp --bin rewarp-recorder
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $Programs = Join-Path $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }) "release"
}
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(\d+\.\d+\.\d+)').Groups[1].Value + ".0"
$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1 -ExpandProperty DirectoryName
if (-not $sdk) { throw "makeappx.exe from the Windows SDK was not found" }

$files = Join-Path $root "dist\store"
if (Test-Path $files) { Remove-Item $files -Recurse -Force }
New-Item -ItemType Directory "$files\Assets" | Out-Null
Copy-Item "$Programs\rewarp.exe", "$Programs\rewarp-recorder.exe", "LICENSE" $files

# Every size of the icon that Windows asks for. `share` is how much of the
# picture the icon fills.
Add-Type -AssemblyName System.Drawing
$icon = [System.Drawing.Image]::FromFile("$root\assets\icon.png")
function Save-Icon([string]$name, [int]$width, [int]$height, [double]$share) {
    $picture = New-Object System.Drawing.Bitmap $width, $height
    $draw = [System.Drawing.Graphics]::FromImage($picture)
    $draw.InterpolationMode = "HighQualityBicubic"
    $draw.PixelOffsetMode = "HighQuality"
    $side = [math]::Round([math]::Min($width, $height) * $share)
    $draw.DrawImage($icon, [int](($width - $side) / 2), [int](($height - $side) / 2), [int]$side, [int]$side)
    $draw.Dispose()
    $picture.Save("$files\Assets\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $picture.Dispose()
}
foreach ($scale in 100, 125, 150, 200, 400) {
    $f = $scale / 100
    Save-Icon "Square44x44Logo.scale-$scale" (44 * $f) (44 * $f) 1
    Save-Icon "Square150x150Logo.scale-$scale" (150 * $f) (150 * $f) 0.6
    Save-Icon "StoreLogo.scale-$scale" ([math]::Ceiling(50 * $f)) ([math]::Ceiling(50 * $f)) 1
}
foreach ($size in 16, 24, 32, 48, 256) {
    Save-Icon "Square44x44Logo.targetsize-$size" $size $size 1
    Save-Icon "Square44x44Logo.targetsize-${size}_altform-unplated" $size $size 1
    Save-Icon "Square44x44Logo.targetsize-${size}_altform-lightunplated" $size $size 1
}
$icon.Dispose()

$publisher = "CN=327508BE-A4CA-4E83-9E78-BFCCB40FAAD1"
# Windows only installs a package without a signature with this in its name.
if ($Test) { $publisher += ", OID.2.25.311729368913984317654407730594956997722=1" }
$manifest = (Get-Content "$PSScriptRoot\store.xml" -Raw).Replace("{version}", $version).Replace("{publisher}", $publisher)
[IO.File]::WriteAllText("$files\AppxManifest.xml", $manifest)

function Confirm-Ok([string]$what, $said) { if ($LASTEXITCODE -ne 0) { $said | Write-Output; throw "$what failed" } }
$config = "$root\dist\priconfig.xml"
$said = & "$sdk\makepri.exe" createconfig /cf $config /dq en-US /o
Confirm-Ok "makepri createconfig" $said
# Everything stays in one resources.pri instead of one for each scale.
[xml]$x = Get-Content $config
$x.SelectNodes("//packaging") | ForEach-Object { [void]$_.ParentNode.RemoveChild($_) }
$x.Save($config)
$said = & "$sdk\makepri.exe" new /pr $files /cf $config /mn "$files\AppxManifest.xml" /of "$files\resources.pri" /o
Confirm-Ok "makepri new" $said
Remove-Item $config

$package = "$root\dist\$(if ($Test) { 'Rewarp-Test' } else { 'Rewarp-Store' }).msix"
$said = & "$sdk\makeappx.exe" pack /d $files /p $package /o
Confirm-Ok "makeappx" $said
"$package, version $version, $([math]::Round((Get-Item $package).Length / 1MB, 1)) MB"
