# Build script for Tether Guest Agent (compiles Java -> classes -> DEX jar runnable via app_process)
$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$SrcDir = Join-Path $Root "src"
$BuildDir = Join-Path $Root "build"
$ClassesDir = Join-Path $BuildDir "classes"
$OutJar = Join-Path $BuildDir "tether-guest-agent.jar"

# Discover Android SDK
$SdkRoot = $env:ANDROID_HOME
if (-not $SdkRoot) { $SdkRoot = $env:ANDROID_SDK_ROOT }
if (-not $SdkRoot) { $SdkRoot = Join-Path $env:LOCALAPPDATA "Android\Sdk" }
if (-not (Test-Path $SdkRoot)) {
    throw "Android SDK not found. Set ANDROID_HOME or install SDK at $SdkRoot"
}

$BuildTools = Get-ChildItem (Join-Path $SdkRoot "build-tools") -Directory | Sort-Object Name -Descending | Select-Object -First 1
$Platform = Get-ChildItem (Join-Path $SdkRoot "platforms") -Directory | Where-Object { Test-Path (Join-Path $_.FullName "android.jar") } | Sort-Object Name -Descending | Select-Object -First 1
if (-not $BuildTools -or -not $Platform) {
    throw "Missing build-tools or platforms\android-* in $SdkRoot"
}

$AndroidJar = Join-Path $Platform.FullName "android.jar"
$D8Bat = Join-Path $BuildTools.FullName "d8.bat"

# Discover javac
$Javac = $null
if ($env:JAVA_HOME -and (Test-Path (Join-Path $env:JAVA_HOME "bin\javac.exe"))) {
    $Javac = Join-Path $env:JAVA_HOME "bin\javac.exe"
} else {
    $cmd = Get-Command javac -ErrorAction SilentlyContinue
    if ($cmd) { $Javac = $cmd.Source }
}
if (-not $Javac) {
    throw "javac.exe not found. Set JAVA_HOME or add JDK bin to PATH."
}

Write-Host "Using javac:       $Javac"
Write-Host "Using android.jar: $AndroidJar"
Write-Host "Using d8:          $D8Bat"

if (Test-Path $BuildDir) {
    Remove-Item -Recurse -Force $BuildDir
}
New-Item -ItemType Directory -Force -Path $ClassesDir | Out-Null

$JavaFiles = Get-ChildItem -Path $SrcDir -Filter "*.java" -Recurse | Select-Object -ExpandProperty FullName
if (-not $JavaFiles) {
    throw "No .java source files found in $SrcDir"
}

& $Javac --release 8 -classpath $AndroidJar -d $ClassesDir @JavaFiles
if ($LASTEXITCODE -ne 0) {
    throw "javac failed with exit code $LASTEXITCODE"
}

$ClassFiles = Get-ChildItem -Path $ClassesDir -Filter "*.class" -Recurse | Select-Object -ExpandProperty FullName
& $D8Bat --lib $AndroidJar --min-api 26 --output $OutJar @ClassFiles
if ($LASTEXITCODE -ne 0) {
    throw "d8 failed with exit code $LASTEXITCODE"
}

Write-Host "Built Tether Guest Agent successfully: $OutJar"
