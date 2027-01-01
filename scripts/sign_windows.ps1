# Run only in the release packaging job, after checking the exact build commit.
# The certificate and its password are supplied only to this step.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
if ($env:WINDOWS_SIGNING_THUMBPRINT -notmatch '^[A-Fa-f0-9]{40}$' -or
    !$env:WINDOWS_PFX_BASE64 -or !$env:WINDOWS_PFX_PASSWORD) {
    throw 'Windows publisher signing is enabled but its certificate settings are incomplete.'
}
$source = Get-Item -LiteralPath $Installer
if ($source.Name -notlike '*-setup.exe' -or $source.LinkType -or $source.PSIsContainer) {
    throw 'Expected a regular NSIS installer.'
}
$tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
    Sort-Object FullName -Descending | Select-Object -First 1
if (!$tool) { throw 'Install the Windows SDK signing tools.' }
$store = 'Fairway-' + [guid]::NewGuid().ToString('N')
$location = "Cert:\CurrentUser\$store"
$temp = Join-Path ([IO.Path]::GetTempPath()) "$store.pfx"
try {
    $temporaryStore = [Security.Cryptography.X509Certificates.X509Store]::new($store, 'CurrentUser')
    try { $temporaryStore.Open('ReadWrite') } finally { $temporaryStore.Dispose() }
    [IO.File]::WriteAllBytes($temp, [Convert]::FromBase64String($env:WINDOWS_PFX_BASE64))
    $password = ConvertTo-SecureString $env:WINDOWS_PFX_PASSWORD -AsPlainText -Force
    Remove-Item Env:WINDOWS_PFX_BASE64, Env:WINDOWS_PFX_PASSWORD
    Import-PfxCertificate -FilePath $temp -CertStoreLocation $location -Password $password | Out-Null
    Remove-Item -LiteralPath $temp -Force
    & $tool.FullName sign /s $store /sha1 $env:WINDOWS_SIGNING_THUMBPRINT /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $source.FullName
    if ($LASTEXITCODE) { throw 'Windows publisher signing failed.' }
    & $tool.FullName verify /pa /all /tw $source.FullName
    if ($LASTEXITCODE) { throw 'Windows signature verification failed.' }
    $signature = Get-AuthenticodeSignature -LiteralPath $source.FullName
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or
        $signature.SignerCertificate.Thumbprint -ne $env:WINDOWS_SIGNING_THUMBPRINT) {
        throw 'Expected a trusted timestamp and the configured publisher certificate.'
    }
} finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Force }
    if (Test-Path $location) {
        Get-ChildItem $location | Where-Object HasPrivateKey | Remove-Item -DeleteKey -Force
        # Only disposable hosted runners are used. Leave the empty store to runner cleanup.
    }
}
