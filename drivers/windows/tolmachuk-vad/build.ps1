# Builds the Tolmachuk virtual audio driver package (.sys + .inf + .cat).
# Needs Visual Studio 2022 (C++ workload, Spectre-mitigated libs, "Windows
# Driver Kit" component) plus Windows SDK and WDK 10.0.26100.
#
# Only builds. It does NOT enable test signing or install anything: see README.md.
param(
    [ValidateSet('Debug', 'Release')] [string] $Configuration = 'Debug',
    [ValidateSet('x64', 'ARM64')] [string] $Platform = 'x64'
)
$ErrorActionPreference = 'Stop'

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -products * -version '[17.0,18.0)' -requires Component.Microsoft.Windows.DriverKit -latest -property installationPath
if (-not $vs) { throw 'Visual Studio 2022 with the "Windows Driver Kit" component not found' }
$msbuild = Join-Path $vs 'MSBuild\Current\Bin\amd64\MSBuild.exe'

$sln = Join-Path $PSScriptRoot 'TolmachukVAD.sln'
& $msbuild $sln /m /nologo /v:minimal "/p:Configuration=$Configuration" "/p:Platform=$Platform"
if ($LASTEXITCODE -ne 0) { throw "msbuild failed ($LASTEXITCODE)" }

$out = Join-Path $PSScriptRoot "$Platform\$Configuration\package"
Write-Host "`nDriver package: $out"
Get-ChildItem $out | Format-Table Name, Length -AutoSize
