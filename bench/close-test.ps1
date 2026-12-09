# Tests the X on the bar: start a dictation in a test box, click the X, and check that
# the bar hides, nothing is pasted, and the test box keeps keyboard focus.
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class K {
 [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
 [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern IntPtr FindWindow(string c, string t);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
}
"@
. "$PSScriptRoot\hotkey.ps1"
$vks = Get-HotkeyVks
function Down { foreach ($v in $vks) { [K]::keybd_event([byte]$v,0,0,[UIntPtr]::Zero) } }
function Up { for ($i = $vks.Count - 1; $i -ge 0; $i--) { [K]::keybd_event([byte]$vks[$i],0,2,[UIntPtr]::Zero) } }
function Pump($ms) { $end = (Get-Date).AddMilliseconds($ms); while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 20 } }

$form = New-Object System.Windows.Forms.Form -Property @{ Text = "ShadowSTT close test"; Width = 600; Height = 200; StartPosition = "CenterScreen" }
$box = New-Object System.Windows.Forms.TextBox -Property @{ Multiline = $true; Dock = "Fill" }
$form.Controls.Add($box); $form.Show(); Pump 400
[K]::SetForegroundWindow($form.Handle) | Out-Null; $box.Focus() | Out-Null; Pump 400

Down
Pump 1200
$bar = [K]::FindWindow([NullString]::Value, "ShadowSTT bar")
$shownWhileHolding = [K]::IsWindowVisible($bar)
# Safety: never click the screen unless our bar is really there.
if ($bar -eq [IntPtr]::Zero -or -not $shownWhileHolding) { Up; $form.Close(); "Bar did not appear; no click made."; return }
$r = New-Object RECT; [K]::GetWindowRect($bar, [ref]$r) | Out-Null
# Scale from the window's reported width (560 logical px), which works whether or not
# Windows is virtualizing coordinates for this script.
$s = ($r.R - $r.L) / 560.0
# X button: right edge minus pill margin (8) + padding (18) + half the button (12); top row centre.
$x = [int]($r.R - (8 + 18 + 12) * $s); $y = [int]($r.B - (8 + 1 + 14 + 24 + 6 + 12) * $s)
[K]::SetCursorPos($x, $y) | Out-Null; Pump 150
[K]::mouse_event(2,0,0,0,[UIntPtr]::Zero); [K]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
Pump 300
Up
Pump 2500
"Bar shown while holding : $shownWhileHolding"
"Bar hidden after X      : " + (-not [K]::IsWindowVisible($bar))
"Test box kept focus     : " + ([K]::GetForegroundWindow() -eq $form.Handle)
"Nothing pasted          : " + ($box.Text.Length -eq 0)
"Clicked at              : $x,$y (bar $($r.L),$($r.T)-$($r.R),$($r.B), scale $s)"
$form.Close()
