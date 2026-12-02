# ZirvOS / Zirvium / ZirvUI Build, ESP Image Staging & QEMU Launch Script
param(
    [switch]$Release,
    [switch]$RunQemu,
    [switch]$SyncReadme,
    [string]$Ram = "8G",
    [int]$Smp = 8,
    [int]$VramMb = 128,
    [ValidateSet("std", "virtio", "virtio-gl")]
    [string]$Gpu = "std",
    [ValidateSet("auto", "whpx", "tcg")]
    [string]$Accel = "auto",
    [string]$OvmfCode = "",
    [string]$RustRoot = "D:\Rust"
)

$ErrorActionPreference = "Stop"

if (Test-Path "$RustRoot\.cargo\bin\cargo.exe") {
    $env:RUSTUP_HOME = "$RustRoot\.rustup"
    $env:CARGO_HOME  = "$RustRoot\.cargo"
    $env:PATH        = "$RustRoot\.cargo\bin;$env:PATH"
}

$RepoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$ProfileDir = if ($Release) { "release" } else { "debug" }

function Invoke-CargoBuild {
    param([string]$Pkg, [string]$Target)
    if ($Release) {
        & cargo build -p $Pkg --target $Target --release
    } else {
        & cargo build -p $Pkg --target $Target
    }
    if ($LASTEXITCODE -ne 0) { throw "$Pkg build failed" }
}

Push-Location $RepoRoot
try {
    if (-not (Test-Path (Join-Path $RepoRoot "assets\generated\font_ui_15.bin"))) {
        Write-Host "==> Rasterizing fonts and generic icon assets..." -ForegroundColor Cyan
        & (Join-Path $RepoRoot "scripts\build-assets.ps1")
    }

    Write-Host "==> [1/5] Building zirvos-boot (x86_64-unknown-uefi, 64 TiB 1G/2M paging)..." -ForegroundColor Cyan
    $env:RUSTFLAGS = ""
    Invoke-CargoBuild -Pkg "zirvos-boot" -Target "x86_64-unknown-uefi"

    Write-Host "==> [2/5] Building Zirvium kernel (x86_64-unknown-none, higher-half)..." -ForegroundColor Cyan
    $KernelLinker = Join-Path $RepoRoot "crates\zirvos-kernel\linker.ld"
    $env:RUSTFLAGS = "-C code-model=kernel -C relocation-model=static -C link-arg=-T$KernelLinker"
    Invoke-CargoBuild -Pkg "zirvos-kernel" -Target "x86_64-unknown-none"

    Write-Host "==> [3/5] Building zirvos-init (x86_64-unknown-none, Ring-3 verifier)..." -ForegroundColor Cyan
    $InitLinker = Join-Path $RepoRoot "crates\zirvos-init\linker.ld"
    $env:RUSTFLAGS = "-C relocation-model=static -C link-arg=-T$InitLinker"
    Invoke-CargoBuild -Pkg "zirvos-init" -Target "x86_64-unknown-none"

    Write-Host "==> [4/5] Building ZirvShell fallback terminal (x86_64-unknown-none)..." -ForegroundColor Cyan
    $ShellLinker = Join-Path $RepoRoot "crates\zirv-shell\linker.ld"
    $env:RUSTFLAGS = "-C relocation-model=static -C link-arg=-T$ShellLinker"
    Invoke-CargoBuild -Pkg "zirv-shell" -Target "x86_64-unknown-none"

    Write-Host "==> [5/5] Building ZirvUI default desktop environment (x86_64-unknown-none)..." -ForegroundColor Cyan
    $UiLinker = Join-Path $RepoRoot "crates\zirv-ui\linker.ld"
    $env:RUSTFLAGS = "-C relocation-model=static -C link-arg=-T$UiLinker"
    Invoke-CargoBuild -Pkg "zirv-ui" -Target "x86_64-unknown-none"

    # Stage UEFI EFI System Partition (ESP) directory tree
    $EspDir = Join-Path $RepoRoot "build\esp"
    $BootDir = Join-Path $EspDir "EFI\BOOT"
    $ZirvDir = Join-Path $EspDir "EFI\ZIRVOS"
    New-Item -ItemType Directory -Force -Path $BootDir, $ZirvDir | Out-Null

    Copy-Item "target\x86_64-unknown-uefi\$ProfileDir\zirvos-boot.efi"  (Join-Path $BootDir "BOOTX64.EFI")    -Force
    Copy-Item "target\x86_64-unknown-none\$ProfileDir\zirvium"          (Join-Path $ZirvDir "ZIRVIUM.ELF")    -Force
    Copy-Item "target\x86_64-unknown-none\$ProfileDir\zirvos-init"      (Join-Path $ZirvDir "INIT.ELF")       -Force
    Copy-Item "target\x86_64-unknown-none\$ProfileDir\zirv-shell"       (Join-Path $ZirvDir "ZIRVSHELL.ELF")  -Force
    Copy-Item "target\x86_64-unknown-none\$ProfileDir\zirv-ui"          (Join-Path $ZirvDir "ZIRVUI.ELF")     -Force

    Write-Host ""
    Write-Host "ZirvOS ESP image staged cleanly at: $EspDir" -ForegroundColor Green
    Get-ChildItem -Recurse $EspDir -File | Format-Table Name, Length, FullName -AutoSize

    if ($SyncReadme) {
        Write-Host "==> Syncing README telemetry & animated build card..." -ForegroundColor Cyan
        & (Join-Path $RepoRoot "scripts\sync-readme.ps1") -RustRoot $RustRoot
    }

    if ($RunQemu) {
        $qemu = Get-Command qemu-system-x86_64 -ErrorAction SilentlyContinue
        if (-not $qemu) {
            if (Test-Path "D:\qemu\qemu-system-x86_64.exe") {
                $qemuExe = "D:\qemu\qemu-system-x86_64.exe"
            } elseif (Test-Path "C:\Program Files\qemu\qemu-system-x86_64.exe") {
                $qemuExe = "C:\Program Files\qemu\qemu-system-x86_64.exe"
            } else {
                throw "qemu-system-x86_64 not found."
            }
        } else {
            $qemuExe = $qemu.Source
        }

        if (-not $OvmfCode) {
            $candidates = @(
                "D:\qemu\share\edk2-x86_64-code.fd",
                "C:\Program Files\qemu\share\edk2-x86_64-code.fd",
                (Join-Path $RepoRoot "build\OVMF_CODE.fd")
            )
            foreach ($c in $candidates) {
                if (Test-Path $c) { $OvmfCode = $c; break }
            }
        }
        if (-not $OvmfCode -or -not (Test-Path $OvmfCode)) {
            throw "OVMF UEFI firmware not found. Pass -OvmfCode <path-to-edk2-x86_64-code.fd>."
        }

        # Detect hardware virtualization (WHPX) when -Accel auto, else use multi-threaded TCG with 512 MiB TB cache
        $useWhpx = $false
        if ($Accel -eq "whpx") {
            $useWhpx = $true
        } elseif ($Accel -eq "auto") {
            $accelHelp = & $qemuExe -accel help 2>&1 | Out-String
            if ($accelHelp -match "whpx") {
                # Quick probe to check if Windows Hypervisor Platform is enabled on this host
                $probe = Start-Process -FilePath $qemuExe -ArgumentList "-accel whpx,kernel-irqchip=off -display none -nographic -serial none -monitor none -device isa-debug-exit" -NoNewWindow -PassThru -RedirectStandardError (Join-Path $env:TEMP "zirvos_whpx_probe.err") -ErrorAction SilentlyContinue
                if ($probe) {
                    Start-Sleep -Milliseconds 350
                    if (-not $probe.HasExited) {
                        $useWhpx = $true
                        try { $probe.Kill() } catch {}
                    } else {
                        $errTxt = Get-Content -Raw (Join-Path $env:TEMP "zirvos_whpx_probe.err") -ErrorAction SilentlyContinue
                        if (-not ($errTxt -match "failed|not found|unavailable|WHPX")) { $useWhpx = $true }
                    }
                }
            }
        }

        if ($useWhpx) {
            $accelArg = "whpx,kernel-irqchip=off"
            $cpuArg = "qemu64,+smep,+pdpe1gb"
        } else {
            $accelArg = "tcg,thread=multi,tb-size=512"
            $cpuArg = "qemu64,+smep,+pdpe1gb"
        }

        $gpuArgs = switch ($Gpu) {
            "virtio" { @("-vga", "none", "-device", "virtio-vga") }
            "virtio-gl" { @("-vga", "none", "-device", "virtio-vga-gl", "-display", "sdl,gl=on") }
            default { @("-vga", "std", "-global", "VGA.vgamem_mb=$VramMb") }
        }

        Write-Host "==> Booting ZirvOS (Zirvium Kernel + ZirvFlux + Zirv3D v2.0, GPU=$Gpu, Accel=$accelArg, RAM=$Ram, ${VramMb} MiB VRAM, CPUs=$Smp) in QEMU..." -ForegroundColor Cyan
        $qemuArgs = @(
            "-machine", "q35",
            "-accel", $accelArg,
            "-cpu", $cpuArg,
            "-smp", "$Smp",
            "-m", $Ram
        ) + $gpuArgs + @(
            "-netdev", "user,id=net0",
            "-device", "e1000e,netdev=net0",
            "-device", "intel-hda",
            "-device", "hda-duplex",
            "-device", "virtio-tablet-pci",
            "-serial", "stdio",
            "-drive", "if=pflash,format=raw,readonly=on,file=$OvmfCode",
            "-drive", "format=raw,file=fat:rw:$EspDir"
        )
        & $qemuExe @qemuArgs
    }
}
finally {
    $env:RUSTFLAGS = ""
    Pop-Location
}
