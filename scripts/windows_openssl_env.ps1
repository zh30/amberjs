# Locate OpenSSL for openssl-sys on GitHub windows-latest.
#
# Chocolatey's `openssl` package downloads a versioned Shining Light installer.
# Those files disappear when the publisher ships the next build (openssl 4.1.0's
# Win64OpenSSL-4_1_0.exe returned 404, and Windows Smoke died in Install OpenSSL).
# Do not point this script at a Chocolatey package or a fixed installer URL.
#
# Order:
#   1. vcpkg x64-windows-static-md (Release Assets installs this first)
#   2. vcpkg x64-windows
#   3. The runner image's full OpenSSL under Program Files
#      (headers + lib\VC\x64\MD import libs + bin DLLs)
#
# -Mode install  (Windows Smoke): use a dev tree that is already on the runner,
#   otherwise `vcpkg install openssl:x64-windows-static-md`.
# -Mode configure (default, also Release Assets): export OPENSSL_* for later steps.
param(
    [ValidateSet("install", "configure")]
    [string]$Mode = "configure"
)

$ErrorActionPreference = "Stop"

function Join-OpenSslPath {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][string[]]$Parts
    )
    $path = $Root
    foreach ($part in $Parts) {
        $path = Join-Path -Path $path -ChildPath $part
    }
    return $path
}

function Get-OpenSslCandidateDirs {
    $dirs = [System.Collections.Generic.List[string]]::new()
    $vcpkgRoot = $env:VCPKG_INSTALLATION_ROOT
    if (-not $vcpkgRoot) {
        $vcpkgRoot = "C:\vcpkg"
    }
    $dirs.Add((Join-OpenSslPath $vcpkgRoot @("installed", "x64-windows-static-md")))
    $dirs.Add((Join-OpenSslPath $vcpkgRoot @("installed", "x64-windows")))
    if ($env:ProgramFiles) {
        $dirs.Add((Join-OpenSslPath $env:ProgramFiles @("OpenSSL")))
        $dirs.Add((Join-OpenSslPath $env:ProgramFiles @("OpenSSL-Win64")))
    }
    $x86 = ${env:ProgramFiles(x86)}
    if ($x86) {
        $dirs.Add((Join-OpenSslPath $x86 @("OpenSSL-Win64")))
    }
    return $dirs.ToArray()
}

function Test-UnwantedOpenSslLib {
    param([Parameter(Mandatory = $true)][string]$Path)
    # Shining Light ships several libcrypto.lib copies. Rust/MSVC uses /MD.
    # Skip 32-bit, static CRT (/MT, /MTd), debug (/MDd), and MinGW import libs.
    $unwanted = $Path -match '[/\\]VC[/\\](x86|Win32)[/\\]' -or
        $Path -match '[/\\]VC[/\\]x64[/\\]MT' -or
        $Path -match '[/\\]VC[/\\]x64[/\\]MDd[/\\]' -or
        $Path -match '[/\\]MinGW[/\\]'
    return [bool]$unwanted
}

function Resolve-OpenSslLib {
    param([Parameter(Mandatory = $true)][string]$Root)
    $preferred = @(
        (Join-OpenSslPath $Root @("lib", "VC", "x64", "MD", "libcrypto.lib")),
        (Join-OpenSslPath $Root @("lib", "libcrypto.lib"))
    )
    foreach ($candidate in $preferred) {
        if (Test-Path -LiteralPath $candidate) {
            return Get-Item -LiteralPath $candidate
        }
    }
    return Get-ChildItem -LiteralPath $Root -Recurse -Filter "libcrypto.lib" -ErrorAction SilentlyContinue |
        Where-Object { -not (Test-UnwantedOpenSslLib $_.FullName) } |
        Select-Object -First 1
}

function Find-OpenSslTree {
    param([Parameter(Mandatory = $true)][string[]]$Dirs)
    foreach ($dir in $Dirs) {
        if (-not $dir -or -not (Test-Path -LiteralPath $dir)) {
            continue
        }
        $lib = Resolve-OpenSslLib $dir
        if (-not $lib) {
            continue
        }
        $include = Join-Path $dir "include"
        $header = Join-OpenSslPath $include @("openssl", "ssl.h")
        if (-not (Test-Path -LiteralPath $header)) {
            continue
        }
        $sslLib = Join-Path $lib.Directory.FullName "libssl.lib"
        if (-not (Test-Path -LiteralPath $sslLib)) {
            continue
        }
        return [pscustomobject]@{
            Root    = $dir
            Lib     = $lib
            Include = $include
        }
    }
    return $null
}

function Install-VcpkgOpenSsl {
    if (-not $env:VCPKG_INSTALLATION_ROOT) {
        throw "VCPKG_INSTALLATION_ROOT is not set, and no usable OpenSSL dev tree was found"
    }
    $vcpkgCmd = Get-Command vcpkg -ErrorAction SilentlyContinue
    if ($vcpkgCmd) {
        $vcpkg = $vcpkgCmd.Source
    } else {
        $vcpkg = Join-Path $env:VCPKG_INSTALLATION_ROOT "vcpkg.exe"
        if (-not (Test-Path -LiteralPath $vcpkg)) {
            throw "vcpkg not on PATH and not found at $vcpkg"
        }
    }
    Write-Host "Installing openssl:x64-windows-static-md with $vcpkg"
    & $vcpkg install "openssl:x64-windows-static-md"
    if ($LASTEXITCODE -ne 0) {
        throw "vcpkg install openssl:x64-windows-static-md exited $LASTEXITCODE"
    }
    if ($env:GITHUB_ENV) {
        Add-Content -Path $env:GITHUB_ENV -Value "VCPKG_ROOT=$($env:VCPKG_INSTALLATION_ROOT)"
    }
}

# Test hook: dot-source the functions without touching GITHUB_ENV.
if ($env:AMBER_OPENSSL_ENV_LIB -eq "1") {
    return
}

$tree = Find-OpenSslTree -Dirs (Get-OpenSslCandidateDirs)
if ($Mode -eq "install") {
    if ($null -ne $tree) {
        Write-Host "OpenSSL dev files already present at $($tree.Root)"
        return
    }
    Install-VcpkgOpenSsl
    $tree = Find-OpenSslTree -Dirs (Get-OpenSslCandidateDirs)
    if ($null -eq $tree) {
        throw "vcpkg install openssl:x64-windows-static-md finished but no usable OpenSSL tree was found"
    }
    Write-Host "OpenSSL installed at $($tree.Root)"
    return
}

if ($null -eq $tree) {
    $tried = (Get-OpenSslCandidateDirs) -join "`n  "
    throw "OpenSSL directory not found. Tried:`n  $tried"
}

$found = $tree.Root
$libDir = $tree.Lib.Directory.FullName
$inc = $tree.Include
if (-not $env:GITHUB_ENV) {
    throw "GITHUB_ENV is not set"
}

Add-Content -Path $env:GITHUB_ENV -Value "OPENSSL_DIR=$found"
Add-Content -Path $env:GITHUB_ENV -Value "OPENSSL_LIB_DIR=$libDir"
Add-Content -Path $env:GITHUB_ENV -Value "OPENSSL_INCLUDE_DIR=$inc"
if ($found -match "static") {
    # vcpkg *-static* triplets ship real static libs. openssl-sys would
    # otherwise see only .lib files and still guess; set it explicitly.
    Add-Content -Path $env:GITHUB_ENV -Value "OPENSSL_STATIC=1"
} else {
    # Import libs (Shining Light VC\x64\MD, vcpkg x64-windows) need the DLL
    # directory on PATH for amber.exe and the SEA smoke binary.
    $bin = Join-Path $found "bin"
    if (-not (Test-Path -LiteralPath $bin)) {
        throw "OpenSSL bin directory missing: $bin"
    }
    $cryptoDll = Get-ChildItem -LiteralPath $bin -Filter "libcrypto*.dll" -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if (-not $cryptoDll) {
        throw "No libcrypto DLL in $bin"
    }
    if (-not $env:GITHUB_PATH) {
        throw "GITHUB_PATH is not set"
    }
    Add-Content -Path $env:GITHUB_PATH -Value $bin
}

Write-Host "OpenSSL dir=$found"
Write-Host "OpenSSL lib=$libDir"
Write-Host "OpenSSL include=$inc"
Get-ChildItem -LiteralPath $libDir | ForEach-Object { Write-Host ("  " + $_.Name) }
