<#
.SYNOPSIS
  Flux penceresinin (yalnizca kendi alaninin) ekran goruntusunu PNG olarak kaydeder.
.EXAMPLE
  .\snap.ps1 -Out C:\temp\flux.png
#>
param([Parameter(Mandatory)][string]$Out)

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class FluxWin {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
    [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int attr, out RECT r, int size);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();

    public static IntPtr Find(int pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            int p; GetWindowThreadProcessId(h, out p);
            var s = new StringBuilder(64); GetWindowText(h, s, 64);
            if (p == pid && IsWindowVisible(h) && s.ToString() == "Flux") { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@
[FluxWin]::SetProcessDPIAware() | Out-Null
$proc = Get-Process -Name flux -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { Write-Error "flux calismiyor."; exit 1 }
$h = [FluxWin]::Find($proc.Id)
if ($h -eq [IntPtr]::Zero) { Write-Error "Gorunur Flux penceresi yok."; exit 1 }
$r = New-Object FluxWin+RECT
[FluxWin]::DwmGetWindowAttribute($h, 9, [ref]$r, 16) | Out-Null   # DWMWA_EXTENDED_FRAME_BOUNDS
$w = $r.R - $r.L; $hgt = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hgt
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"{0}x{1} @ ({2},{3}) -> {4}" -f $w, $hgt, $r.L, $r.T, $Out
