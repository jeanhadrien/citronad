<#
.SYNOPSIS
  Create a git worktree whose target/ starts from a base checkout's build, through NTFS hardlinks.

.DESCRIPTION
  1. `git worktree add` (skipped with -SeedOnly).
  2. Source files whose content equals the base's get the base's mtime, so Cargo sees them
     exactly as fresh as the base does. Files that differ keep git's "now" mtime: their crates rebuild.
  3. Each chosen target/<dir> of the base is rebuilt in the new worktree as
       - hardlinks for compiler/linker outputs (rlib, rmeta, dll, exe, pdb, lib, incremental data):
         rustc, rust-lld and Cargo always replace these with a new file (temp + rename, or
         delete + link), never write into them, so the base's copy is never touched;
       - real copies for everything Cargo or build scripts may rewrite in place (fingerprints,
         dep-info, build-script run records, OUT_DIRs, lock files). They are small (~0.1 GB).
  4. Units whose records point into the base checkout by absolute path (a crate using
     env!("CARGO_MANIFEST_DIR"), include_str! outside its package, a build script watching the
     base's .git) lose their fingerprint, so Cargo rebuilds them for the new path.

  Space: hardlinked files are shared, not duplicated. The worktree only owns the copies and
  whatever it rebuilds later. Deleting the worktree (or its target/) only drops its links.

.PARAMETER Path      New worktree folder (e.g. C:\dev\citronad-foo).
.PARAMETER Branch    Branch to create (-b) from -From, or to check out if it already exists.
.PARAMETER From      Commit-ish to start a new branch from (default: the base's HEAD).
.PARAMETER Base      Checkout whose target/ seeds the new one (default: the main checkout, not a worktree).
.PARAMETER Dirs      target/ sub-folders to seed (default: dyn, debug, release; missing ones are skipped).
.PARAMETER SeedOnly  Don't create the worktree: (re)seed an existing one. Its target/<dir> must not exist
                     (delete it first to refresh a seed: Remove-Item <wt>\target\dyn -Recurse -Force).

  Windows and NTFS only (CreateHardLink). Never hardlink a target/ by hand: Cargo rewrites
  fingerprints and dep-info in place, which would corrupt the base through a shared link.

.EXAMPLE
  just worktree C:\dev\citronad-foo feat/foo
  ./scripts/new-worktree.ps1 C:\dev\citronad-foo -Branch feat/foo
  ./scripts/new-worktree.ps1 C:\dev\citronad-foo -SeedOnly -Dirs dyn
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)] [string] $Path,
    [string] $Branch,
    [string] $From = 'HEAD',
    [string] $Base,
    [string[]] $Dirs = @('dyn', 'debug', 'release'),
    [switch] $SeedOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Dirs = @($Dirs | ForEach-Object { $_ -split ',' } | Where-Object { $_ })   # `-File` passes 'a,b' as one string
# The main checkout by default, wherever this runs: a seed of a seed rebuilds most dependencies
# (units the middle tree rebuilt have new fingerprints).
if (-not $Base) { $Base = ((git worktree list --porcelain) -match '^worktree ' | Select-Object -First 1).Substring(9) }
$Base = (Resolve-Path $Base).Path.TrimEnd('\')
$clock = [Diagnostics.Stopwatch]::StartNew()

Add-Type -Namespace SeedTarget -Name Native -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern bool CreateHardLink(string lpFileName, string lpExistingFileName, IntPtr lpSecurityAttributes);
'@

# --- refuse while a cargo build runs in the base (its target would be half-written) ---------------
function Assert-Idle([string] $dir) {
    foreach ($lock in Get-ChildItem $dir -Recurse -Depth 2 -Force -File -Filter '.cargo*lock' -ErrorAction SilentlyContinue) {
        try {
            $fs = [IO.File]::Open($lock.FullName, 'Open', 'ReadWrite', 'ReadWrite')
            try { $fs.Lock(0, 1); $fs.Unlock(0, 1) } finally { $fs.Dispose() }
        } catch {
            throw "A cargo build (rust-analyzer, another terminal...) holds $($lock.FullName). Seed between builds."
        }
    }
}

# --- 1. worktree ----------------------------------------------------------------------------------
if (-not $SeedOnly) {
    if ($Branch -and (git -C $Base branch --list $Branch)) {
        git -C $Base worktree add $Path $Branch
    } elseif ($Branch) {
        git -C $Base worktree add -b $Branch $Path $From
    } else {
        git -C $Base worktree add --detach $Path $From
    }
    if ($LASTEXITCODE) { throw 'git worktree add failed' }
}
$Path = (Resolve-Path $Path).Path.TrimEnd('\')

# --- 2. mtimes: same content as the base => same mtime as the base -------------------------------
$head = git -C $Path rev-parse HEAD
# Paths where the base's working tree differs from the new worktree's commit (committed or not).
$differ = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($p in ((git -C $Base diff --no-renames --name-only -z $head) -split "`0")) { if ($p) { [void]$differ.Add($p) } }
# Code that bakes its checkout's absolute path in at compile time. Cargo does not track
# CARGO_MANIFEST_DIR (rust-lang/cargo#8693), so these files keep git's "now" mtime: their crates
# rebuild and point at the new worktree, not at the base (the workbench would save into the base).
$bakesPath = [regex]'env!\s*\(\s*"CARGO_MANIFEST_DIR"|embedded_asset!|embedded_path!'
$mirrored = 0; $forced = @()
foreach ($p in ((git -C $Path ls-files -z) -split "`0")) {
    if (-not $p -or $differ.Contains($p)) { continue }
    $src = Join-Path $Base $p
    $dst = Join-Path $Path $p
    if ($p -like '*.rs' -and [IO.File]::Exists($dst) -and $bakesPath.IsMatch([IO.File]::ReadAllText($dst))) {
        $forced += $p; continue
    }
    if ([IO.File]::Exists($src) -and [IO.File]::Exists($dst)) {
        [IO.File]::SetLastWriteTimeUtc($dst, [IO.File]::GetLastWriteTimeUtc($src))
        $mirrored++
    }
}
Write-Host ("mtimes: {0} files take the base's mtime, {1} differ, {2} bake their path in and will rebuild ({3:n1} s)" -f $mirrored, $differ.Count, $forced.Count, $clock.Elapsed.TotalSeconds)
$forced | ForEach-Object { Write-Verbose "  rebuild (bakes its path): $_" }

# --- 3. target/ -----------------------------------------------------------------------------------
$linkExt = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
'.rlib', '.rmeta', '.dll', '.exe', '.pdb', '.lib', '.exp', '.a', '.so', '.dylib', '.wasm' | ForEach-Object { [void]$linkExt.Add($_) }

function Test-Linkable([string] $rel) {
    $parts = $rel.Split('\')
    $name = $parts[-1]
    if ($name -like '*.lock' -or $name -like '.cargo*lock') { return $false }
    if ($parts -contains 'incremental') { return $true }          # rustc writes a new session dir each time
    $i = [Array]::IndexOf($parts, 'build')
    if ($i -ge 0 -and $parts.Length -gt $i + 3) {
        if ($parts[$i + 3] -ne 'out') { return $false }             # fingerprint/, run/: Cargo rewrites them
        $unit = [string]::Join('\', $parts[0..($i + 2)])
        if ($script:outDirUnits.Contains($unit)) { return $false }  # OUT_DIR: build scripts write in place
    }
    return $linkExt.Contains([IO.Path]::GetExtension($name))       # uplifted or out/ artifacts
}

$baseGitDir = (Resolve-Path (git -C $Base rev-parse --absolute-git-dir)).Path
# A path inside the base, either slash, not a sibling folder (`C:\dev\repo` vs `C:\dev\repo-feature`).
$intoBase = [regex]('(?i)(' + ((@($Base, $baseGitDir) | ForEach-Object {
                [regex]::Escape($_).Replace('\\', '[\\/]') }) -join '|') + ')(?![\w.-])')
$stats = [ordered]@{ linked = 0; copied = 0; copiedBytes = 0L; invalidated = 0 }

foreach ($dir in $Dirs) {
    $src = Join-Path $Base "target\$dir"
    if (-not (Test-Path $src)) { Write-Host "target\$dir`: not in the base, skipped"; continue }
    $dst = Join-Path $Path "target\$dir"
    if (Test-Path $dst) { throw "$dst exists: delete it first to reseed" }
    Assert-Idle $src
    $stage = "$dst.seeding"
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }

    # Units with a run/ folder are build-script runs: their out/ is an OUT_DIR.
    $script:outDirUnits = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($run in [IO.Directory]::EnumerateDirectories($src, 'run', 'AllDirectories')) {
        [void]$script:outDirUnits.Add([IO.Path]::GetRelativePath($src, [IO.Path]::GetDirectoryName($run)))
    }
    foreach ($d in [IO.Directory]::EnumerateDirectories($src, '*', 'AllDirectories')) {
        [void][IO.Directory]::CreateDirectory((Join-Path $stage ([IO.Path]::GetRelativePath($src, $d))))
    }
    [void][IO.Directory]::CreateDirectory($stage)
    foreach ($f in [IO.Directory]::EnumerateFiles($src, '*', 'AllDirectories')) {
        $rel = [IO.Path]::GetRelativePath($src, $f)
        $name = [IO.Path]::GetFileName($rel)
        if ($name -like '.cargo*lock') { continue }                  # each tree takes its own build lock
        $to = Join-Path $stage $rel
        if (Test-Linkable $rel) {
            if (-not [SeedTarget.Native]::CreateHardLink("\\?\$to", "\\?\$f", [IntPtr]::Zero)) {
                throw "hardlink failed ($([Runtime.InteropServices.Marshal]::GetLastWin32Error())): $f"
            }
            $stats.linked++
        } else {
            [IO.File]::Copy($f, $to)                                 # keeps the mtime
            $stats.copied++
            $stats.copiedBytes += (New-Object IO.FileInfo $to).Length
        }
    }

    # --- 4. drop the fingerprint of units that recorded a path inside the base ---------------------
    # dep-* = Cargo's dep-info (sources and env vars a crate read); run/stdout = a build script's directives.
    $records = @([IO.Directory]::EnumerateFiles($stage, 'dep-*', 'AllDirectories') |
            Where-Object { [IO.Path]::GetFileName([IO.Path]::GetDirectoryName($_)) -eq 'fingerprint' }) +
        @([IO.Directory]::EnumerateFiles($stage, 'stdout', 'AllDirectories') |
            Where-Object { [IO.Path]::GetFileName([IO.Path]::GetDirectoryName($_)) -eq 'run' })
    $baseTarget = [regex]('(?i)' + [regex]::Escape("$Base\target").Replace('\\', '[\\/]'))
    foreach ($r in $records) {
        $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($r))
        if ([IO.Path]::GetFileName($r) -eq 'stdout') {
            # Paths into the base's target/ (a dependency's OUT_DIR, `cargo:include=`): same files
            # exist in the new tree, so point there. Cargo itself rewrites the unit's own OUT_DIR.
            $moved = $baseTarget.Replace($text, ("$Path\target").Replace('$', '$$'))
            if ($moved -ne $text) {
                $mtime = [IO.File]::GetLastWriteTimeUtc($r)    # Cargo compares watched files against it
                [IO.File]::WriteAllBytes($r, [Text.Encoding]::Latin1.GetBytes($moved))
                [IO.File]::SetLastWriteTimeUtc($r, $mtime)
            }
            # Only directives count (cc/cmake also print diagnostics such as PATH = ...).
            $text = [string]::Join("`n", @($moved -split "`n" | Where-Object { $_ -like 'cargo:*' -and $_ -notlike 'cargo:*warning=*' }))
        }
        if ($intoBase.IsMatch($text)) {
            $fp = Join-Path ([IO.Path]::GetDirectoryName([IO.Path]::GetDirectoryName($r))) 'fingerprint'
            if (Test-Path $fp) { Remove-Item $fp -Recurse -Force; $stats.invalidated++ }
        }
    }
    Rename-Item $stage ([IO.Path]::GetFileName($dst))
    Write-Host ("target\{0}: seeded ({1:n1} s)" -f $dir, $clock.Elapsed.TotalSeconds)
}
Write-Host ("done in {0:n1} s: {1} hardlinks, {2} copies ({3:n0} MB of real new data), {4} units invalidated (absolute paths into the base)" -f `
        $clock.Elapsed.TotalSeconds, $stats.linked, $stats.copied, ($stats.copiedBytes / 1MB), $stats.invalidated)
