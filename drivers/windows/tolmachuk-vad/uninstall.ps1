# Removes everything install.ps1 added. Run from an elevated PowerShell.
# Test signing stays on: turn it off yourself with `bcdedit /set testsigning off` + reboot.
$ErrorActionPreference = 'Continue'

$devcon = "${env:ProgramFiles(x86)}\Windows Kits\10\Tools\10.0.26100.0\x64\devcon.exe"
& $devcon remove 'ROOT\TolmachukVAD'

# Driver store entries whose original name is TolmachukVAD.inf.
$published = Get-WindowsDriver -Online | Where-Object { $_.OriginalFileName -match '\\tolmachukvad\.inf$' }
foreach ($d in $published) {
    Write-Host "Removing $($d.Driver) from the driver store"
    pnputil /delete-driver $d.Driver /uninstall /force
}

foreach ($storeName in 'Root', 'TrustedPublisher') {
    Get-ChildItem "Cert:\LocalMachine\$storeName" | Where-Object { $_.Subject -match 'WDKTestCert' } | ForEach-Object {
        Write-Host "Removing $($_.Subject) from LocalMachine\$storeName"
        Remove-Item $_.PSPath
    }
}
