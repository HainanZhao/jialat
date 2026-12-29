# User installation for Windows PowerShell 5.1 or later. Optional settings:
# JIALAT_VERSION, JIALAT_BIN, JIALAT_HOME and JIALAT_BASE_URL match install.sh.
& {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on macOS or Linux' }
    $root = $env:JIALAT_HOME
    if (!$root) { $root = Join-Path $env:LOCALAPPDATA 'Jialat' }
    $bin = $env:JIALAT_BIN
    if (!$bin) { $bin = Join-Path $root 'bin' }
    foreach ($dir in @($root, $bin)) {
        if ($dir -notmatch '^[A-Za-z]:[\\/]') { throw 'Use absolute local installation paths' }
    }
    $root = [IO.Path]::GetFullPath($root)
    $bin = [IO.Path]::GetFullPath($bin)
    $releases = $env:JIALAT_BASE_URL
    if (!$releases) { $releases = 'https://github.com/HainanZhao/jialat/releases' }
    $version = $env:JIALAT_VERSION
    if (!$version) {
        $response = Invoke-WebRequest -UseBasicParsing -Uri "$releases/latest"
        if ($PSVersionTable.PSVersion.Major -ge 6) {
            $uri = $response.BaseResponse.RequestMessage.RequestUri
        } else {
            $uri = $response.BaseResponse.ResponseUri
        }
        $version = $uri.Segments[-1]
    }
    $version = $version -creplace '^v', ''
    $pattern = '\A[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?\z'
    if ($version -cnotmatch $pattern -or $version.EndsWith('.')) { throw 'Invalid version' }
    $cpu = $env:PROCESSOR_ARCHITEW6432
    if (!$cpu) { $cpu = $env:PROCESSOR_ARCHITECTURE }
    $arch = switch ($cpu) {
        'AMD64' { 'x86_64' }
        'ARM64' { 'aarch64' }
        default { throw 'Unsupported processor' }
    }

    function Save-Asset([uri]$Uri, $Path) {
        if ($Uri.IsFile -and !$Uri.IsUnc -and $env:JIALAT_BASE_URL) {
            [IO.File]::Copy($Uri.LocalPath, $Path)
        } elseif ($Uri.Scheme -eq 'https') {
            Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $Path
        } else { throw 'Use HTTPS or a local file mirror' }
    }

    function Test-RegularFile($Path) {
        return [IO.File]::Exists($Path) -and !([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint)
    }

    function Get-Digest($Path) {
        if (!(Test-RegularFile $Path)) { throw "Expected a regular file at $Path" }
        # Get-FileHash is missing when PowerShell 7 starts Windows PowerShell,
        # because the older shell inherits the newer module path.
        $sha = [Security.Cryptography.SHA256]::Create()
        $stream = [IO.File]::OpenRead($Path)
        try {
            return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '')
        } finally {
            $stream.Dispose()
            $sha.Dispose()
        }
    }

    function Get-InstalledDigest($VersionDir) {
        if (![IO.Directory]::Exists($VersionDir) -or
            ([IO.File]::GetAttributes($VersionDir) -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Invalid version directory'
        }
        $marker = Join-Path $VersionDir '.installed'
        $hash = Get-Digest (Join-Path $VersionDir 'jialat.exe')
        $label = [IO.Path]::GetFileName($VersionDir)
        if (!(Test-RegularFile $marker) -or [IO.File]::ReadAllText($marker) -cne "$hash  $label") {
            throw "Cannot verify installed version $label"
        }
        return $hash
    }

    # A copy is replaceable only at its recorded location and with its original bytes.
    function Test-Available($Name) {
        $path = Join-Path $bin $Name
        $record = Join-Path $root ".$Name.owner"
        if (!(Test-Path -LiteralPath $path)) { return $true }
        if (!(Test-RegularFile $path) -or !(Test-RegularFile $record)) { return $false }
        $hash = Get-Digest $path
        return [IO.File]::ReadAllText($record) -ceq "$hash  $path"
    }

    function Set-CommandCopy($Name) {
        $path = Join-Path $bin $Name
        $record = Join-Path $root ".$Name.owner"
        $temp = Join-Path $bin ([IO.Path]::GetRandomFileName())
        $stamp = Join-Path $stage $Name
        try {
            [IO.File]::Copy((Join-Path $target 'jialat.exe'), $temp)
            if ((Get-Digest $temp) -ne $digest) { throw 'Copy verification failed' }
            [IO.File]::WriteAllText($stamp, "$digest  $path")
            if ([IO.File]::Exists($path)) {
                if (!(Test-Available $Name)) { throw "Refusing to replace $path" }
                [IO.File]::Replace($temp, $path, "$temp.previous")
            } else {
                [IO.File]::Move($temp, $path)
            }
            if ([IO.File]::Exists($record)) {
                [IO.File]::Replace($stamp, $record, "$stamp.previous")
            } else {
                [IO.File]::Move($stamp, $record)
            }
        } catch {
            if ([IO.File]::Exists("$temp.previous")) {
                [IO.File]::Replace("$temp.previous", $path, $temp)
            }
            throw
        } finally {
            if ([IO.File]::Exists("$temp.previous")) { [IO.File]::Delete("$temp.previous") }
            if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
        }
    }

    if (!(Test-Available 'jialat.exe')) { throw 'Existing jialat.exe was not installed here or has changed' }
    $target = Join-Path $root $version
    $stage = Join-Path $root ('.install.' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($stage)
    try {
        if (!(Test-Path -LiteralPath $target)) {
            $name = "jialat-$version-windows-$arch.zip"
            $zip = Join-Path $stage $name
            $url = "$releases/download/v$version/$name"
            Save-Asset $url $zip
            Save-Asset "$url.sha256" "$zip.sha256"
            $expected = ([IO.File]::ReadAllText("$zip.sha256").Trim() -split '\s+')[0]
            if ($expected -notmatch '\A[0-9a-f]{64}\z' -or (Get-Digest $zip) -ne $expected) {
                throw 'Checksum mismatch'
            }
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $files = Join-Path $stage 'files'
            [void][IO.Directory]::CreateDirectory($files)
            $archive = [IO.Compression.ZipFile]::OpenRead($zip)
            try {
                foreach ($entry in $archive.Entries) {
                    foreach ($part in $entry.FullName.Split('/')) {
                        if ($part -notmatch '\A[a-z0-9_-][a-z0-9_.-]*\z' -or $part.EndsWith('.') -or
                            $part -match '^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\.|$)') {
                            throw 'Unsafe archive path'
                        }
                    }
                    $out = Join-Path $files $entry.FullName
                    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($out))
                    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $out, $false)
                }
            } finally { $archive.Dispose() }
            $program = Join-Path $files 'jialat.exe'
            $hash = Get-Digest $program
            $reported = & $program --version
            if ($LASTEXITCODE -ne 0 -or "$reported" -cne "jialat $version") { throw 'Unexpected executable version' }
            [IO.File]::WriteAllText((Join-Path $files '.installed'), "$hash  $version")
            [IO.Directory]::Move($files, $target)
        }
        $digest = Get-InstalledDigest $target
        [void][IO.Directory]::CreateDirectory($bin)
        Set-CommandCopy 'jialat.exe'
        if (Test-Available 'jlt.exe') {
            Set-CommandCopy 'jlt.exe'
        } else {
            Write-Output 'Kept your existing jlt.exe. Use jialat instead.'
        }
        Write-Output "Installed JIALAT $version in $bin"
        if (($env:PATH -split ';') -notcontains $bin) { Write-Output "Add $bin to your user PATH." }
    } finally {
        [IO.Directory]::Delete($stage, $true)
    }
}
