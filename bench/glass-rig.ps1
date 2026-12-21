<#
  Glass measurement rig (M8 glass). Opens TWO windows of our own build: an opaque test wallpaper window
  (`--faux-bg`) and, on top of it, a Spyglass window with the system backdrop under test, then copies the
  pixels of the Spyglass window's rectangle to a PNG. Only our own windows are involved (both are made
  topmost so nothing else can overlap); look at the picture before keeping it.
    powershell -File bench\glass-rig.ps1 -Kind acrylic -Wall busy -Out file.png [-Extra '--glass-strength strong']
#>
param([string]$Kind='acrylic',[string]$Wall='busy',[string]$Out,[string]$Extra='',[string]$Exe="$PSScriptRoot\..\target\release\spyglass-gui.exe")
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;using System.Runtime.InteropServices;
public class GR{[DllImport("user32.dll")]public static extern bool GetWindowRect(IntPtr h,out RECT r);
[DllImport("user32.dll")]public static extern bool SetWindowPos(IntPtr h,IntPtr after,int x,int y,int cx,int cy,uint f);
[StructLayout(LayoutKind.Sequential)]public struct RECT{public int L,T,R,B;}}
"@
$Exe=(Resolve-Path $Exe).Path
function Top($p){ $p.Refresh(); [GR]::SetWindowPos($p.MainWindowHandle,[IntPtr](-1),0,0,0,0,0x13)|Out-Null }
$bg=Start-Process $Exe -ArgumentList '--demo','--no-settings','--faux-bg',$Wall,'--wallpaper-only','--window-size','2000x1100','--window-pos','100,60' -PassThru
Start-Sleep 3; Top $bg
$args2=@('--demo','--no-settings','--backdrop',$Kind,'--window-size','1280x760','--window-pos','300,200')+@($Extra -split ' ' | ? {$_})
$fg=Start-Process $Exe -ArgumentList $args2 -PassThru
Start-Sleep 5; Top $bg; Top $fg; Start-Sleep 2
$r=New-Object GR+RECT; [GR]::GetWindowRect($fg.MainWindowHandle,[ref]$r)|Out-Null
$w=$r.R-$r.L;$h=$r.B-$r.T
# Windows 11 windows have an invisible 8 px resize border left, right and bottom: what shows there is
# whatever is behind the window (possibly another app), so it is cropped away before saving.
$b=8; $cw=$w-2*$b; $ch=$h-$b
$bmp=New-Object Drawing.Bitmap $cw,$ch; $g=[Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($r.L+$b,$r.T,0,0,$bmp.Size); $bmp.Save($Out)
Stop-Process -Id $fg.Id,$bg.Id -Force
"saved $Out ${cw}x$ch"
