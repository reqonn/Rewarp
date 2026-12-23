# Signs programs in place. Without a certificate it leaves them as they are.
#   tools/sign.ps1 <file>...     needs CERT_B64 and CERT_PASSWORD
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrEmpty($env:CERT_B64)) { Write-Host 'No signing cert configured, skipping.'; exit 0 }
$cert = Join-Path ([IO.Path]::GetTempPath()) "cert-$PID.pfx"
try {
    [IO.File]::WriteAllBytes($cert, [Convert]::FromBase64String($env:CERT_B64))
    $signtool = (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe' | Sort-Object FullName -Descending | Select-Object -First 1).FullName
    foreach ($file in $args) {
        & $signtool sign /f $cert /p $env:CERT_PASSWORD /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $file
        if ($LASTEXITCODE -ne 0) { exit 1 }
    }
} finally {
    Remove-Item $cert -ErrorAction SilentlyContinue
}
