# The app's current shortcut as virtual-key codes, read from its settings file.
function Get-HotkeyVks {
  $path = Join-Path $env:APPDATA "com.shadowstt.app\settings.json"
  $h = "ctrl+alt+Space"
  if (Test-Path $path) { $h = (Get-Content $path -Raw | ConvertFrom-Json).hotkey }
  $vks = @()
  foreach ($t in $h.Split("+")) {
    switch -Regex ($t) {
      '^(ctrl|control)$' { $vks += 0x11; break }
      '^alt$'            { $vks += 0x12; break }
      '^shift$'          { $vks += 0x10; break }
      '^(super|meta)$'   { $vks += 0x5B; break }
      '^Space$'          { $vks += 0x20; break }
      '^Key([A-Z])$'     { $vks += [int][char]$Matches[1]; break }
      '^Digit(\d)$'      { $vks += 0x30 + [int]$Matches[1]; break }
      '^F(\d+)$'         { $vks += 0x6F + [int]$Matches[1]; break }
      default            { throw "Test can't press '$t'" }
    }
  }
  ,$vks
}
