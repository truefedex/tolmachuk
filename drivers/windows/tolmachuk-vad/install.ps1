# Installs the test-signed TolmachukVAD package on THIS machine.
# Run from an elevated PowerShell. Prerequisites: `bcdedit /set testsigning on`
# + reboot, and a package built by build.ps1.
#
# What it changes:
#   1. Adds the per-user WDK test certificate that signed the package to the
#      LocalMachine "Root" and "TrustedPublisher" stores.
#   2. Creates the root-enumerated device ROOT\TolmachukVAD with devcon (adds the
#      driver to the driver store and loads it), or updates its driver if it exists.
# Undo with uninstall.ps1.
param([ValidateSet('Debug', 'Release')] [string] $Configuration = 'Debug')
$ErrorActionPreference = 'Stop'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { throw 'Run this from an elevated PowerShell' }
if ((Get-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Control).SystemStartOptions -notmatch 'TESTSIGNING') {
    throw 'Test signing is not active: run `bcdedit /set testsigning on` and reboot first'
}

$pkg = Join-Path $PSScriptRoot "x64\$Configuration\package"
$inf = Join-Path $pkg 'TolmachukVAD.inf'
$sys = Join-Path $pkg 'TolmachukVAD.sys'
if (-not (Test-Path $inf)) { throw "No package at ${pkg}: run build.ps1 first" }

# 1. Trust the exact certificate that signed this package (no other).
$cert = (Get-AuthenticodeSignature $sys).SignerCertificate
if (-not $cert -or $cert.Subject -notmatch 'WDKTestCert') { throw "Unexpected signer on $sys" }
Write-Host "Trusting test certificate $($cert.Subject) [$($cert.Thumbprint)]"
foreach ($storeName in 'Root', 'TrustedPublisher') {
    $store = New-Object Security.Cryptography.X509Certificates.X509Store($storeName, 'LocalMachine')
    $store.Open('ReadWrite')
    $store.Add($cert)   # public part only
    $store.Close()
}

# 2. Create the device and install the driver on it; if the device already
#    exists, only update its driver (a second `install` would add a second device).
$devcon = "${env:ProgramFiles(x86)}\Windows Kits\10\Tools\10.0.26100.0\x64\devcon.exe"
$existing = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
    Where-Object { $_.HardwareID -contains 'ROOT\TolmachukVAD' }
if ($existing) {
    & $devcon update $inf 'ROOT\TolmachukVAD'
    # 1 = success, reboot required (the old driver could not be unloaded).
    if ($LASTEXITCODE -eq 1) { Write-Warning 'Updated; a reboot is needed to load the new driver' }
    elseif ($LASTEXITCODE -ne 0) { throw "devcon update failed ($LASTEXITCODE)" }
} else {
    & $devcon install $inf 'ROOT\TolmachukVAD'
    if ($LASTEXITCODE -ne 0) { throw "devcon install failed ($LASTEXITCODE)" }
}
& $devcon status 'ROOT\TolmachukVAD'
