# Install checksum-verified Pengby from Pengby Cloud: the CLI, then Desktop. No administrator rights required.
# Runs in its own scope, so `irm https://pengby.com/install.ps1 | iex` leaves no variables behind.
# $env:PENGBY_NO_DESKTOP='1' installs only the CLI; PENGBY_PRODUCT='cli', 'desktop', 'router' or 'runner'
# installs only that one (`pengby upgrade` installs the CLI this way). install-router.ps1 and install-runner.ps1 install
# Pengby Router and Pengby Model Runner: they are this script with another $DefaultProduct, the one line the Cloud changes.
& {
$DefaultProduct = 'all'
$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 draws a progress bar per chunk (very slow downloads) and may not offer TLS 1.2;
# PowerShell 7 shows download progress without that cost.
$ProgressPreference = if ($PSVersionTable.PSVersion.Major -ge 7) { 'Continue' } else { 'SilentlyContinue' }
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
# Pengby was called Haarness first: a setting under its former name ($env:HAARNESS_CHANNEL) counts where the new one is
# unset.
function Get-Setting([string]$Name, [string]$Default) {
    foreach ($Prefix in 'PENGBY_', 'HAARNESS_') {
        $Value = [Environment]::GetEnvironmentVariable($Prefix + $Name)
        if ($Value) { return $Value }
    }
    $Default
}
$Base = (Get-Setting 'RELEASE_URL' 'https://pengby.com').TrimEnd('/')
$Uri = [Uri]$Base
if ($Uri.Scheme -ne 'https' -and -not ($Uri.Scheme -eq 'http' -and $Uri.IsLoopback)) { throw 'Release URL requires HTTPS' }
$Channel = Get-Setting 'CHANNEL' 'stable'
$Version = Get-Setting 'VERSION' 'latest'
$Product = Get-Setting 'PRODUCT' $DefaultProduct
$NoDesktop = (Get-Setting 'NO_DESKTOP' '0') -notin @('0','false','no')
if ($Channel -notin @('stable','preview') -or $Version -notmatch '^[a-zA-Z0-9][a-zA-Z0-9._+-]*$' -or $Product -notin @('all','cli','desktop','router','runner')) { throw 'Invalid release selection' }
# The machine's own architecture: an x64 PowerShell emulated on ARM64 reports AMD64 everywhere else.
$Native = (Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' -Name PROCESSOR_ARCHITECTURE -ErrorAction SilentlyContinue).PROCESSOR_ARCHITECTURE
if (-not $Native) { $Native = $env:PROCESSOR_ARCHITECTURE }
$Arch = switch ($Native) { 'ARM64' { 'arm64' } 'AMD64' { 'x64' } default { throw "Unsupported architecture: $Native" } }
# An install from before the new name stays in its folder, which is on PATH already.
$InstallDir = Get-Setting 'INSTALL_DIR' ''
if (-not $InstallDir) {
    $InstallDir = Join-Path $env:LOCALAPPDATA 'Pengby\bin'
    $FormerDir = Join-Path $env:LOCALAPPDATA 'Haarness\bin'
    if (-not (Test-Path -LiteralPath $InstallDir) -and (Test-Path -LiteralPath $FormerDir)) { $InstallDir = $FormerDir }
}
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$InstallDir = (Get-Item -LiteralPath $InstallDir).FullName
$Temporary = Join-Path $InstallDir ('.pengby-install-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $Temporary | Out-Null
# Where this run moved each program, by name: what Move-Back restores.
$MovedBackups = @{}
# Moves a program out of the way: a running Windows executable cannot be overwritten or deleted, but it can be renamed.
# The copy an earlier upgrade moved may still be running too, and then keeps its name: this one gets a name of its own.
function Move-Aside([string]$Name) {
    $Target = Join-Path $InstallDir "$Name.exe"
    if (-not (Test-Path -LiteralPath $Target)) { return }
    $Backup = Join-Path $InstallDir "$Name.previous.exe"
    Remove-Item -LiteralPath $Backup -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $Backup) {
        $Backup = Join-Path $InstallDir "$Name.previous.$([guid]::NewGuid().ToString('N').Substring(0, 8)).exe"
    }
    Move-Item -Force -LiteralPath $Target -Destination $Backup
    $MovedBackups[$Name] = $Backup
}
function Move-Back([string]$Name) {
    $Backup = $MovedBackups[$Name]
    if ($Backup -and (Test-Path -LiteralPath $Backup)) { Move-Item -Force -LiteralPath $Backup -Destination (Join-Path $InstallDir "$Name.exe") }
}
function Install-PengbyProduct([string]$Item) {
    # The CLI, the router and the runner are programs ($Command.exe); Desktop is its setup wizard. $Title is what
    # messages call it, and $Former the name the command had, which goes on running it (the runner never had another).
    $Kind = if ($Item -eq 'desktop') { 'exe' } else { 'binary' }
    $Command = @{ cli = 'pengby'; router = 'pengby-router'; runner = 'pengby-runner' }[$Item]
    $Former = @{ cli = 'haarness'; router = 'haarness-router' }[$Item]
    $Title = @{ cli = 'Pengby'; router = 'Pengby Router'; runner = 'Pengby Model Runner'; desktop = 'Pengby Desktop' }[$Item]
    $Url = "$Base/api/v1/releases/$Channel/$Item/download?os=windows&arch=$Arch&kind=$Kind"
    if ($Version -ne 'latest') { $Url += '&version=' + [Uri]::EscapeDataString($Version) }
    $Binary = Join-Path $Temporary $(if ($Command) { "$Command.exe" } else { 'Pengby-Setup.exe' })
    Write-Host "Downloading $(if ($Item -eq 'cli') { 'Pengby CLI' } else { $Title }) for windows $Arch..."
    # Asked with HEAD, the service names the file's checksum, version and, in Content-Location, its address on the
    # release domain, which serves it from Cloudflare's edge. Without that address (an older service, one that
    # refuses HEAD) or when the edge does not deliver, the file comes from the service itself.
    $Response = $null
    $Edge = ''
    try {
        $Resolved = Invoke-WebRequest -UseBasicParsing $Url -Method Head -MaximumRedirection 0 -TimeoutSec 60
        $Edge = [string]$Resolved.Headers['Content-Location']
        # Plain HTTP only from a loopback service, which is all the check above lets through (tests).
        if ($Edge -match '^https://' -or ($Uri.Scheme -eq 'http' -and $Edge -match '^http://(127\.0\.0\.1|localhost):')) {
            Invoke-WebRequest -UseBasicParsing $Edge -OutFile $Binary -MaximumRedirection 0 -TimeoutSec 900
            $Response = $Resolved
        }
    } catch {
        if ($Edge) { Write-Host 'The release download site did not deliver; downloading from the release service instead.' }
    }
    if (-not $Response) {
        try {
            $Response = Invoke-WebRequest -UseBasicParsing $Url -OutFile $Binary -PassThru -MaximumRedirection 0 -TimeoutSec 900
        } catch {
            # Windows PowerShell 5.1 and PowerShell 7 both carry the HTTP status on the exception's response.
            $Status = if ($_.Exception.Response) { [int]$_.Exception.Response.StatusCode } else { 0 }
            if ($Status -ne 404) { throw }
            if ($Version -eq 'latest') { throw "No $Channel release of Pengby $Item for windows $Arch yet; installation left unchanged" }
            throw "Pengby $Item $Version is not on the $Channel channel for windows $Arch; installation left unchanged"
        }
    }
    $Expected = [string]$Response.Headers['x-content-sha256']
    # A service of either name: a current one sends the version under both.
    $Released = [string]$Response.Headers['x-pengby-version']
    if (-not $Released) { $Released = [string]$Response.Headers['x-haarness-version'] }
    if ($Expected -notmatch '^[a-f0-9]{64}$' -or (Get-FileHash -Algorithm SHA256 -LiteralPath $Binary).Hash.ToLowerInvariant() -ne $Expected) { throw 'Checksum mismatch; installation left unchanged' }
    if (-not $Released -or ($Version -ne 'latest' -and $Version -ne $Released)) { throw 'Release version mismatch' }
    # Mark of the Web exists only on Windows ($IsWindows is unset in Windows PowerShell 5.1).
    if ($IsWindows -ne $false) { Unblock-File -LiteralPath $Binary }
    if ($Item -eq 'desktop') {
        # The setup wizard; the script waits for it. (Its silent /S mode could not be shown to work.)
        $Process = Start-Process -FilePath $Binary -Wait -PassThru
        if ($Process.ExitCode -ne 0) { throw "Desktop installer exited $($Process.ExitCode)" }
        Write-Host "Installed Pengby Desktop $Released. Start it from the Start menu."
    } else {
        try { $Reported = & $Binary --version 2>&1 } catch { $Reported = $_ }
        $Names = @($Command, $Former | Where-Object { $_ })
        if ($LASTEXITCODE -ne 0 -or "$Reported" -notin @($Names | ForEach-Object { "$_ $Released" })) {
            throw "The downloaded $Title does not run on this computer; installation left unchanged. $Reported"
        }
        # A release from before the new name (one asked for by version) has the former command only, which its own
        # upgrades replace.
        if ($Former -and "$Reported" -eq "$Former $Released") { $Command = $Former }
        $Target = Join-Path $InstallDir "$Command.exe"
        try {
            foreach ($Name in $Names) { Move-Aside $Name }
            Move-Item -LiteralPath $Binary -Destination $Target
        } catch {
            # One program that cannot be put back keeps neither the others from it nor the reason from being told.
            $Failure = $_
            foreach ($Name in $Names) { try { Move-Back $Name } catch {} }
            throw $Failure
        }
        # The former command is the same file under a second name, or a copy where the disk has no hard links.
        if ($Former -and $Command -ne $Former) {
            $Alias = Join-Path $InstallDir "$Former.exe"
            try { New-Item -ItemType HardLink -Path $Alias -Target $Target | Out-Null } catch {
                try { Copy-Item -LiteralPath $Target -Destination $Alias } catch { Write-Warning "Could not make $Alias run $Target." }
            }
        }
        # This upgrade's backups and earlier ones: gone unless an older copy is still running from one, which a later
        # upgrade then removes.
        foreach ($Name in $Names) {
            foreach ($Stale in Get-ChildItem -LiteralPath $InstallDir -Filter "$Name.previous*.exe" -ErrorAction SilentlyContinue) {
                Remove-Item -LiteralPath $Stale.FullName -Force -ErrorAction SilentlyContinue
            }
        }
        Write-Host "Installed $(if ($Item -in 'router', 'runner') { $Title } else { 'Pengby' }) $Released at $Target"
        $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $Listed = @(($UserPath, $env:Path) -join ';' -split ';' | ForEach-Object { $_.TrimEnd('\') }) -contains $InstallDir.TrimEnd('\')
        $Run = $Command
        if (-not $Listed) {
            if ((Get-Setting 'NO_MODIFY_PATH' '') -eq '1') {
                Write-Host "Add $InstallDir to your user PATH to run $Command from any terminal."
                $Run = $Target
            } else {
                [Environment]::SetEnvironmentVariable('Path', ((@($UserPath, $InstallDir) | Where-Object { $_ }) -join ';'), 'User')
                $env:Path = "$env:Path;$InstallDir"
                Write-Host "Added $InstallDir to your user PATH; open a new terminal to run $Command."
            }
        }
        if ($Item -eq 'router') {
            Write-Host "Run $Run to start it with the provider keys in your environment; its dashboard is at http://127.0.0.1:8080/ui"
        }
        if ($Item -eq 'runner') {
            Write-Host "Download a first model with $Run pull qwen3:4b, or see them all at https://pengby.com/models/local"
        }
    }
}
try {
    Install-PengbyProduct $(if ($Product -eq 'all') { 'cli' } else { $Product })
    if ($Product -eq 'all' -and -not $NoDesktop) {
        # The CLI is installed whatever happens to Desktop; a Desktop failure is reported, not fatal.
        try { Install-PengbyProduct 'desktop' } catch {
            Write-Warning "Pengby Desktop was not installed (the CLI is): $($_.Exception.Message). To retry: `$env:PENGBY_PRODUCT='desktop'; irm $Base/install.ps1 | iex"
        }
    }
} finally { Remove-Item -LiteralPath $Temporary -Recurse -Force -ErrorAction SilentlyContinue }
}
