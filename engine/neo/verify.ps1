param(
  [switch]$Strict
)

# Verifies the optional Neo (Nemotron) assets against manifest.json.
# Missing files are only a warning for a normal build: the old Whisper path
# must stay buildable on a clean checkout. A wrong SHA-256 is always an error.
# Use -Strict when preparing a Release asset set.
#
# Only .NET calls are used here. Build.bat launches Windows PowerShell while
# PowerShell 7 is also installed, and that mix can break cmdlet autoloading
# (Get-FileHash was unavailable in that context).

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$root = [IO.Path]::GetDirectoryName($MyInvocation.MyCommand.Path)
$manifestPath = [IO.Path]::Combine($root, 'manifest.json')
$json = [IO.File]::ReadAllText($manifestPath, [Text.Encoding]::UTF8)
Add-Type -AssemblyName System.Web.Extensions
$serializer = New-Object System.Web.Script.Serialization.JavaScriptSerializer
$manifest = $serializer.DeserializeObject($json)

$failed = $false
$missing = 0

function Get-Sha256 {
  param([string]$Path)
  $stream = [IO.File]::OpenRead($Path)
  try {
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
      $bytes = $sha.ComputeHash($stream)
      return ([BitConverter]::ToString($bytes)).Replace('-', '').ToLowerInvariant()
    } finally {
      $sha.Dispose()
    }
  } finally {
    $stream.Dispose()
  }
}

function Test-Asset {
  param(
    [string]$Label,
    [string]$Relative,
    [string]$Expected,
    [switch]$StrictMode
  )

  $path = [IO.Path]::Combine($root, $Relative)
  if (-not [IO.File]::Exists($path)) {
    if ($StrictMode) {
      [Console]::WriteLine("FAIL $Label : missing $Relative")
      $script:failed = $true
    } else {
      [Console]::WriteLine("SKIP $Label : $Relative not installed (Neo subprograms unavailable)")
      $script:missing++
    }
    return
  }

  $actual = Get-Sha256 -Path $path
  $want = $Expected.ToLowerInvariant()
  if ($actual -ne $want) {
    [Console]::WriteLine("FAIL $Label : SHA-256 mismatch")
    [Console]::WriteLine("  got  $actual")
    [Console]::WriteLine("  want $want")
    $script:failed = $true
  } else {
    $mb = [math]::Round((New-Object IO.FileInfo($path)).Length / 1MB, 1)
    [Console]::WriteLine("OK   $Label : $Relative ($mb MB)")
  }
}

Test-Asset -Label 'Live model'    -Relative ([IO.Path]::Combine('live',    $manifest['models']['asr']['file']))     -Expected $manifest['models']['asr']['sha256']     -StrictMode:$Strict
Test-Asset -Label 'Diarize model' -Relative ([IO.Path]::Combine('diarize', $manifest['models']['diarize']['file'])) -Expected $manifest['models']['diarize']['sha256'] -StrictMode:$Strict
Test-Asset -Label 'Parakeet ASR model' -Relative ([IO.Path]::Combine('live',    $manifest['models']['asr_parakeet']['file']))       -Expected $manifest['models']['asr_parakeet']['sha256']       -StrictMode:$Strict
Test-Asset -Label 'Sortformer diar model' -Relative ([IO.Path]::Combine('diarize', $manifest['models']['diarize_sortformer']['file'])) -Expected $manifest['models']['diarize_sortformer']['sha256'] -StrictMode:$Strict
Test-Asset -Label 'CUDA runtime'  -Relative ([IO.Path]::Combine('archives', $manifest['archives']['cuda']['file'])) -Expected $manifest['archives']['cuda']['sha256']  -StrictMode:$Strict
Test-Asset -Label 'CPU runtime'   -Relative ([IO.Path]::Combine('archives', $manifest['archives']['cpu']['file']))  -Expected $manifest['archives']['cpu']['sha256']   -StrictMode:$Strict

# The runtime must be extracted as well as downloaded. This is only a warning
# during a normal build so the Whisper path is never blocked by Neo packaging.
foreach ($kind in @('cuda', 'cpu')) {
  $exe = [IO.Path]::Combine($root, 'bin', $kind, 'bin', 'nemo-speech.exe')
  if ([IO.File]::Exists($exe)) {
    [Console]::WriteLine("OK   $kind runtime extracted")
  } elseif ($Strict) {
    [Console]::WriteLine("FAIL $kind runtime not extracted: $exe")
    $failed = $true
  } else {
    [Console]::WriteLine("WARN $kind runtime not extracted: $exe")
  }
}

if ($failed) {
  [Console]::WriteLine('NEO ASSET CHECK FAILED')
  exit 1
}

if ($missing -gt 0) {
  [Console]::WriteLine('NEO ASSET CHECK OK (optional assets absent - Whisper path unchanged)')
} else {
  [Console]::WriteLine('NEO ASSET CHECK OK')
}
exit 0
