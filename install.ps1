# .\install.ps1 [flags] runs the local installer or the published npm release.

$ErrorActionPreference = 'Stop'

if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
  Write-Error 'puritanical: Node.js >=18 is required. Install from https://nodejs.org and re-run.'
  exit 1
}

if ($PSScriptRoot -and (Test-Path -LiteralPath "$PSScriptRoot/bin/install.js" -PathType Leaf)) {
  & node "$PSScriptRoot/bin/install.js" @args
  exit $LASTEXITCODE
}

if (-not (Get-Command npx -ErrorAction SilentlyContinue)) {
  Write-Error 'puritanical: npx not found (ships with npm). Install Node.js >=18 from https://nodejs.org.'
  exit 1
}

# npx.ps1 evaluates this line again in its own scope, where @args would be empty.
$forward = $args
& npx -y '@yungsnat/puritanical@latest' @forward
exit $LASTEXITCODE
