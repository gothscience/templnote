param([switch]$NoBuild)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$project = Join-Path $root 'templnote-desktop\Templnote.App\Templnote.App.csproj'
$exe = Join-Path $root 'artifacts\bin\Templnote.App\x64\Debug\net10.0-windows10.0.26100.0\Templnote.App.exe'

if (-not $NoBuild) {
    & 'C:\Program Files\dotnet\dotnet.exe' build $project -c Debug -p:Platform=x64 --nologo
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
if (-not (Test-Path $exe)) {
    Write-Error "Missing $exe - run without -NoBuild first."
    exit 1
}
Start-Process -FilePath $exe
