param([switch]$Release)

$ErrorActionPreference = 'Stop'
$dotnet = 'C:\Program Files\dotnet\dotnet.exe'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$config = if ($Release) { 'Release' } else { 'Debug' }

& $dotnet build (Join-Path $root 'Templnote.slnx') -c $config --nologo
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

& $dotnet test (Join-Path $root 'Templnote.slnx') -c $config --nologo --no-build
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# The WinUI app is not part of the default solution configuration (it needs
# the x64 Windows App SDK toolchain).
& $dotnet build (Join-Path $root 'templnote-desktop\Templnote.App\Templnote.App.csproj') `
    -c $config -p:Platform=x64 --nologo
exit $LASTEXITCODE
