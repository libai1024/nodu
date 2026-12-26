# SPDX-License-Identifier: MIT
# Never expand a wildcard, remove a nonempty directory, or follow an installed junction.
param(
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][string]$ExpectedHash
)
$ErrorActionPreference = 'Stop'
try {
    $separator = [IO.Path]::DirectorySeparatorChar
    $root = [IO.Path]::GetFullPath($Destination).TrimEnd($separator) + $separator
    if ($root -eq [IO.Path]::GetPathRoot($root)) { throw 'Refuse to remove files from a drive root' }
    $link = [IO.FileAttributes]::ReparsePoint
    if ([IO.File]::GetAttributes($root) -band $link) { throw 'Unexpected link at installation root' }
    $source = [IO.File]::OpenRead($root + 'Nodu-contents.gz')
    try {
        $hash = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($hash.ComputeHash($source)).Replace('-', '') }
        finally { $hash.Dispose() }
        if ($digest -ne $ExpectedHash) { throw 'Installed file list failed checksum verification' }
        $source.Position = 0
        $stream = [IO.Compression.GZipStream]::new($source, [IO.Compression.CompressionMode]::Decompress)
        try {
            $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::UTF8)
            try { $names = $reader.ReadToEnd().Split([char]10) } finally { $reader.Dispose() }
        } finally { $stream.Dispose() }
    } finally { $source.Dispose() }
    # All parents appear before their children in the verified inventory.
    $files = [Collections.Generic.List[string]]::new()
    $directories = [Collections.Generic.Stack[string]]::new()
    foreach ($name in $names) {
        if (!$name -or $name -match '[:\\]|^/|(^|/)\.\.?(/|$)|^Data(/|$)') { throw 'Invalid uninstall path' }
        $path = [IO.Path]::GetFullPath($root + $name.TrimEnd('/'))
        if (!$path.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw 'Invalid uninstall path' }
        if ($name.EndsWith('/')) {
            if ([IO.Directory]::Exists($path)) {
                if ([IO.File]::GetAttributes($path) -band $link) { throw 'A directory is now a junction' }
                $directories.Push($path)
            }
        } elseif ([IO.File]::Exists($path)) {
            if ([IO.File]::GetAttributes($path) -band $link) { throw 'A file is now a link' }
            $files.Add($path)
        }
    }
    foreach ($file in $files) { [IO.File]::Delete($file) }
    foreach ($directory in $directories) {
        if (![IO.Directory]::GetFileSystemEntries($directory).Length) { [IO.Directory]::Delete($directory) }
    }
    exit 0
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
