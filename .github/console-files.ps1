param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$version = '1.25.261109001'
$package = 'microsoft.windows.console.conpty'
$files = [ordered]@{
  'runtimes/win-x64/native/conpty.dll' = 'e971856f89748dc3b458125e9afdd79b5e9574a7c937676116d3cbbd3b71f492'
  'build/native/runtimes/x64/OpenConsole.exe' = 'b17e48b07ef153b420f0a6e178bacd31fb4c3390e21ae746586213fc0719a775'
}
$work = Join-Path $env:RUNNER_TEMP "$package.$version"
$archive = "$work.zip"
Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/$package/$version/$package.$version.nupkg" -OutFile $archive -UseBasicParsing
Expand-Archive -LiteralPath $archive -DestinationPath $work -Force
foreach ($file in $files.Keys) {
  $actual = (Get-FileHash -LiteralPath (Join-Path $work $file) -Algorithm SHA256).Hash
  if ($actual -ne $files[$file]) { throw "$package ${version}: $file has SHA-256 $actual instead of $($files[$file])" }
}
New-Item -ItemType Directory -Force $Destination | Out-Null
foreach ($file in $files.Keys) { Copy-Item -LiteralPath (Join-Path $work $file) -Destination $Destination }
