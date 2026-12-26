function Copy-DependencyLicenses {
    param(
        [Parameter(Mandatory)] [psobject] $Metadata,
        [Parameter(Mandatory)] [string] $Destination,
        [Parameter(Mandatory)] [string] $ProjectLicense
    )

    foreach ($package in $Metadata.packages) {
        $folder = Join-Path $Destination "$($package.name)-$($package.version)"
        New-Item -Path $folder -ItemType Directory -Force | Out-Null
        $root = Split-Path $package.manifest_path -Parent
        if ($package.name -eq 'pcre2-sys') {
            $nativeLicense = Join-Path $PSScriptRoot '../crates/texzi-search/PCRE2-LICENCE.md'
            Copy-Item -LiteralPath $nativeLicense -Destination (Join-Path $folder 'PCRE2-10.46-LICENCE.md')
            Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../crates/texzi-search/SLJIT-LICENSE') -Destination $folder
        }
        if ($package.license_file) {
            Copy-Item -LiteralPath (Join-Path $root $package.license_file) -Destination $folder
        }
        Get-ChildItem -LiteralPath $root -File |
            Where-Object Name -Match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)' |
            Copy-Item -Destination $folder
        if ($package.name -eq 'nsh-base') {
            Copy-Item -LiteralPath (Join-Path $root 'fonts/katex.LICENSE.txt') -Destination $folder
        }
        if ($package.name -eq 'two-face') {
            Copy-Item -LiteralPath (Join-Path $root 'README.md') -Destination $folder
        }
        if ($package.name -eq 'onig_sys') {
            Copy-Item -LiteralPath (Join-Path $root 'oniguruma/COPYING') -Destination (Join-Path $folder 'COPYING-Oniguruma')
        }
        if ($package.name -eq 'mac') {
            Copy-Item -LiteralPath (Join-Path $root 'README.md') -Destination $folder
            Copy-Item -LiteralPath $ProjectLicense -Destination (Join-Path $folder 'Apache-2.0.txt')
        }
        # Both limu crates inherit one MIT text from their workspace. A
        # revision or layout change requires an explicit license review.
        if ($package.name -cin @('limu', 'limu-scene')) {
            $revision = '62dec0109df66aa43c5c6ff23c31d83bb3fa8166'
            $source = "git+https://github.com/firede/limu-rs?rev=$revision#$revision"
            $crates = Split-Path $root -Parent
            if ($package.source -cne $source -or $package.version -cne '0.2.2' -or
                $package.license -cne 'MIT' -or (Split-Path $root -Leaf) -cne $package.name -or
                (Split-Path $crates -Leaf) -cne 'crates') {
                throw "Unexpected limu-rs package or layout for $($package.name)"
            }
            $license = Join-Path (Split-Path $crates -Parent) 'LICENSE'
            $digest = '7572262E3B0C86238D2FB96E78A8913D4F0931290D26C0AFAABDC4F2B3314CF1'
            if ((Get-FileHash -LiteralPath $license -Algorithm SHA256 -ErrorAction Stop).Hash -ne $digest) {
                throw "Unexpected limu-rs LICENSE for $($package.name)"
            }
            Copy-Item -LiteralPath $license -Destination $folder -Force -ErrorAction Stop
        }
        # The Git dependencies from NSH inherit the checkout's root license.
        if ($package.source -like 'git+https://github.com/longbridge/nsh*') {
            $repoRoot = Split-Path (Split-Path $root -Parent) -Parent
            Get-ChildItem -LiteralPath $repoRoot -File |
                Where-Object Name -Match '^(LICENSE|NOTICE)' |
                Copy-Item -Destination $folder -Force
        }
        $component = [ordered]@{
            name = $package.name; version = $package.version; source = $package.source
            license = $package.license; license_file = $package.license_file; id = $package.id
        }
        if ($package.name -eq 'fdl_core') {
            $component['upstream'] = [ordered]@{
                repository = $package.repository
                revision = $package.metadata.upstream.revision
                path = $package.metadata.upstream.path
            }
        }
        if ($package.name -eq 'pcre2-sys') {
            $component['bundled'] = @(
                [ordered]@{name='PCRE2'; version='10.46'; unicode='16.0.0'; license='BSD-3-Clause WITH PCRE2-exception'; license_file='PCRE2-10.46-LICENCE.md'}
                [ordered]@{name='SLJIT'; revision='e51eabbfb8eabc6526f56e4e88b29fb10d1ee048'; license='BSD-2-Clause'; license_file='SLJIT-LICENSE'}
            )
        }
        $component
    }
}
