# End-to-end test: opens a throwaway text box, holds Ctrl+Alt+Space for as long as the
# test clip lasts, lets go, and prints what got pasted into the box.
# Start the app with SHADOWSTT_FAKE_MIC set to the same WAV: it reads the file instead of
# the microphone. (Playing the clip through the speakers doesn't work: the laptop mic
# cancels speaker sound as echo.)
param([string]$Wav = "$PSScriptRoot\test-en.wav")
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class K { [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h); }
"@
. "$PSScriptRoot\hotkey.ps1"
$vks = Get-HotkeyVks
function Down { foreach ($v in $vks) { [K]::keybd_event([byte]$v,0,0,[UIntPtr]::Zero) } }
function Up { for ($i = $vks.Count - 1; $i -ge 0; $i--) { [K]::keybd_event([byte]$vks[$i],0,2,[UIntPtr]::Zero) } }
function Pump($ms) { $end = (Get-Date).AddMilliseconds($ms); while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 20 } }

$form = New-Object System.Windows.Forms.Form -Property @{ Text = "ShadowSTT test box"; Width = 700; Height = 220; TopMost = $true; StartPosition = "CenterScreen" }
$box = New-Object System.Windows.Forms.TextBox -Property @{ Multiline = $true; Dock = "Fill"; Font = New-Object System.Drawing.Font("Segoe UI", 12) }
$form.Controls.Add($box); $form.Show(); Pump 500
[K]::SetForegroundWindow($form.Handle) | Out-Null; $box.Focus() | Out-Null; Pump 500

$clipBefore = [System.Windows.Forms.Clipboard]::GetText()
Down
try { Pump ([int]((Get-Item $Wav).Length / 32) + 300) }
finally { Up }
$released = Get-Date
while ($box.Text.Length -eq 0 -and ((Get-Date) - $released).TotalSeconds -lt 10) { Pump 50 }
$pasteMs = ((Get-Date) - $released).TotalMilliseconds
Pump 800
"Pasted text   : " + $box.Text
"Paste arrived : {0:N0} ms after letting go" -f $pasteMs
"Clipboard kept: " + ([System.Windows.Forms.Clipboard]::GetText() -eq $clipBefore)
$form.Close()
