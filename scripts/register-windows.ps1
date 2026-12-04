param(
    [Parameter(Mandatory=$true)][string]$Workspace,
    [Parameter(Mandatory=$true)][string]$Executable
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $Workspace).Path
$exe = (Resolve-Path -LiteralPath $Executable).Path
$bin = Split-Path -Parent $exe
[IO.File]::WriteAllText((Join-Path $bin 'workspace.txt'), $root, [Text.UTF8Encoding]::new($false))
$iconSource = Join-Path $root 'assets/music-tools.ico'
$iconHash = (Get-FileHash -LiteralPath $iconSource -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant()
# Explorer caches shortcut icons by resource path, which is otherwise unchanged on upgrade.
$icon = Join-Path $bin "Partlantern-$iconHash.ico"
if (!(Test-Path -LiteralPath $icon)) {
    Copy-Item -LiteralPath $iconSource -Destination $icon
}

$shell = New-Object -ComObject WScript.Shell
$programs = [Environment]::GetFolderPath('Programs')
$startLink = Join-Path $programs 'Partlantern.lnk'
$pinned = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar'

function Set-PartlanternShortcut([string]$Path) {
    $link = $shell.CreateShortcut($Path)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $root
    $link.Description = 'Partlantern'
    $link.IconLocation = "$icon,0"
    $link.Save()
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PartlanternShell {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    public static extern void SHChangeNotify(int eventId, uint flags, string path, IntPtr unused);
}
'@

Set-PartlanternShortcut $startLink
foreach ($entry in Get-ChildItem -LiteralPath $pinned -Filter '*.lnk' -File -ErrorAction SilentlyContinue) {
    $shortcut = $shell.CreateShortcut($entry.FullName)
    if ($shortcut.TargetPath -ieq $exe -and -not $shortcut.Arguments) {
        Set-PartlanternShortcut $entry.FullName
        [PartlanternShell]::SHChangeNotify(0x2000, 5, $entry.FullName, [IntPtr]::Zero)
    }
}
[PartlanternShell]::SHChangeNotify(0x2000, 5, $startLink, [IntPtr]::Zero)
