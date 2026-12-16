param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'

# Run on a disposable CI account. A non-default path proves NSIS finds the
# legacy install record instead of creating another copy at the default path.
$install = Join-Path $env:RUNNER_TEMP 'thencee-install-fixture'
$legacyRecord = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Orka'
$newRecord = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Thencee'
$state = Join-Path $env:LOCALAPPDATA 'com.orka.v1\installer-test'
$startMenu = [Environment]::GetFolderPath('Programs')
$desktop = [Environment]::GetFolderPath('Desktop')
$shell = New-Object -ComObject WScript.Shell

function Run-Installer([string]$Arguments) {
    $process = Start-Process -FilePath $Installer -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Installer returned $($process.ExitCode)" }
}

function Assert-Install {
    $entry = Get-ItemProperty $legacyRecord
    if ($entry.DisplayName -ne 'Thencee' -or $entry.InstallLocation.Trim('"') -ne $install) {
        throw 'The installed product name or location was wrong'
    }
    if (Test-Path $newRecord) { throw 'Installer created a duplicate uninstall record' }
    $binary = Join-Path $install $entry.MainBinaryName
    if ((Get-Item $binary).VersionInfo.ProductName -ne 'Thencee') {
        throw 'The app executable is missing its Thencee product name'
    }
    foreach ($directory in @($startMenu, $desktop)) {
        $shortcut = Join-Path $directory 'Thencee.lnk'
        if (!(Test-Path $shortcut) -or $shell.CreateShortcut($shortcut).TargetPath -ne $binary) {
            throw "Could not find the Thencee shortcut to $binary in $directory"
        }
        if (Test-Path (Join-Path $directory 'Orka.lnk')) { throw "Legacy shortcut remains in $directory" }
    }
}

Run-Installer "/S /D=$install"
Assert-Install

Set-ItemProperty $legacyRecord DisplayName Orka
foreach ($directory in @($startMenu, $desktop)) {
    Rename-Item (Join-Path $directory 'Thencee.lnk') 'Orka.lnk'
}
New-Item -ItemType Directory -Path (Split-Path $state) -Force | Out-Null
Set-Content -Path $state -Value 'existing settings'

Run-Installer '/S /UPDATE'
Assert-Install
if ((Get-Content $state) -ne 'existing settings') { throw 'Update did not preserve app data' }
