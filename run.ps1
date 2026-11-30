param([switch]$NoBuild, [switch]$Release)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$config = if ($Release) { 'Release' } else { 'Debug' }
$project = Join-Path $root 'templnote-desktop\Templnote.App\Templnote.App.csproj'
$exe = Join-Path $root "artifacts\bin\Templnote.App\x64\$config\net10.0-windows10.0.26100.0\Templnote.App.exe"

if (-not $NoBuild) {
    & 'C:\Program Files\dotnet\dotnet.exe' build $project -c $config -p:Platform=x64 --nologo
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
if (-not (Test-Path $exe)) {
    Write-Error "Missing $exe - run without -NoBuild first."
    exit 1
}
Start-Process -FilePath $exe
