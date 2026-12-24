# Echo quickstart: the whole Windows install in one script. Works in Windows PowerShell 5.1 and PowerShell 7.
# Latest release: irm https://github.com/portpowered/portos-echo/releases/latest/download/quickstart.ps1 | iex
# Unpacked release or Actions build: .\quickstart.ps1 -ReleaseDir DIR
# Options: [-Version VERSION | -ReleaseDir DIR] [-Config FILE] [-OpenAIApiKeyFile FILE] [-Adb PATH]
#          [-Serial DEVICE] [-Ssid NAME]
# With irm|iex, set $env:ECHO_SETUP_CONFIG and $env:ECHO_SETUP_OPENAI_API_KEY_FILE to file paths first.
# The Wi-Fi password is only typed at its prompt and reaches echo-setup on stdin: never argv, a file or the screen.
$EchoQuickstartFile = $MyInvocation.MyCommand.Path
# The models the installer accepts, by ro.product.device. The installer stays the authority on firmware.
$EchoModels = [ordered]@{ athena = 'Echo Show 8 (2nd gen)'; cronos = 'Echo Show 5 (2nd gen)' }
$EchoPlatformTools = 'https://developer.android.com/tools/releases/platform-tools'
$EchoDevicePolls = 150
$EchoDevicePollSeconds = 2
# The device role serves Wi-Fi a few seconds after the Echo software starts; until then status is unavailable.
$EchoWifiPolls = 10
$EchoWifiPollSeconds = 3

function Stop-Echo {
    param([string]$Message, [int]$Code = 1)
    $failure = [InvalidOperationException]::new($Message)
    $failure.Data['echo-quickstart'] = $Code
    throw $failure
}

function Write-EchoLine {
    param([string]$Text)
    [Console]::Out.WriteLine($Text)
}

function Get-EchoReleaseFile {
    param([Uri]$Uri, [string]$Destination)
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    for ($hop = 0; $hop -le 10; $hop++) {
        if ($Uri.Scheme -cne 'https' -or $Uri.UserInfo -or $elapsed.Elapsed.TotalSeconds -ge 120) {
            throw 'download failed'
        }
        $response = $null
        try {
            # Windows PowerShell emits a nonterminating redirect error and
            # returns the 3xx response. PowerShell 7 throws with the response.
            $response = Invoke-WebRequest -Uri $Uri -OutFile $Destination -PassThru `
                -UseBasicParsing -MaximumRedirection 0 -TimeoutSec ([int][Math]::Ceiling(120 - $elapsed.Elapsed.TotalSeconds)) `
                -ErrorAction SilentlyContinue
        } catch {
            $response = $_.Exception.Response
            if ($null -eq $response) { throw 'download failed' }
        }
        try {
            $status = [int]$response.StatusCode
            if ($status -eq 200) { return }
            if ($status -notin @(301, 302, 303, 307, 308) -or $hop -eq 10) { throw 'download failed' }
            # PowerShell 7 exceptions carry HttpResponseMessage; 5.1 uses HttpWebResponse.
            $location = if ($response.Headers.Location) { [string]$response.Headers.Location } else { [string]$response.Headers['Location'] }
            if (-not $location -or $location -match '\s') { throw 'download failed' }
            $Uri = [Uri]::new($Uri, $location)
        } finally {
            if ($response -is [IDisposable]) { $response.Dispose() }
        }
    }
    throw 'download failed'
}

function Read-EchoArguments {
    param([object[]]$Arguments)
    $options = @{
        Version = '@ECHO_VERSION@'; VersionGiven = $false; ReleaseDir = $null; Adb = $null; Serial = $null
        Ssid = $null; Config = $env:ECHO_SETUP_CONFIG; ApiKeyFile = $env:ECHO_SETUP_OPENAI_API_KEY_FILE; Help = $false
    }
    $names = @{
        '-version' = 'Version'; '-releasedir' = 'ReleaseDir'; '-config' = 'Config'; '-openaiapikeyfile' = 'ApiKeyFile'
        '-adb' = 'Adb'; '-serial' = 'Serial'; '-ssid' = 'Ssid'; '--version' = 'Version'; '--release-dir' = 'ReleaseDir'
        '--config' = 'Config'; '--openai-api-key-file' = 'ApiKeyFile'; '--adb' = 'Adb'; '--serial' = 'Serial'
        '--ssid' = 'Ssid'
    }
    $seen = @{}
    for ($i = 0; $i -lt $Arguments.Count; $i++) {
        $flag = ([string]$Arguments[$i]).ToLowerInvariant()
        if ($flag -in @('-help', '--help') -and $Arguments.Count -eq 1) { $options.Help = $true; return $options }
        $key = $names[$flag]
        if (-not $key -or $seen.ContainsKey($key) -or $i + 1 -ge $Arguments.Count) { Stop-Echo 'invalid usage; see -Help' 2 }
        $seen[$key] = $true
        $i++
        $value = [string]$Arguments[$i]
        if (-not $value -or $value.StartsWith('-')) { Stop-Echo 'invalid usage; see -Help' 2 }
        $options[$key] = $value
    }
    # .NET resolves relative paths against the process directory, not the PowerShell location.
    foreach ($key in @('ReleaseDir', 'Config', 'ApiKeyFile', 'Adb')) {
        if ($options[$key]) { $options[$key] = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($options[$key]) }
    }
    if ($seen.ContainsKey('Version')) { $options.Version = $options.Version -creplace '^v', ''; $options.VersionGiven = $true }
    if (($options.VersionGiven -or -not $options.ReleaseDir) -and
        $options.Version -cnotmatch '\A[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9]+(\.[A-Za-z0-9]+)*)?\z') {
        Stop-Echo 'invalid usage: pass -Version VERSION or -ReleaseDir DIR' 2
    }
    if ($options.Config -and -not [IO.File]::Exists($options.Config)) { Stop-Echo 'the -Config file is not readable' }
    if ($options.ApiKeyFile -and -not [IO.File]::Exists($options.ApiKeyFile)) {
        Stop-Echo 'the -OpenAIApiKeyFile file is not readable'
    }
    return $options
}

function Write-EchoUsage {
    foreach ($line in @(
            'Usage: quickstart.ps1 [-Version VERSION | -ReleaseDir DIR] [-Config FILE] [-OpenAIApiKeyFile FILE]',
            '                      [-Adb PATH] [-Serial DEVICE] [-Ssid NAME]',
            'Installs Echo on a rooted Echo Show 8 or 5 (2nd gen) from Windows x86_64: finds adb, waits for the Echo,',
            'verifies echo-setup, joins Wi-Fi when needed, runs install and offers to resume a timed-out setup.',
            '-ReleaseDir takes a downloaded release or an echo-release-<sha> Actions artifact, unpacked.',
            '-Config replaces the config on the Echo, also on an update; without it the installed config is kept.',
            'With irm|iex, set ECHO_SETUP_CONFIG and ECHO_SETUP_OPENAI_API_KEY_FILE to file paths first.',
            'The Wi-Fi password is only asked at its prompt; there is no password option.')) {
        Write-EchoLine $line
    }
}

function Invoke-EchoCapture {
    param([string]$File, [string[]]$Arguments)
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $lines = @(& $File @Arguments 2>$null | ForEach-Object { [string]$_ })
    return @{ Code = $LASTEXITCODE; Lines = $lines }
}

function Find-EchoAdb {
    param([string]$Explicit)
    if ($Explicit) {
        if ([IO.File]::Exists($Explicit)) { return [IO.Path]::GetFullPath($Explicit) }
        Stop-Echo "no adb executable at the -Adb path. Download platform-tools for Windows from $EchoPlatformTools"
    }
    # The same places echo-setup searches, in its order.
    $roots = @([string]$env:PATH -split ';' | Where-Object { $_ })
    foreach ($name in @('ANDROID_HOME', 'ANDROID_SDK_ROOT')) {
        $root = [Environment]::GetEnvironmentVariable($name)
        if ($root) { $roots += "$root\platform-tools" }
    }
    if ($env:LOCALAPPDATA) { $roots += "$env:LOCALAPPDATA\Android\Sdk\platform-tools" }
    if ($env:HOME) { $roots += "$env:HOME\Android\Sdk\platform-tools" }
    foreach ($root in $roots) {
        try { $candidate = [IO.Path]::Combine($root.Trim('"'), 'adb.exe') } catch { continue }
        if ([IO.File]::Exists($candidate)) { return $candidate }
    }
    Stop-Echo ("adb was not found. Download platform-tools for Windows from $EchoPlatformTools, unzip it, " +
        'then add its folder to PATH or run again with -Adb PATH\platform-tools\adb.exe.')
}

function Get-EchoDeviceState {
    param([string]$Adb, [string]$Serial)
    $result = Invoke-EchoCapture $Adb @('devices')
    $lines = @($result.Lines | ForEach-Object { $_.Trim() })
    $start = [Array]::IndexOf($lines, 'List of devices attached')
    if ($result.Code -ne 0 -or $start -lt 0) { return @{ Message = 'adb could not list devices; retrying.' } }
    $devices = @($lines | Select-Object -Skip ($start + 1) | Where-Object { $_ } | ForEach-Object { , @($_ -split '\s+') })
    if ($Serial) { $devices = @($devices | Where-Object { $_[0] -ceq $Serial }) }
    if ($devices.Count -eq 0) {
        $what = if ($Serial) { 'the -Serial device' } else { 'an Echo' }
        return @{ Message = "Waiting for $what on USB with root adb enabled." }
    }
    if ($devices.Count -gt 1) {
        return @{ Message = "$($devices.Count) adb devices are connected. Unplug the others or pass -Serial DEVICE." }
    }
    if ($devices[0].Count -lt 2 -or $devices[0][1] -cne 'device') {
        return @{ Message = 'The Echo is connected but not ready for adb; replug it and allow USB debugging.' }
    }
    return @{ Serial = $devices[0][0] }
}

function Wait-EchoDevice {
    param([string]$Adb, [string]$Serial)
    $shown = $null
    for ($poll = 0; $poll -lt $EchoDevicePolls; $poll++) {
        if ($poll -gt 0) { Start-Sleep -Seconds $EchoDevicePollSeconds }
        $state = Get-EchoDeviceState $Adb $Serial
        if ($state.Serial) { return $state.Serial }
        if ($state.Message -cne $shown) {
            $shown = $state.Message
            Write-EchoLine "$shown Press Ctrl+C to stop."
        }
    }
    Stop-Echo 'no single ready Echo appeared within 5 minutes. Check the cable and root adb, then run again.'
}

function Confirm-EchoModel {
    param([string]$Adb, [string]$Serial)
    $result = Invoke-EchoCapture $Adb @('-s', $Serial, 'shell', 'getprop', 'ro.product.device')
    $codename = ($result.Lines -join "`n").Trim()
    if ($result.Code -ne 0 -or $codename -cnotmatch '\A[A-Za-z0-9_.-]{1,64}\z') {
        Stop-Echo 'could not read the model (ro.product.device) over adb. Check root adb, then run again.'
    }
    if (@($EchoModels.Keys) -cnotcontains $codename) {
        $supported = (@($EchoModels.Keys) | ForEach-Object { "$_ ($($EchoModels[$_]))" }) -join ' and '
        Stop-Echo "this device is '$codename'. Echo installs only on $supported. Nothing was changed."
    }
    Write-EchoLine "Found an $($EchoModels[$codename]) ($codename)."
}

function New-EchoPrivateDirectory {
    $path = Join-Path ([IO.Path]::GetTempPath()) ('echo-quickstart-' + [Guid]::NewGuid().ToString('N'))
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($identity, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
    $acl.AddAccessRule($rule)
    # Apply the protected ACL at creation, before any untrusted bytes arrive.
    $directory = [IO.DirectoryInfo]::new($path)
    if ($PSVersionTable.PSVersion.Major -ge 7) { [IO.FileSystemAclExtensions]::Create($directory, $acl) } else { $directory.Create($acl) }
    return $path
}

function Get-EchoChecksum {
    param([string]$Checksums, [string]$Asset)
    $selected = @([IO.File]::ReadAllLines($Checksums) | Where-Object { ($_ -split '\s+')[1] -ceq $Asset })
    if ($selected.Count -ne 1 -or $selected[0] -cnotmatch ('\A([0-9a-f]{64})\s+' + [Regex]::Escape($Asset) + '\z')) {
        Stop-Echo "SHA256SUMS has no single valid row for $Asset"
    }
    return $Matches[1]
}

function Test-EchoDigest {
    param([string]$Path, [string]$Digest, [string]$Asset)
    if ((Get-FileHash -LiteralPath $Path -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant() -cne $Digest) {
        Stop-Echo "$Asset does not match SHA256SUMS (checksum mismatch). Download the release again."
    }
}

function Read-EchoBlock {
    param([IO.Stream]$Stream, [byte[]]$Buffer, [int]$Count)
    $offset = 0
    while ($offset -lt $Count) {
        $read = $Stream.Read($Buffer, $offset, $Count - $offset)
        if ($read -le 0) { Stop-Echo 'the release archive is incomplete' }
        $offset += $read
    }
}

# A release archive is USTAR with regular files only (scripts/package-dist.py); echo-setup verifies the MANIFEST.
function Expand-EchoArchive {
    param([string]$Archive, [string]$Destination)
    $ascii = [Text.Encoding]::ASCII
    $header = New-Object byte[] 512
    $buffer = New-Object byte[] 65536
    $gzip = [IO.Compression.GZipStream]::new([IO.File]::OpenRead($Archive), [IO.Compression.CompressionMode]::Decompress)
    try {
        while ($true) {
            Read-EchoBlock $gzip $header 512
            if (-not ($header -ne 0)) { return }
            $name = $ascii.GetString($header, 0, 100).Split([char]0)[0]
            $prefix = $ascii.GetString($header, 345, 155).Split([char]0)[0]
            if ($prefix) { $name = "$prefix/$name" }
            $size = $ascii.GetString($header, 124, 12).Trim([char[]]@([char]0, ' '))
            $safe = $name -cmatch '\A[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*\z' -and -not (@($name -split '/') -contains '..')
            if ($ascii.GetString($header, 257, 5) -cne 'ustar' -or $header[156] -notin @(0, 48) -or
                $size -cnotmatch '\A[0-7]{1,11}\z' -or -not $safe -or @($name -split '/') -contains '.') {
                Stop-Echo 'the release archive has an unexpected member'
            }
            $remaining = [Convert]::ToInt64($size, 8)
            $padding = [int]((512 - ($remaining % 512)) % 512)
            $target = [IO.Path]::Combine($Destination, $name.Replace('/', '\'))
            $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
            $output = [IO.File]::Open($target, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
            try {
                while ($remaining -gt 0) {
                    $chunk = [int][Math]::Min($remaining, $buffer.Length)
                    Read-EchoBlock $gzip $buffer $chunk
                    $output.Write($buffer, 0, $chunk)
                    $remaining -= $chunk
                }
            } finally { $output.Dispose() }
            if ($padding) { Read-EchoBlock $gzip $buffer $padding }
        }
    } finally { $gzip.Dispose() }
}

function Initialize-EchoLocalRelease {
    param([hashtable]$Options, [string]$Temporary)
    $directory = $Options.ReleaseDir
    if (-not [IO.Directory]::Exists($directory)) { Stop-Echo 'the -ReleaseDir directory does not exist' }
    $pattern = '\Aecho-setup-(.+)-windows-x86_64\.exe\z'
    $versions = @([IO.Directory]::GetFiles($directory) | ForEach-Object { [IO.Path]::GetFileName($_) } |
            Where-Object { $_ -cmatch $pattern } | ForEach-Object { $_ -creplace $pattern, '$1' } | Sort-Object -Unique)
    if ($Options.VersionGiven) { $versions = @($versions | Where-Object { $_ -ceq $Options.Version }) }
    if ($versions.Count -ne 1) {
        Stop-Echo ("-ReleaseDir needs exactly one echo-setup-VERSION-windows-x86_64.exe; found $($versions.Count). " +
            'Pass -Version VERSION to choose one.')
    }
    $version = $versions[0]
    $checksums = Join-Path $directory 'SHA256SUMS'
    if (-not [IO.File]::Exists($checksums)) { Stop-Echo '-ReleaseDir has no SHA256SUMS' }
    $bundle = Join-Path $Temporary 'bundle'
    foreach ($asset in @("echo-setup-$version-windows-x86_64.exe", "echo-$version-armv7.tar.gz")) {
        $source = Join-Path $directory $asset
        if (-not [IO.File]::Exists($source)) { Stop-Echo "-ReleaseDir has no $asset" }
        $digest = Get-EchoChecksum $checksums $asset
        # Hash the private copy that runs or unpacks, never the shared original.
        $copy = Join-Path $Temporary $asset
        [IO.File]::Copy($source, $copy)
        Test-EchoDigest $copy $digest $asset
    }
    Expand-EchoArchive (Join-Path $Temporary "echo-$version-armv7.tar.gz") $bundle
    Write-EchoLine "Verified release $version from -ReleaseDir against its SHA256SUMS."
    return @{ Exe = (Join-Path $Temporary "echo-setup-$version-windows-x86_64.exe"); Source = @('--from-dir', $bundle)
        Version = $version }
}

function Initialize-EchoDownload {
    param([hashtable]$Options, [string]$Temporary)
    $version = $Options.Version
    $asset = "echo-setup-$version-windows-x86_64.exe"
    $binary = Join-Path $Temporary $asset
    $checksums = Join-Path $Temporary 'SHA256SUMS'
    $origin = "https://github.com/portpowered/portos-echo/releases/download/v$version"
    try {
        Get-EchoReleaseFile ([Uri]"$origin/$asset") $binary
        Get-EchoReleaseFile ([Uri]"$origin/SHA256SUMS") $checksums
    } catch {
        if ($_.Exception.Data.Contains('echo-quickstart')) { throw }
        Stop-Echo "could not download release $version. Check the version and the PC's internet connection."
    }
    Test-EchoDigest $binary (Get-EchoChecksum $checksums $asset) $asset
    Write-EchoLine "Downloaded and verified echo-setup $version."
    return @{ Exe = $binary; Source = @('--version', $version); Version = $version }
}

function Get-EchoWifi {
    param([hashtable]$Setup, [string[]]$Common)
    for ($poll = 0; $poll -lt $EchoWifiPolls; $poll++) {
        if ($poll -gt 0) { Start-Sleep -Seconds $EchoWifiPollSeconds }
        $wifi = Read-EchoWifi $Setup $Common
        if ($wifi.State -cne 'unknown') { return $wifi }
    }
    return $wifi
}

function Read-EchoWifi {
    param([hashtable]$Setup, [string[]]$Common)
    $result = Invoke-EchoCapture $Setup.Exe (@('wifi', 'status', '--json') + $Common)
    foreach ($line in $result.Lines) {
        try { $reply = $line | ConvertFrom-Json } catch { continue }
        if ($reply.command -cne 'wifi') { continue }
        if ($reply.ok -eq $true -and $reply.reachable -eq $true) {
            $name = if ($reply.ssid) { [Regex]::Replace([string]$reply.ssid, '\p{C}', '?') } else { 'a network' }
            return @{ State = 'connected'; Ssid = $name }
        }
        if ($reply.ok -eq $true) { return @{ State = 'disconnected' } }
        if ($reply.error -ceq 'wifi-unsupported') { return @{ State = 'not-installed' } }
    }
    return @{ State = 'unknown' }
}

function ConvertTo-EchoArgument {
    param([string]$Value)
    if ($Value -and $Value -notmatch '[\s"]') { return $Value }
    # Windows argv quoting: double the backslashes before a quote or the closing quote.
    $quoted = [Regex]::Replace($Value, '(\\*)"', { param($match) ($match.Groups[1].Value * 2) + '\"' })
    $quoted = [Regex]::Replace($quoted, '(\\+)\z', { param($match) $match.Groups[1].Value * 2 })
    return '"' + $quoted + '"'
}

# Process.Start wraps redirected stdin in a writer that emits its encoding's preamble at once. With a UTF-8
# console (chcp 65001) that is a BOM ahead of the password. Give the writer UTF-8 without one: pwsh takes it
# directly; Windows PowerShell only reads the console's input encoding, so swap that around Start. A console
# encoding with a preamble is UTF-8, so the swap keeps code page 65001 and the console is unchanged.
function Start-EchoRawInput {
    param([Diagnostics.ProcessStartInfo]$Info)
    $plain = [Text.UTF8Encoding]::new($false)
    if ($Info.PSObject.Properties['StandardInputEncoding']) {
        $Info.StandardInputEncoding = $plain
        return [Diagnostics.Process]::Start($Info)
    }
    $console = $null
    try { $console = [Console]::InputEncoding } catch [IO.IOException] { }
    if (-not $console -or $console.GetPreamble().Length -eq 0) { return [Diagnostics.Process]::Start($Info) }
    [Console]::InputEncoding = $plain
    try { return [Diagnostics.Process]::Start($Info) } finally { [Console]::InputEncoding = $console }
}

function Invoke-EchoSecretInput {
    param([string]$File, [string[]]$Arguments, [Security.SecureString]$Secret)
    $info = [Diagnostics.ProcessStartInfo]::new($File)
    $info.Arguments = (@($Arguments | ForEach-Object { ConvertTo-EchoArgument $_ }) -join ' ')
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $process = Start-EchoRawInput $info
    $pointer = [IntPtr]::Zero
    $characters = New-Object char[] ($Secret.Length + 1)
    $bytes = $null
    try {
        $pointer = [Runtime.InteropServices.Marshal]::SecureStringToGlobalAllocUnicode($Secret)
        [Runtime.InteropServices.Marshal]::Copy($pointer, $characters, 0, $Secret.Length)
        $characters[$Secret.Length] = [char]10
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes($characters)
        try { $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length) } catch [IO.IOException] { }
    } finally {
        # Zero every plaintext copy this script made; only echo-setup's stdin carried it.
        [Array]::Clear($characters, 0, $characters.Length)
        if ($bytes) { [Array]::Clear($bytes, 0, $bytes.Length) }
        if ($pointer -ne [IntPtr]::Zero) { [Runtime.InteropServices.Marshal]::ZeroFreeGlobalAllocUnicode($pointer) }
        try { $process.StandardInput.Close() } catch [IO.IOException] { }
    }
    $process.WaitForExit()
    return $process.ExitCode
}

function Read-EchoYes {
    param([string]$Question)
    $answer = [string](Read-Host -Prompt "$Question [Y/n]")
    return $answer.Trim() -match '\A(y|yes)?\z'
}

function Join-EchoWifi {
    param([hashtable]$Setup, [string[]]$Common, [string]$Ssid)
    while ($true) {
        $name = if ($Ssid) { $Ssid } else { [string](Read-Host -Prompt 'Wi-Fi network name (SSID) for the Echo') }
        $Ssid = $null
        $length = [Text.Encoding]::UTF8.GetByteCount($name)
        if ($length -lt 1 -or $length -gt 32 -or $name.StartsWith('-')) {
            Write-EchoLine 'A network name is 1 to 32 bytes and does not start with -.'
            continue
        }
        $secret = Read-Host -Prompt "Password for $name (press Enter for an open network)" -AsSecureString
        try {
            $code = Invoke-EchoSecretInput $Setup.Exe (@('wifi', 'join', '--ssid', $name) + $Common) $secret
        } finally { $secret.Dispose() }
        if ($code -eq 0) { return $true }
        if (-not (Read-EchoYes 'Wi-Fi join failed. Try again?')) { return $false }
    }
}

function Invoke-EchoInstall {
    param([hashtable]$Setup, [string[]]$Arguments)
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $failure = $null
    & $Setup.Exe @Arguments 2>&1 | ForEach-Object {
        if ($_ -is [Management.Automation.ErrorRecord]) {
            $text = $_.ToString()
            if ($text -cmatch '\Aecho-setup: ([a-z0-9_-]+)\.') { $failure = $Matches[1] }
            [Console]::Error.WriteLine($text)
        } else { [Console]::Out.WriteLine([string]$_) }
    }
    return @{ Code = $LASTEXITCODE; Failure = $failure }
}

# The installed release and its [live] mode label from status; each is $null when status cannot tell.
function Get-EchoInstalled {
    param([hashtable]$Setup, [string[]]$Common)
    $installed = @{ Version = $null; Mode = $null }
    $result = Invoke-EchoCapture $Setup.Exe (@('status', '--json') + $Common)
    foreach ($line in $result.Lines) {
        try { $reply = $line | ConvertFrom-Json } catch { continue }
        if ($reply.command -cne 'status') { continue }
        if ($reply.versions.current -is [string]) {
            $installed.Version = [Regex]::Replace($reply.versions.current, '\p{C}', '?')
        }
        if ($reply.auth_mode -is [string]) { $installed.Mode = $reply.auth_mode }
        break
    }
    return $installed
}

# install resumes only the release it installed and refuses another one; update replaces an installed release.
# Both keep the Echo's installed config and refuse a different one unless forced, so a given -Config goes with
# --force and replaces it; without -Config the installed config is kept.
function Get-EchoSetupArguments {
    param([hashtable]$Setup, [hashtable]$Options, [string[]]$Common, [string]$Installed)
    $update = $Installed -and $Installed -cne $Setup.Version
    $arguments = @($(if ($update) { 'update' } else { 'install' })) + $Setup.Source
    if ($Options.Config) { $arguments += @('--config', $Options.Config, '--force') }
    # Only the path crosses argv; echo-setup reads the key itself.
    if ($Options.ApiKeyFile) { $arguments += @('--openai-api-key-file', $Options.ApiKeyFile) }
    if ($update) { Write-EchoLine "Updating the Echo from $Installed to $($Setup.Version)." }
    if ($Options.Config -and $Installed) { Write-EchoLine 'The -Config file replaces the config installed on the Echo.' }
    return $arguments + $Common
}

# A config file's [live] mode, read line by line as the example configs write it: mode = "api_key".
function Test-EchoApiKeyConfig {
    param([string]$Path)
    $section = ''
    foreach ($line in [IO.File]::ReadAllLines($Path)) {
        $text = $line.Trim()
        if ($text -match '^\[\s*([^\]]*?)\s*\]') { $section = $Matches[1]; continue }
        if ($section -ceq 'live' -and $text -cmatch '^mode\s*=\s*["'']api_key["'']') { return $true }
    }
    return $false
}

# API-key mode has no ChatGPT sign-in. The applied config decides: the -Config file, else the installed one;
# a key file needs API-key mode, which echo-setup checks.
function Write-EchoInstallSteps {
    param([hashtable]$Options, [string]$InstalledMode)
    $apiKey = if ($Options.ApiKeyFile) { $true } elseif ($Options.Config) {
        Test-EchoApiKeyConfig $Options.Config
    } else { $InstalledMode -ceq 'api_key' }
    $signIn = if ($apiKey) { '' } else { 'sign in to ChatGPT on the Echo screen, ' }
    Write-EchoLine "Installing. When asked, $($signIn)approve any Port OS code in a browser, then say `"Computer`"."
}

function Write-EchoStatus {
    param([hashtable]$Setup, [string[]]$Common)
    $result = Invoke-EchoCapture $Setup.Exe (@('status', '--json') + $Common)
    foreach ($line in $result.Lines) {
        try { $reply = $line | ConvertFrom-Json } catch { continue }
        if ($reply.command -cne 'status') { continue }
        $version = if ($reply.versions.current) { $reply.versions.current } else { 'unknown' }
        $link = if ($reply.hassmic_link) { $reply.hassmic_link } else { 'unknown' }
        Write-EchoLine "Echo $version is $($reply.process) as $($reply.process_user); the hassmic link is $link."
        return
    }
    Write-EchoLine 'The Echo is installed; its status could not be read. Run echo-setup status for details.'
}

function Invoke-EchoQuickstart {
    param([object[]]$Arguments)
    $options = Read-EchoArguments $Arguments
    if ($options.Help) { Write-EchoUsage; return 0 }
    $adb = Find-EchoAdb $options.Adb
    $serial = Wait-EchoDevice $adb $options.Serial
    Confirm-EchoModel $adb $serial
    $temporary = New-EchoPrivateDirectory
    try {
        $setup = if ($options.ReleaseDir) { Initialize-EchoLocalRelease $options $temporary } else { Initialize-EchoDownload $options $temporary }
        # The installer selects the same device: one ready device, or the -Serial one.
        $common = @('--adb', $adb)
        if ($options.Serial) { $common += @('--serial', $options.Serial) }
        $wifi = Get-EchoWifi $setup $common
        switch ($wifi.State) {
            'connected' { Write-EchoLine "Wi-Fi: connected to $($wifi.Ssid)." }
            'disconnected' {
                Write-EchoLine 'The Echo is not on Wi-Fi.'
                $null = Join-EchoWifi $setup $common $options.Ssid
            }
            'not-installed' {
                Write-EchoLine ('Wi-Fi can be set once the Echo software is installed. If the Echo then cannot ' +
                    'reach the internet, this script asks for the network and resumes.')
            }
            default { Write-EchoLine 'Could not read the Echo Wi-Fi status; continuing.' }
        }
        $rechecked = $false
        while ($true) {
            # Read the installed release each time: a resumed update finds its release installed and resumes it.
            $installed = Get-EchoInstalled $setup $common
            $arguments = Get-EchoSetupArguments $setup $options $common $installed.Version
            Write-EchoInstallSteps $options $installed.Mode
            $result = Invoke-EchoInstall $setup $arguments
            if ($result.Code -eq 0) { break }
            if ($null -eq $result.Code) { return 1 }
            if ($result.Code -eq 2) { return 2 }
            # The installed release could not be read before; read it again and update once.
            if ($result.Failure -ceq 'a2_version_mismatch' -and $arguments[0] -ceq 'install' -and -not $rechecked) {
                $rechecked = $true
                $current = (Get-EchoInstalled $setup $common).Version
                if ($current -and $current -cne $setup.Version) { continue }
            }
            # Install stops with setup_wifi_required while the Echo is offline. It leaves the Echo software
            # running, so the Wi-Fi command works; it may also have joined on the Echo screen meanwhile.
            $joined = $false
            $wifi = Get-EchoWifi $setup $common
            if ($wifi.State -ceq 'disconnected') {
                Write-EchoLine 'The Echo is not on Wi-Fi, so it cannot reach ChatGPT or Port OS.'
                $joined = Join-EchoWifi $setup $common $options.Ssid
            } elseif ($result.Failure -ceq 'setup_wifi_required' -and $wifi.State -ceq 'connected') {
                Write-EchoLine "Wi-Fi: connected to $($wifi.Ssid)."
                $joined = $true
            }
            if (-not $joined -and $result.Code -ne 3 -and $result.Failure -cne 'setup_relink_required') {
                [Console]::Error.WriteLine('echo-quickstart: install stopped; follow the echo-setup message above, then run this script again.')
                return $result.Code
            }
            # The release is installed, started and admits voice; only the closing wake check found no "Computer".
            if ($result.Failure -ceq 'setup_wake_unheard') {
                Write-EchoLine ('The install itself is done: the Echo is installed and running. No "Computer" was ' +
                    'heard in time; say "Computer" near the Echo to check voice, or resume to wait for it.')
            }
            if (-not (Read-EchoYes 'Run install again with the same options to resume?')) {
                Write-EchoLine 'Stopped. Run this script again with the same options to resume.'
                return $result.Code
            }
        }
        Write-EchoStatus $setup $common
        Write-EchoLine 'Done. Say "Computer", then ask a question.'
        return 0
    } finally {
        Remove-Item -LiteralPath $temporary -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$EchoExit = 1
try {
    $EchoExit = Invoke-EchoQuickstart @($args)
} catch {
    if ($_.Exception.Data.Contains('echo-quickstart')) {
        [Console]::Error.WriteLine('echo-quickstart: ' + $_.Exception.Message)
        $EchoExit = $_.Exception.Data['echo-quickstart']
    } else {
        [Console]::Error.WriteLine('echo-quickstart: unexpected failure (' + $_.Exception.GetType().Name + '); run it again.')
    }
}
# A file run exits with the code; irm|iex keeps the operator's window open and sets $LASTEXITCODE.
if ($EchoQuickstartFile) { exit $EchoExit }
$global:LASTEXITCODE = $EchoExit
