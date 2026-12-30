# Installs an update once the app has quit, and starts it again (install.rs).
param([int]$ProcessId, [string]$Staged, [string]$Bundle)
$ErrorActionPreference = 'Stop'

Wait-Process -Id $ProcessId -Timeout 60 -ErrorAction SilentlyContinue

$old = Join-Path ([IO.Path]::GetDirectoryName($Staged)) 'old'
$root = (Get-Item -LiteralPath $Staged -Force).FullName
$done = @()
try {
    foreach ($file in Get-ChildItem -LiteralPath $root -Recurse -File -Force) {
        $name = $file.FullName.Substring($root.Length + 1)
        $target = Join-Path $Bundle $name
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
        if (Test-Path -LiteralPath $target) {
            $aside = Join-Path $old $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($aside))
            # A file may stay in use for a moment after the process has ended.
            for ($try = 1; ; $try++) {
                try { Move-Item -LiteralPath $target -Destination $aside -Force; break }
                catch { if ($try -ge 20) { throw }; Start-Sleep -Milliseconds 500 }
            }
        }
        $done += $name
        Copy-Item -LiteralPath $file.FullName -Destination $target
    }
} catch {
    # Back to the version that worked.
    foreach ($name in $done) {
        $aside = Join-Path $old $name
        $target = Join-Path $Bundle $name
        if (Test-Path -LiteralPath $aside) { Move-Item -LiteralPath $aside -Destination $target -Force }
        else { Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue }
    }
}
$start = [Diagnostics.ProcessStartInfo]::new((Join-Path $Bundle 'synapse.exe'))
$start.WorkingDirectory = $Bundle
$start.UseShellExecute = $true
[void][Diagnostics.Process]::Start($start)
