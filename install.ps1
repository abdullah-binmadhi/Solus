# Solus Windows Installer & Updater (Windows 10 / 11 PowerShell)
# Usage:
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal wezterm
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal rio
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -Terminal wt
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/abdullah-binmadhi/Solus/main/install.ps1))) -NoTerminal
param(
    [ValidateSet('auto', 'wezterm', 'rio', 'wt', 'none')]
    [string]$Terminal = 'auto',
    [switch]$NoTerminal,
    [switch]$DryRun,
    [string]$Tag = ''
)

$ErrorActionPreference = 'Stop'

if ($NoTerminal) {
    if ($PSBoundParameters.ContainsKey('Terminal') -and ($Terminal -notin @('auto', 'none'))) {
        throw "Conflicting options: cannot combine -Terminal $Terminal with -NoTerminal."
    }
    $Terminal = 'none'
}

$Repo = 'abdullah-binmadhi/Solus'
$BaseUrl = if ([string]::IsNullOrWhiteSpace($Tag)) {
    "https://github.com/$Repo/releases/latest/download"
} else {
    "https://github.com/$Repo/releases/download/$Tag"
}
$AssetName = 'solus-windows-x86_64.exe'
$AssetUrl = "$BaseUrl/$AssetName"
$SumsUrl = "$BaseUrl/SHA256SUMS.txt"
$InstallDir = Join-Path $env:LOCALAPPDATA 'solus\bin'
$TargetExe = Join-Path $InstallDir 'solus.exe'

function Test-HasWezTerm {
    if (Get-Command wezterm -ErrorAction SilentlyContinue) { return $true }
    if (Test-Path (Join-Path $env:ProgramFiles 'WezTerm\wezterm.exe')) { return $true }
    return $false
}

function Test-HasRio {
    if (Get-Command rio -ErrorAction SilentlyContinue) { return $true }
    if (Test-Path (Join-Path $env:LOCALAPPDATA 'Programs\Rio\rio.exe')) { return $true }
    return $false
}

function Test-HasWindowsTerminal {
    if (Get-Command wt -ErrorAction SilentlyContinue) { return $true }
    if (Test-Path (Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\wt.exe')) { return $true }
    return $false
}

function Test-HasImageTerminal {
    return (Test-HasWezTerm) -or (Test-HasRio) -or (Test-HasWindowsTerminal)
}

function Resolve-TargetTerminal([string]$Choice) {
    switch ($Choice) {
        'none'    { return '' }
        'wezterm' { if (Test-HasWezTerm) { return '' } else { return 'wezterm' } }
        'rio'     { if (Test-HasRio) { return '' } else { return 'rio' } }
        'wt'      { if (Test-HasWindowsTerminal) { return '' } else { return 'wt' } }
        'auto'    { if (Test-HasImageTerminal) { return '' } else { return 'wezterm' } }
    }
}

function Ensure-Scoop {
    if ($DryRun) {
        if (-not (Get-Command scoop -ErrorAction SilentlyContinue)) {
            Write-Host "▸ [dry-run] Would install Scoop package manager, git, and add 'extras' bucket" -ForegroundColor Magenta
        }
        return
    }
    $ScoopShims = Join-Path $env:USERPROFILE 'scoop\shims'
    if (-not (Get-Command scoop -ErrorAction SilentlyContinue)) {
        Write-Host "▸ Installing Scoop package manager..." -ForegroundColor Magenta
        Set-ExecutionPolicy -ExecutionPolicy RemoteSigned -Scope CurrentUser -Force
        Invoke-RestMethod -Uri 'https://get.scoop.sh' | Invoke-Expression
    }
    if ((Test-Path $ScoopShims) -and (($env:Path.Split(';')) -notcontains $ScoopShims)) {
        $env:Path = "$ScoopShims;$env:Path"
    }
    # Scoop requires git before adding external buckets like 'extras'
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
        Write-Host "▸ Installing git (required by Scoop buckets and ani-cli)..." -ForegroundColor Magenta
        scoop install git
    }
    $Buckets = (scoop bucket list | Out-String)
    if ($Buckets -notmatch 'extras') {
        scoop bucket add extras | Out-Null
    }
}

function Install-WingetPackage([string]$PackageId) {
    if (-not (Get-Command winget -ErrorAction SilentlyContinue)) {
        return $false
    }
    try {
        winget install --id $PackageId -e --silent --accept-package-agreements --accept-source-agreements 2>$null | Out-Null
        return ($LASTEXITCODE -eq 0)
    } catch {
        return $false
    }
}

function Install-TerminalChoice([string]$Term) {
    if ([string]::IsNullOrWhiteSpace($Term)) { return }

    if ($DryRun) {
        Write-Host "▸ [dry-run] Would install terminal: $Term" -ForegroundColor Magenta
        return
    }

    Write-Host "▸ Installing $Term terminal for crisp HD cover art..." -ForegroundColor Magenta
    switch ($Term) {
        'wezterm' {
            try {
                Ensure-Scoop
                scoop install wezterm
            } catch {
                if (-not (Install-WingetPackage 'wez.wezterm')) {
                    Write-Warning "Could not auto-install WezTerm. Install it from https://wezfurlong.org/wezterm/ (Solus will still install)."
                }
            }
        }
        'rio' {
            try {
                Ensure-Scoop
                scoop install rio
            } catch {
                if (-not (Install-WingetPackage 'raphamorim.rio')) {
                    Write-Warning "Could not auto-install Rio. Install it from https://rioterm.com/ (Solus will still install)."
                }
            }
        }
        'wt' {
            if (-not (Install-WingetPackage 'Microsoft.WindowsTerminal')) {
                try {
                    Ensure-Scoop
                    scoop install windows-terminal
                } catch {
                    Write-Warning "Could not auto-install Windows Terminal. Install it from the Microsoft Store (Solus will still install)."
                }
            }
        }
    }
}

function Add-UserPathEntry([string]$Dir) {
    if ($DryRun) {
        Write-Host "▸ [dry-run] Would ensure $Dir is in User PATH" -ForegroundColor Magenta
        return
    }
    $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $UserPath) { $UserPath = '' }
    $UserParts = @($UserPath.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    $HasUserEntry = $false
    foreach ($Part in $UserParts) {
        if ($Part.TrimEnd('\') -ieq $Dir.TrimEnd('\')) {
            $HasUserEntry = $true
            break
        }
    }
    if (-not $HasUserEntry) {
        $NewUserPath = ($UserParts + $Dir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $NewUserPath, 'User')
    }

    $SessionParts = @($env:Path.Split(';') | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    $HasSessionEntry = $false
    foreach ($Part in $SessionParts) {
        if ($Part.TrimEnd('\') -ieq $Dir.TrimEnd('\')) {
            $HasSessionEntry = $true
            break
        }
    }
    if (-not $HasSessionEntry) {
        $env:Path = "$env:Path;$Dir"
    }
}

Write-Host "▸ Setting up Solus for Windows (terminal: $Terminal)..." -ForegroundColor Magenta

# 1. Playback dependencies (git, mpv, ani-cli, yt-dlp, ffmpeg)
$NeededPlayback = @('git', 'mpv', 'ani-cli', 'yt-dlp', 'ffmpeg')
$MissingPlayback = @()
foreach ($Pkg in $NeededPlayback) {
    if (-not (Get-Command $Pkg -ErrorAction SilentlyContinue)) {
        $MissingPlayback += $Pkg
    }
}

$WantTerminal = Resolve-TargetTerminal $Terminal

if ($MissingPlayback.Count -gt 0) {
    if ($DryRun) {
        Ensure-Scoop
        Write-Host "▸ [dry-run] Would install playback dependencies ($($MissingPlayback -join ', ')) via Scoop" -ForegroundColor Magenta
    } else {
        Ensure-Scoop
        $RemainingPlayback = @($MissingPlayback | Where-Object { -not (Get-Command $_ -ErrorAction SilentlyContinue) })
        if ($RemainingPlayback.Count -gt 0) {
            Write-Host "▸ Installing playback dependencies ($($RemainingPlayback -join ', '))..." -ForegroundColor Magenta
            foreach ($Pkg in $RemainingPlayback) {
                try {
                    scoop install $Pkg
                } catch {
                    Write-Warning "Could not auto-install '$Pkg' via Scoop (continuing Solus installation)."
                }
            }
        }
    }
} elseif ($Terminal -eq 'none') {
    Write-Host "▸ Playback dependencies already installed; skipping terminal install (-NoTerminal)." -ForegroundColor Magenta
}

# 2. Terminal installation (separated from Solus & playback deps)
Install-TerminalChoice $WantTerminal

# 3. Download prebuilt solus.exe atomically & verify optional SHA256SUMS.txt
if ($DryRun) {
    Write-Host "▸ [dry-run] Would download $AssetUrl -> $TargetExe" -ForegroundColor Magenta
    Add-UserPathEntry $InstallDir
    Write-Host "✓ [dry-run] Solus dry run complete (no changes were made)" -ForegroundColor Green
    return
}

$TmpDir = Join-Path $env:TEMP ("solus-dl-" + [System.Guid]::NewGuid().ToString('N'))
$TmpExe = Join-Path $TmpDir $AssetName

try {
    New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
    Write-Host "▸ Downloading $AssetName..." -ForegroundColor Magenta
    Invoke-WebRequest -Uri $AssetUrl -OutFile $TmpExe -UseBasicParsing
    Unblock-File -Path $TmpExe -ErrorAction SilentlyContinue

    try {
        $SumsText = (Invoke-WebRequest -Uri $SumsUrl -UseBasicParsing -ErrorAction Stop).Content
        $ExpectedLine = ($SumsText -split "`n" | Where-Object { $_ -match "\s+\*?$([regex]::Escape($AssetName))\s*$" } | Select-Object -First 1)
        if ($ExpectedLine) {
            $ExpectedHash = ($ExpectedLine.Trim() -split '\s+')[0].ToUpperInvariant()
            $ActualHash = (Get-FileHash -Path $TmpExe -Algorithm SHA256).Hash.ToUpperInvariant()
            if ($ExpectedHash -and ($ExpectedHash -ne $ActualHash)) {
                throw "SHA256 verification failed for solus.exe (expected $ExpectedHash, got $ActualHash). Existing installation was not modified."
            }
            Write-Host "✓ Verified SHA256 checksum ($($ActualHash.Substring(0, 12))...)" -ForegroundColor Green
        }
    } catch {
        if ($_.Exception.Message -like 'SHA256 verification failed*') { throw }
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    try {
        Move-Item -Path $TmpExe -Destination $TargetExe -Force
    } catch {
        throw "Could not replace $TargetExe. Close any running Solus window and re-run the installer."
    }
} finally {
    Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}

# 4. Add to User PATH & current session PATH so `solus` works immediately
Add-UserPathEntry $InstallDir

Write-Host "✓ Solus installed to $TargetExe" -ForegroundColor Green
switch ($Terminal) {
    'wezterm' { Write-Host "  Open WezTerm and run 'solus' to launch." -ForegroundColor Cyan }
    'rio'     { Write-Host "  Open Rio and run 'solus' to launch." -ForegroundColor Cyan }
    'wt'      { Write-Host "  Open Windows Terminal and run 'solus' to launch." -ForegroundColor Cyan }
    'none'    { Write-Host "  Run 'solus' in your terminal to launch." -ForegroundColor Cyan }
    default   { Write-Host "  Open WezTerm, Rio, or Windows Terminal and run 'solus' to launch." -ForegroundColor Cyan }
}
