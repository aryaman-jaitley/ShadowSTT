# Starts the app in development mode (hot reload for the screens).
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location -Path (Join-Path $PSScriptRoot "app")
npm run tauri dev
