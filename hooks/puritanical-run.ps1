# Puritanical Windows PreToolUse dependency-guard wrapper.
# Starts Node only when PURITANICAL_GUARD_DEPS (or legacy CHISLE_GUARD_DEPS when unset) is '1'.
$g = if (Test-Path Env:PURITANICAL_GUARD_DEPS) { $env:PURITANICAL_GUARD_DEPS } else { $env:CHISLE_GUARD_DEPS }
if ($g -eq '1' -and (Get-Command node -ErrorAction SilentlyContinue)) {
  $utf8 = [System.Text.UTF8Encoding]::new($false)
  [Console]::InputEncoding = $utf8
  [Console]::OutputEncoding = $utf8
  $OutputEncoding = $utf8
  [Console]::In.ReadToEnd() | & node (Join-Path $PSScriptRoot 'puritanical-run.js')
}
exit 0
