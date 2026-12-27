# SPDX-License-Identifier: MIT
# Validate every existing destination before writing the installer payload
# or deleting files. Unknown paths and the user's Data tree are never traversed.
param(
    [Parameter(Mandatory=$true)][ValidateSet('CheckInstall','Uninstall')][string]$Mode,
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][string]$ExpectedHash,
    [ValidateSet('stm32','base','full')][string]$Profile,
    [string]$Inventory
)
$ErrorActionPreference = 'Stop'
try {
    $install = $Mode -eq 'CheckInstall'
    if ($install -and (!$Profile -or !$Inventory)) { throw 'Missing installer metadata' }
    if (!$install -and ($Inventory -or $Profile)) { throw 'Unexpected uninstall options' }
    $separator = [IO.Path]::DirectorySeparatorChar
    $root = [IO.Path]::GetFullPath($Destination).TrimEnd($separator) + $separator
    if ($root -eq [IO.Path]::GetPathRoot($root)) { throw 'Refuse to use a drive root' }
    $link = [IO.FileAttributes]::ReparsePoint
    $node = [IO.DirectoryInfo]::new($root.TrimEnd($separator))
    while ($node) {
        if ([IO.File]::GetAttributes($node.FullName) -band $link) { throw 'Unexpected link in installation path' }
        $node = $node.Parent
    }
    if (!$install) { $Inventory = $root + 'Nodu-contents.gz' }
    if ([IO.File]::GetAttributes($Inventory) -band $link) { throw 'Unexpected inventory link' }
    $source = [IO.File]::OpenRead($Inventory)
    try {
        $hash = [Security.Cryptography.SHA256]::Create()
        try { $digest = [BitConverter]::ToString($hash.ComputeHash($source)).Replace('-', '') }
        finally { $hash.Dispose() }
        if ($digest -ne $ExpectedHash) { throw 'Installed file list failed checksum verification' }
        if ($install -and ![IO.Directory]::GetFileSystemEntries($root).Length) { exit 0 }
        $source.Position = 0
        $stream = [IO.Compression.GZipStream]::new($source, [IO.Compression.CompressionMode]::Decompress)
        try {
            $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::UTF8)
            try { $names = $reader.ReadToEnd().Split([char]10) } finally { $reader.Dispose() }
        } finally { $stream.Dispose() }
    } finally { $source.Dispose() }

    $shape = [Collections.Generic.Dictionary[string,bool]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($name in $names) {
        if (!$name -or $name -match '[:\\]|^/|(^|/)\.\.?(/|$)|^Data(/|$)') { throw 'Invalid inventory path' }
        $shape.Add($name.TrimEnd('/').Replace([char]'/', $separator), $name.EndsWith('/'))
    }
    if (!$shape.ContainsKey('Nodu.exe') -or $shape['Nodu.exe']) { throw 'Missing application in inventory' }
    $reserved = @('Uninstall.exe','Nodu-contents.gz','NSIS-LICENSE.txt','driver-install-result.txt',
        'ch343-driver-install-result.txt','install-error.log','.nodu-payload.zip','.nodu-assemble.ps1')
    if ($install) { foreach ($name in $reserved) { $shape.Add($name, $false) } }
    $files = [Collections.Generic.List[string]]::new()
    $directories = [Collections.Generic.Stack[string]]::new()
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($root)
    $upgrade = $false
    while ($pending.Count) {
        foreach ($item in [IO.DirectoryInfo]::new($pending.Pop()).GetFileSystemInfos()) {
            $path = $item.FullName
            if (!$path.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { throw 'Path outside destination' }
            $name = $path.Substring($root.Length)
            if (!$shape.ContainsKey($name)) { continue }
            if ($item.Attributes -band $link) { throw 'Refuse to follow a link or junction' }
            $directory = [bool]($item.Attributes -band [IO.FileAttributes]::Directory)
            if ($shape[$name] -ne $directory) { throw 'Unexpected file or directory type' }
            if ($directory) {
                $directories.Push($path)
                $pending.Push($path)
            } else {
                if ($install -and $name -eq 'NoduPortable.json') {
                    if ($item.Length -gt 4096) { throw 'Invalid application marker' }
                    $marker = [IO.File]::ReadAllText($path) | ConvertFrom-Json
                    if ($marker.schema -ne 1 -or $marker.dataDirectory -cne 'Data' -or $marker.profile -cne $Profile) {
                        throw 'This directory belongs to another application profile'
                    }
                    $upgrade = $true
                }
                if ($install -and $name -in '.nodu-payload.zip','.nodu-assemble.ps1') { throw 'Conflicting installer work file' }
                $files.Add($path)
            }
        }
    }
    if ($install) {
        if (!$upgrade -and $files.Count) { throw 'Existing files would be overwritten' }
        exit 0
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
