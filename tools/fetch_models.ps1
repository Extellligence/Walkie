# SPDX-License-Identifier: GPL-3.0-or-later
#
# Walkie — starter model fetcher (fa.tzf, en-ru-uk.tzf, silero_vad.onnx, tinylid.bin).
#
# Downloads the exact pinned commits matching Cargo.toml, verifies SHA-256
# checksums on each compressed archive before decompressing, and writes each
# unpacked file atomically via `.part`.
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File tools/fetch_models.ps1

param(
    [string] $OutDir = "$PSScriptRoot\..\models"
)

$ErrorActionPreference = "Stop"

$OutDir = [System.IO.Path]::GetFullPath($OutDir)
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$TinyAsrBase = "https://raw.githubusercontent.com/dkaraush/tinyasr/169abbc3984a909935e89b4b538fa70844863233/models"
$TinyLidUrl  = "$TinyAsrBase/tinylid.bin.gz"

$Items = @(
    @{ Name = "silero_vad.onnx"; Url = "$TinyAsrBase/silero_vad.onnx.gz"; Sha256 = "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13" },
    @{ Name = "fa.tzf";          Url = "$TinyAsrBase/fa.tzf.gz";          Sha256 = "aaec798b1752cac92070a21f76ade1eb5773d118990345006f92891978a81514" },
    @{ Name = "en-ru-uk.tzf";    Url = "$TinyAsrBase/en-ru-uk.tzf.gz";    Sha256 = "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53" },
    @{ Name = "tinylid.bin";     Url = $TinyLidUrl;                       Sha256 = "3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79" }
)

function Get-VerifiedGz([string] $url, [string] $gzDest, [string] $expectedSha256) {
    if (-not (Test-Path $gzDest)) {
        Write-Host ("fetch    : {0}" -f $url)
        $tmp = "$gzDest.part"
        if (Test-Path $tmp) { Remove-Item $tmp -Force }
        [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor [System.Net.SecurityProtocolType]::Tls12
        $client = New-Object System.Net.WebClient
        $client.Headers.Add("User-Agent", "Walkie/0.1")
        try {
            $client.DownloadFile($url, $tmp)
        } finally {
            $client.Dispose()
        }
        Move-Item -Force $tmp $gzDest
    }
    $actual = (Get-FileHash -Algorithm SHA256 $gzDest).Hash.ToLower()
    if ($actual -ne $expectedSha256) {
        Remove-Item $gzDest -Force
        throw ("SHA-256 mismatch for {0}: expected {1}, got {2}" -f $gzDest, $expectedSha256, $actual)
    }
}

function Expand-AtomicGz([string] $gzSrc, [string] $dest) {
    $tmp = "$dest.part"
    if (Test-Path $tmp) { Remove-Item $tmp -Force }
    $fin = [System.IO.File]::OpenRead($gzSrc)
    $fout = [System.IO.File]::Create($tmp)
    try {
        $gz = New-Object System.IO.Compression.GZipStream($fin, [System.IO.Compression.CompressionMode]::Decompress)
        try { $gz.CopyTo($fout, 1MB) } finally { $gz.Dispose() }
    } catch {
        $fout.Dispose()
        $fin.Dispose()
        if (Test-Path $tmp) { Remove-Item $tmp -Force }
        throw
    }
    $fout.Dispose()
    $fin.Dispose()
    Move-Item -Force $tmp $dest
}

foreach ($item in $Items) {
    $dest   = Join-Path $OutDir $item.Name
    $gz     = "$dest.gz"
    $marker = Join-Path $OutDir (".{0}.gz.sha256" -f $item.Name)
    if ((Test-Path $dest) -and (Test-Path $marker) -and ((Get-Content $marker -Raw).Trim() -eq $item.Sha256)) {
        Write-Host ("skip     : {0} (exists)" -f $item.Name)
        continue
    }
    Get-VerifiedGz $item.Url $gz $item.Sha256
    Write-Host ("gunzip   : {0}.gz -> {0}" -f $item.Name)
    Expand-AtomicGz $gz $dest
    Remove-Item $gz -Force
    Set-Content -Path $marker -Value $item.Sha256 -NoNewline
}

Write-Host ""
foreach ($item in $Items) {
    $f = Get-Item (Join-Path $OutDir $item.Name)
    $hash = (Get-FileHash -Algorithm SHA256 $f.FullName).Hash.ToLower()
    Write-Host ("{0,-18} {1,12:N0} bytes  sha256 {2}" -f $f.Name, $f.Length, $hash)
}
