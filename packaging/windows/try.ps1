<#
Tries the setup on a real Windows, from installing to removing, with a torrent in between.

    packaging/windows/try.ps1 <setup> <folder for pictures>

It clicks like a person would, so it needs a screen of 1920 x 1080 at 100% and nobody at the mouse.
It also needs Python, for the add-on in the folder try, which shares a film with this computer only.
A computer without a graphics card needs the OpenGL of Mesa, in the folder that MESA names.
#>
param(
    [Parameter(Mandatory)] [string] $Setup,
    [Parameter(Mandatory)] [string] $Pictures
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace Try -Name User32 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window, [In, Out] int[] point);
[DllImport("user32.dll")] public static extern void mouse_event(uint what, int x, int y, uint data, UIntPtr more);
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint what);
'@

$folder = "$env:LOCALAPPDATA\Programs\sonion"
$program = "$folder\sonion.exe"
$downloads = "$env:LOCALAPPDATA\sonion"
$settings = "$env:APPDATA\sonion\config"
# Where that was up to version 0.1.2.
$former = "$env:APPDATA\RuStreamio\config"
$places = @(
    "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\sonion.lnk"
    "$([Environment]::GetFolderPath('Desktop'))\sonion.lnk"
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\sonion'
)
$Setup = (Resolve-Path $Setup).Path
$Pictures = (New-Item $Pictures -ItemType Directory -Force).FullName

function Expect([string] $What, [int] $Seconds, [scriptblock] $Test) {
    $until = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Test)) {
        if ((Get-Date) -gt $until) { throw "This did not happen: $What" }
        Start-Sleep -Milliseconds 200
    }
    Write-Host "ok  $What"
}

function Save-Picture([string] $Name) {
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
    $canvas = [System.Drawing.Graphics]::FromImage($picture)
    $canvas.CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
    $picture.Save("$Pictures\$Name.png")
}

# Also of a file that a program still writes to, which Get-FileHash alone refuses.
function Get-Sum([string] $Path) {
    $file = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
    try { (Get-FileHash -InputStream $file).Hash } finally { $file.Dispose() }
}

# In the window as it opens, 1280 x 800.
function Click([int] $X, [int] $Y) {
    $at = [int[]] ($X, $Y)
    [void] [Try.User32]::ClientToScreen($app.MainWindowHandle, $at)
    [System.Windows.Forms.Cursor]::Position = [System.Drawing.Point]::new($at[0], $at[1])
    Start-Sleep -Milliseconds 200
    [Try.User32]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 80
    [Try.User32]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 1500
}

$server = Start-Process python "`"$PSScriptRoot\try\serve.py`"" -NoNewWindow -PassThru
try {
    $run = Start-Process $Setup /S -Wait -PassThru
    Expect 'the setup installs without a word' 0 { $run.ExitCode -eq 0 -and (Test-Path $program) }
    Expect 'Windows knows where to find it' 0 { ($places | Test-Path) -notcontains $false }
    $said = (& $program --version | Out-String).Trim()
    Expect ("the program runs: '$said', exit code 0x{0:x}" -f $LASTEXITCODE) 0 { $said -like 'sonion *' }

    if ($env:MESA) {
        Copy-Item "$env:MESA\opengl32.dll" $folder
        # First, because other programs bring their own versions of the libraries it needs.
        $env:PATH = "$env:MESA;$env:PATH"
        $env:GALLIUM_DRIVER = 'llvmpipe'
    }
    # As if Czech subtitles had been picked in an earlier film, and before the program got its name.
    New-Item $former -ItemType Directory -Force | Out-Null
    Set-Content "$former\settings.json" '{ "subtitle_language": "cs" }'

    $app = Start-Process $program stremio://127.0.0.1:7700/manifest.json -PassThru
    Expect 'the window opens' 60 { $app.Refresh(); $app.MainWindowTitle -eq 'sonion' }
    Expect 'the settings came along' 0 { (Get-Content "$settings\settings.json" -Raw) -like '*"cs"*' }
    # Above everything else, where it stays.
    [void] [Try.User32]::SetWindowPos($app.MainWindowHandle, [IntPtr] (-1), 0, 0, 0, 0, 3)
    Start-Sleep 5
    Save-Picture 1-link
    # Add, then Movies, its list called Test, the only film in there, and Play.
    Click 641 172
    Save-Picture 2-added
    Click 267 42
    Click 320 110
    Click 122 270
    Save-Picture 3-film
    Click 85 531
    Expect 'the film plays' 30 { (Get-Content "$downloads\cache\log.txt" -Raw) -like '*decodes the picture*' }
    Expect 'all of it arrives' 10 {
        $film = Get-ChildItem "$downloads\cache\torrents\*\A.test.film.360p.mkv"
        $film -and (Get-Sum $film.FullName) -eq (Get-Sum "$PSScriptRoot\try\film.mkv")
    }
    Get-Content "$downloads\cache\log.txt"
    Start-Sleep 6
    Save-Picture 4-playing
    [System.Windows.Forms.SendKeys]::SendWait(' ')
    Start-Sleep 1
    Save-Picture 5-paused

    $run = Start-Process $Setup /S -Wait -PassThru
    Expect 'a newer setup closes it and replaces it' 5 { $run.ExitCode -eq 0 -and $app.HasExited }
    Expect 'it knows how far the film got' 0 {
        (Get-Content "$settings\history.json" -Raw) -match '"position": *(\d+)' -and [int] $Matches[1] -ge 3
    }

    Remove-Item "$folder\opengl32.dll" -ErrorAction Ignore
    Start-Process "$folder\uninstall.exe" /S -Wait
    Expect 'nothing stays behind' 20 { (@($folder, $downloads) + $places | Test-Path) -notcontains $true }
    Expect 'but the library does' 0 { Test-Path "$settings\addons.json" }
} catch {
    Save-Picture failed
    Get-Content "$downloads\cache\log.txt" -ErrorAction Ignore | Select-Object -Last 40
    throw
} finally {
    Stop-Process $server -ErrorAction Ignore
}
