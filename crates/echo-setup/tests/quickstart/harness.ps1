# T3 quickstart harness: scripted prompts, recorded sleeps, local release files. No network, adb or device.
Import-Module Microsoft.PowerShell.Utility -ErrorAction Stop
$QuickstartRoot = $env:ECHO_SETUP_TEST_QUICKSTART
if ([IO.File]::Exists((Join-Path $QuickstartRoot 'utf8-console'))) {
    # A UTF-8 console (chcp 65001) whose encoding carries a BOM, as on hosted runners, and a UTF-8 pipeline.
    [Console]::InputEncoding = [Text.Encoding]::UTF8
    $OutputEncoding = [Text.Encoding]::UTF8
}

function Read-Host {
    param([Parameter(Position = 0)][string]$Prompt, [switch]$AsSecureString)
    $log = Join-Path $QuickstartRoot 'prompts'
    $index = if ([IO.File]::Exists($log)) { [IO.File]::ReadAllLines($log).Count } else { 0 }
    [IO.File]::AppendAllText($log, $Prompt + "`n")
    $answers = ConvertFrom-Json -InputObject $env:ECHO_QUICKSTART_TEST_ANSWERS
    if ($index -ge @($answers).Count) { throw 'unexpected prompt' }
    $answer = [string]@($answers)[$index]
    if (-not $AsSecureString) { return $answer }
    $secure = [Security.SecureString]::new()
    foreach ($character in $answer.ToCharArray()) { $secure.AppendChar($character) }
    return $secure
}

# The device wait is counted, never slept.
function Start-Sleep {
    param([int]$Seconds)
    [IO.File]::AppendAllText((Join-Path $QuickstartRoot 'sleeps'), "$Seconds`n")
}

function Invoke-WebRequest {
    param($Uri, $OutFile, [switch]$PassThru, [switch]$UseBasicParsing, $MaximumRedirection, $TimeoutSec, $ErrorAction)
    if ($MaximumRedirection -ne 0 -or $TimeoutSec -le 0 -or $TimeoutSec -gt 120) { throw 'unexpected request' }
    [IO.File]::AppendAllText((Join-Path $QuickstartRoot 'requests'), $Uri.AbsoluteUri + "`n")
    $asset = [IO.Path]::GetFileName($Uri.AbsolutePath)
    [IO.File]::Copy((Join-Path (Join-Path $QuickstartRoot 'release') $asset), $OutFile, $true)
    return @{ StatusCode = 200 }
}

$quickstart = Join-Path $QuickstartRoot 'quickstart.ps1'
if ($env:ECHO_SETUP_TEST_PIPE -eq '1') {
    # Invoke-Expression receives the rendered source as irm|iex does, so the script must not exit.
    & { Invoke-Expression ([IO.File]::ReadAllText($quickstart)) } @args
    [Console]::Out.WriteLine('harness: the window stays open')
} else {
    & $quickstart @args
}
exit $LASTEXITCODE
