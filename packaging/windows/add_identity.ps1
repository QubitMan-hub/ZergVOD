# Adds a .NET version number to the native ZergVOD.exe. The updater of ZergVOD 4 only installs files
# that carry one (AssemblyName.GetAssemblyName). Windows itself never looks at it, because the header
# says that there are only 14 data directories, and the .NET one is number 15.
# Usage: add_identity.ps1 -Exe target\release\ZergVOD.exe -Out dist\ZergVOD.exe -Version 5.0.0
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out,
    [Parameter(Mandatory)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string] $Version
)
$ErrorActionPreference = "Stop"
$Exe, $Out = $Exe, $Out | ForEach-Object { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($_) }

function U16($bytes, $at) { [int][BitConverter]::ToUInt16($bytes, $at) }
function U32($bytes, $at) { [int][BitConverter]::ToUInt32($bytes, $at) }
function Set-U16($bytes, $at, $value) { [BitConverter]::GetBytes([uint16]$value).CopyTo($bytes, $at) }
function Set-U32($bytes, $at, $value) { [BitConverter]::GetBytes([uint32]$value).CopyTo($bytes, $at) }
function Align($value, $to) { [int]([Math]::Ceiling($value / $to) * $to) }
function Read-Layout($bytes) {
    $pe = U32 $bytes 0x3C
    $count = U16 $bytes ($pe + 6)
    $optional = $pe + 24
    if ((U16 $bytes $optional) -ne 0x20B) { throw "Not a 64-bit program" }
    $table = $optional + (U16 $bytes ($pe + 20))
    $sections = for ($i = 0; $i -lt $count; $i++) {
        $at = $table + 40 * $i
        @{ Size = U32 $bytes ($at + 8); Address = U32 $bytes ($at + 12); Raw = U32 $bytes ($at + 16); Offset = U32 $bytes ($at + 20) }
    }
    @{ Pe = $pe; Count = $count; Optional = $optional; TableEnd = $table + 40 * $count; Sections = @($sections) }
}
function Get-Part($bytes, $layout, $address, $size) {
    $section = $layout.Sections | Where-Object { $address -ge $_.Address -and $address -lt $_.Address + [Math]::Max($_.Size, $_.Raw) }
    $part = New-Object byte[] $size
    [Array]::Copy($bytes, $address - $section.Address + $section.Offset, $part, 0, $size)
    , $part
}
# Where the entry about .NET is, counted from the optional header of a 64-bit program.
$netEntry = 112 + 14 * 8

# An empty .NET library with the name and the version.
$work = Join-Path ([IO.Path]::GetTempPath()) ("zergvod-identity-" + [Guid]::NewGuid().ToString("N"))
$null = New-Item -ItemType Directory $work
try {
    $library = Join-Path $work "ZergVOD.dll"
    $compiler = New-Object System.CodeDom.Compiler.CompilerParameters
    $compiler.OutputAssembly = $library
    $compiler.CompilerOptions = "/platform:x64 /target:library"
    $code = "[assembly: System.Reflection.AssemblyVersion(`"$Version.0`")]"
    $result = (New-Object Microsoft.CSharp.CSharpCodeProvider).CompileAssemblyFromSource($compiler, $code)
    if ($result.Errors.HasErrors) { throw ($result.Errors | Out-String) }
    $donor = [IO.File]::ReadAllBytes($library)
} finally {
    Remove-Item -Recurse -Force $work
}
$from = Read-Layout $donor
$headerSize = U32 $donor ($from.Optional + $netEntry + 4)
[byte[]] $header = Get-Part $donor $from (U32 $donor ($from.Optional + $netEntry)) $headerSize
$metadataSize = U32 $header 12
[byte[]] $metadata = Get-Part $donor $from (U32 $header 8) $metadataSize

# Both go into a section of their own at the end of the program.
[byte[]] $program = [IO.File]::ReadAllBytes($Exe)
$to = Read-Layout $program
$align = U32 $program ($to.Optional + 32)
$fileAlign = U32 $program ($to.Optional + 36)
$end = ($to.Sections | ForEach-Object { $_.Address + [Math]::Max($_.Size, $_.Raw) } | Measure-Object -Maximum).Maximum
$address = Align $end $align
$offset = Align $program.Length $fileAlign
if ($to.TableEnd + 40 -gt (U32 $program ($to.Optional + 60))) { throw "No room for another section" }
if ($program[$to.TableEnd..($to.TableEnd + 39)] | Where-Object { $_ }) { throw "Something follows the section table" }

Set-U32 $header 8 ($address + $headerSize)
Set-U32 $header 16 0
Set-U32 $header 20 0
$size = $headerSize + $metadataSize
$raw = Align $size $fileAlign
$new = New-Object byte[] ($offset + $raw)
$program.CopyTo($new, 0)
$header.CopyTo($new, $offset)
$metadata.CopyTo($new, $offset + $headerSize)

[Text.Encoding]::ASCII.GetBytes(".zvid").CopyTo($new, $to.TableEnd)
Set-U32 $new ($to.TableEnd + 8) $size
Set-U32 $new ($to.TableEnd + 12) $address
Set-U32 $new ($to.TableEnd + 16) $raw
Set-U32 $new ($to.TableEnd + 20) $offset
Set-U32 $new ($to.TableEnd + 36) 0x40000040   # data, read only
Set-U16 $new ($to.Pe + 6) ($to.Count + 1)
Set-U32 $new ($to.Optional + 56) (Align ($address + $size) $align)
Set-U32 $new ($to.Optional + 64) 0
Set-U32 $new ($to.Optional + 108) 14
Set-U32 $new ($to.Optional + $netEntry) $address
Set-U32 $new ($to.Optional + $netEntry + 4) $headerSize

$null = New-Item -ItemType Directory -Force (Split-Path -Parent $Out)
[IO.File]::WriteAllBytes($Out, $new)
$name = [Reflection.AssemblyName]::GetAssemblyName($Out)
if ($name.Name -ne "ZergVOD" -or $name.Version -ne [Version]"$Version.0") { throw "The result says $($name.FullName)" }
Write-Host "$($name.FullName), $($new.Length) bytes"
