param([Parameter(Mandatory)][string]$Program, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
$output = [IO.Path]::GetTempFileName()
$process = Start-Process -FilePath $Program -ArgumentList '--version' -RedirectStandardOutput $output -PassThru
$null = $process.Handle
if (-not $process.WaitForExit(60000)) {
  $process.Kill()
  throw "$Program did not finish in a minute"
}
$text = "$(Get-Content -LiteralPath $output -Raw)".Trim()
if ($process.ExitCode -ne 0 -or $text -ne "Aster $Version") { throw "$Program ended with code $($process.ExitCode) and '$text' instead of 'Aster $Version'" }
