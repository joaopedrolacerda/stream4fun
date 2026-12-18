param(
    [ValidateSet('armeabi-v7a', 'arm64-v8a')]
    [string[]] $Abi = @('armeabi-v7a', 'arm64-v8a'),
    [string] $Sdk = $env:ANDROID_HOME
)

$ErrorActionPreference = 'Stop'
if (-not $Sdk) { throw 'Defina ANDROID_HOME ou passe -Sdk com o caminho do Android SDK.' }
$project = Split-Path -Parent $PSScriptRoot
$toolchain = Join-Path $Sdk 'ndk/28.1.13356709/toolchains/llvm/prebuilt/windows-x86_64/bin'
$clang = Join-Path $toolchain 'clang.exe'
$archiver = Join-Path $toolchain 'llvm-ar.exe'
if (-not (Test-Path -LiteralPath $clang)) { throw 'Instale o Android NDK 28.1.13356709.' }
$targets = @{
    'armeabi-v7a' = @('armv7-linux-androideabi', 'armv7a-linux-androideabi23')
    'arm64-v8a' = @('aarch64-linux-android', 'aarch64-linux-android23')
}

foreach ($architecture in $Abi) {
    $rustTarget, $clangTarget = $targets[$architecture]
    $variableTarget = $rustTarget.Replace('-', '_')
    $cargoTarget = $variableTarget.ToUpperInvariant()
    $nativeOutput = Join-Path $project 'target/android-rust'
    $jniOutput = Join-Path $project "target/android-jni/$architecture"
    $environment = @{
        "CC_$variableTarget" = $clang
        "AR_$variableTarget" = $archiver
        "CFLAGS_$variableTarget" = "--target=$clangTarget"
        "CARGO_TARGET_${cargoTarget}_LINKER" = $clang
        "CARGO_TARGET_${cargoTarget}_RUSTFLAGS" = "-C link-arg=--target=$clangTarget"
        'CARGO_PROFILE_RELEASE_STRIP' = 'symbols'
    }
    $previous = @{}
    try {
        foreach ($name in $environment.Keys) {
            $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            [Environment]::SetEnvironmentVariable($name, $environment[$name], 'Process')
        }
        & cargo build --manifest-path (Join-Path $project 'Cargo.toml') --package stream4fun-android --release --target $rustTarget --target-dir $nativeOutput
        if ($LASTEXITCODE -ne 0) { throw "Falha ao compilar o motor Android para $architecture." }
        New-Item -ItemType Directory -Path $jniOutput -Force | Out-Null
        Copy-Item -LiteralPath (Join-Path $nativeOutput "$rustTarget/release/libstream4fun_android.so") -Destination $jniOutput
    } finally {
        foreach ($name in $previous.Keys) {
            [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
        }
    }
}
