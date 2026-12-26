# SPDX-License-Identifier: MIT
# Windows PowerShell 5.1 and .NET Framework are included with supported Windows.
# Avoid converting UTF-8 ZIP names through the host's ANSI code page.
param(
    [Parameter(Mandatory=$true)][string]$Archive,
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][string]$ExpectedHash
)
$ErrorActionPreference = 'Stop'
try {
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $separator = [IO.Path]::DirectorySeparatorChar
    $root = [IO.Path]::GetFullPath($Destination).TrimEnd($separator) + $separator
    if ($root -eq [IO.Path]::GetPathRoot($root)) { throw 'Select an application directory, not a drive root' }
    $stream = [IO.File]::OpenRead($Archive)
    try {
        $hash = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-', '') }
        finally { $hash.Dispose() }
        if ($digest -ne $ExpectedHash) {
            throw 'Embedded archive checksum mismatch'
        }
        $stream.Position = 0
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            $prefix = $zip.Entries[0].FullName.Split('/')[0] + '/'
            if ($prefix -cnotin 'Nodu-win32-x64/', 'Nodu-STM32-win32-x64/', 'Nodu-Base-win32-x64/') { throw 'Invalid portable root' }
            foreach ($entry in $zip.Entries) {
                if (!$entry.FullName.StartsWith($prefix, [StringComparison]::Ordinal)) { throw 'Unexpected portable root' }
                $name = $entry.FullName.Substring($prefix.Length)
                if (!$name) { continue }
                if ($name -match '[:\\]|^/|(^|/)\.\.?(/|$)|^Data(/|$)') { throw "Invalid path $name" }
                $target = [IO.Path]::GetFullPath($root + $name)
                if (!$target.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw 'Path outside destination' }
                if ($name.EndsWith('/')) { [void][IO.Directory]::CreateDirectory($target); continue }
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true)
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    if (!(Test-Path -LiteralPath ($root + 'Nodu.exe') -PathType Leaf)) { throw 'Application missing' }
    exit 0
} catch {
    $message = $_.Exception.Message + [Environment]::NewLine + $_.ScriptStackTrace
    [IO.File]::WriteAllText((Join-Path $Destination 'install-error.log'), $message)
    exit 1
}
