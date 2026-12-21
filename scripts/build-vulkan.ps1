# Builds tolmachukd with GPU offload for llama.cpp through Vulkan (Windows) and
# puts it into target\release next to tolmachuk-gui, so `.\target\release\tolmachuk-gui`
# runs the GPU build. Also builds tolmachuk-gui (normal build) if it is missing.
#
# Needs: Visual Studio 2022 with the C++ workload, the Vulkan SDK (VULKAN_SDK
# set by its installer), LLVM (libclang) and Rust.
#
# Why it is not a plain `cargo build`: llama.cpp's Vulkan shader generator is
# a nested CMake project; with the default Visual Studio generator its MSBuild
# paths exceed 260 characters. So this script builds with Ninja from a VS
# developer shell into a short path: the repo's `target` folder mapped to a
# drive letter (`subst`), build output in target\vk.
#
#   .\scripts\build-vulkan.ps1              # build and copy into target\release
#   .\scripts\build-vulkan.ps1 -Drive U:    # if T: is taken
#
# Keep using the same drive letter: cargo remembers paths, another letter
# means a full rebuild. Stop tolmachukd/tolmachuk-gui before running it.
param(
    [ValidatePattern('^[A-Za-z]:$')] [string] $Drive = 'T:'
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path $PSScriptRoot -Parent
$target = Join-Path $repo 'target'
$release = Join-Path $target 'release'
New-Item -ItemType Directory -Force $target | Out-Null

# --- tools -------------------------------------------------------------------
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) { throw 'Visual Studio Installer (vswhere.exe) not found' }
$vs = & $vswhere -products * -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -latest -property installationPath
if (-not $vs) { throw 'Visual Studio 2022 with the C++ workload not found' }

if (-not $env:VULKAN_SDK) { $env:VULKAN_SDK = [Environment]::GetEnvironmentVariable('VULKAN_SDK', 'Machine') }
if (-not $env:VULKAN_SDK -or -not (Test-Path (Join-Path $env:VULKAN_SDK 'Bin\glslc.exe'))) {
    throw 'Vulkan SDK not found: install it (winget install KhronosGroup.VulkanSDK) and open a new terminal'
}
if (-not $env:LIBCLANG_PATH) {
    $llvm = 'C:\Program Files\LLVM\bin'
    if (-not (Test-Path (Join-Path $llvm 'libclang.dll'))) { throw 'libclang not found: install LLVM or set LIBCLANG_PATH' }
    $env:LIBCLANG_PATH = $llvm
}

$running = Get-Process tolmachukd, tolmachuk-gui -ErrorAction SilentlyContinue
if ($running) { throw "stop tolmachukd / tolmachuk-gui first (running: $($running.ProcessName -join ', '))" }

# --- the GUI: a normal build, if it is not there yet -------------------------
if (-not (Test-Path (Join-Path $release 'tolmachuk-gui.exe'))) {
    Push-Location $repo
    try {
        cargo build --release -p tolmachuk-gui
        if ($LASTEXITCODE -ne 0) { throw "building tolmachuk-gui failed ($LASTEXITCODE)" }
    } finally { Pop-Location }
}

# --- short path for the build ------------------------------------------------
$Drive = $Drive.ToUpper()
$mapped = $false
$existing = (subst) | Where-Object { $_ -like "$Drive\*" }
if ($existing) {
    if ($existing -notlike "*=> $target") { throw "$Drive is mapped elsewhere ($existing); pass -Drive" }
} elseif (Test-Path "$Drive\") {
    throw "$Drive is in use; pass another -Drive"
} else {
    subst $Drive $target
    if ($LASTEXITCODE -ne 0) { throw "subst $Drive failed" }
    $mapped = $true
}

try {
    # VS developer environment (cl, link, ninja) in this process.
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
    $env:Path = (Join-Path $env:VULKAN_SDK 'Bin') + ';' + $env:Path
    $env:CMAKE_GENERATOR = 'Ninja'
    $env:CARGO_TARGET_DIR = "$Drive\vk"

    Push-Location $repo
    try {
        cargo build --release -p tolmachukd --features vulkan
        if ($LASTEXITCODE -ne 0) {
            throw "building tolmachukd failed ($LASTEXITCODE). If CMake says the generator does not match, run: " +
                "`$env:CARGO_TARGET_DIR='$Drive\vk'; cargo clean --release -p llama-cpp-sys-2 -p ct2rs-sys -p sentencepiece-sys"
        }
    } finally { Pop-Location }
} finally {
    if ($mapped) { subst $Drive /D | Out-Null }
}

# --- into target\release -----------------------------------------------------
$vk = Join-Path $target 'vk\release'
New-Item -ItemType Directory -Force $release | Out-Null
Copy-Item (Join-Path $vk 'tolmachukd.exe') $release -Force
# sherpa-onnx / ONNX Runtime libraries the binary loads from its own folder
Get-ChildItem $vk -Filter *.dll | Copy-Item -Destination $release -Force

Write-Host "`nVulkan build of tolmachukd copied to $release"
Write-Host 'Set gpu_layers = 99 in a `kind = "llama"` engine to run the model on the GPU.'
