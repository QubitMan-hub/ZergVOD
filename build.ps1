# Builds ZergVOD.exe with the C# compiler that ships with Windows (.NET Framework 4.x). No SDK needed.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path $csc)) { throw "csc.exe not found at $csc (needs .NET Framework 4.x, built into Windows 10/11)" }
$fw = Split-Path $csc
$out = Join-Path $root 'bin'
New-Item -ItemType Directory -Force $out | Out-Null

$refs = 'System.dll','System.Core.dll','System.Drawing.dll','System.Windows.Forms.dll','System.Web.Extensions.dll','System.IO.Compression.dll','Microsoft.VisualBasic.dll' |
    ForEach-Object { '/r:' + (Join-Path $fw $_) }
$snd = Get-ChildItem (Join-Path $root 'src\sounds') -Filter *.wav | ForEach-Object { "/resource:$($_.FullName),ZergVOD.sounds.$($_.Name)" }
$src = Get-ChildItem (Join-Path $root 'src') -Filter *.cs | ForEach-Object { $_.FullName }

& $csc /nologo /target:winexe /platform:x64 /optimize+ /utf8output "/win32manifest:$(Join-Path $root 'src\app.manifest')" "/win32icon:$(Join-Path $root 'src\app.ico')" `
    "/resource:$(Join-Path $root 'src\library.html'),ZergVOD.library.html" @snd "/out:$(Join-Path $out 'ZergVOD.exe')" @refs @src
if ($LASTEXITCODE -ne 0) { throw "build failed" }
Write-Host "Built $(Join-Path $out 'ZergVOD.exe')"
