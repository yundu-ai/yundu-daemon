# yundu Windows PowerShell 安装脚本，强制执行 SHA-256 完整性校验。
$ErrorActionPreference = "Stop"

$DefaultBaseUrl = "https://downloads.yunduapi.dev"
$DefaultGitHubRepo = "yundu-ai/yundu-daemon"

$HasCustomBase = -not [string]::IsNullOrWhiteSpace($env:YUNDU_DOWNLOADS_BASE_URL)
$BaseUrl = if ($HasCustomBase) { $env:YUNDU_DOWNLOADS_BASE_URL.TrimEnd("/") } else { $DefaultBaseUrl }
$RawVersion = if ($env:YUNDU_DAEMON_VERSION) { $env:YUNDU_DAEMON_VERSION.Trim() } else { "latest" }
$Version = if ($RawVersion -eq "latest" -or $RawVersion.StartsWith("v")) { $RawVersion } else { "v$RawVersion" }
$InstallDir = if ($env:YUNDU_INSTALL_DIR) { $env:YUNDU_INSTALL_DIR } else { Join-Path $HOME ".local\bin" }

if ($null -ne $env:YUNDU_FALLBACK_BASE_URL) {
  $FallbackBase = $env:YUNDU_FALLBACK_BASE_URL.TrimEnd("/")
} elseif (-not $HasCustomBase) {
  if ($Version -eq "latest") {
    $FallbackBase = "https://github.com/$DefaultGitHubRepo/releases/latest/download"
  } else {
    $FallbackBase = "https://github.com/$DefaultGitHubRepo/releases/download/$Version"
  }
} else {
  $FallbackBase = ""
}

$Target = "x86_64-pc-windows-msvc"
$Archive = "yundu-daemon-$Target.zip"
$ReleaseBase = "$BaseUrl/$Version"

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("yundu-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null

try {
  $ArchivePath = Join-Path $TmpDir $Archive
  $SumsPath = Join-Path $TmpDir "SHA256SUMS"

  Write-Host "正在下载 yundu ($Target, $Version)..."
  try {
    Invoke-WebRequest -UseBasicParsing -Uri "$ReleaseBase/$Archive" -OutFile $ArchivePath
    Invoke-WebRequest -UseBasicParsing -Uri "$ReleaseBase/SHA256SUMS" -OutFile $SumsPath
  } catch {
    if ([string]::IsNullOrWhiteSpace($FallbackBase)) {
      throw
    }
    Write-Warning "主下载地址暂不可用，正在切换备用 GitHub Releases 地址..."
    Remove-Item -Force -ErrorAction SilentlyContinue $ArchivePath, $SumsPath
    Invoke-WebRequest -UseBasicParsing -Uri "$FallbackBase/$Archive" -OutFile $ArchivePath
    Invoke-WebRequest -UseBasicParsing -Uri "$FallbackBase/SHA256SUMS" -OutFile $SumsPath
  }

  $Expected = $null
  foreach ($Line in Get-Content $SumsPath) {
    $Parts = ($Line.Trim() -split "\s+")
    if ($Parts.Length -ge 2 -and ($Parts[1] -eq $Archive -or $Parts[1] -eq "*$Archive")) {
      $Expected = $Parts[0].ToLowerInvariant()
      break
    }
  }
  if (-not $Expected) {
    throw "SHA256SUMS 中未找到 $Archive 的校验摘要，已中止安装。"
  }

  $Actual = (Get-FileHash -Algorithm SHA256 -Path $ArchivePath).Hash.ToLowerInvariant()
  if ($Actual -ne $Expected) {
    throw "SHA-256 校验失败！期望 $Expected，实际 $Actual，已中止安装。"
  }

  Expand-Archive -Path $ArchivePath -DestinationPath $TmpDir -Force
  $ExtractedBin = if (Test-Path (Join-Path $TmpDir "yundu.exe")) {
    Join-Path $TmpDir "yundu.exe"
  } elseif (Test-Path (Join-Path $TmpDir "yundu-daemon.exe")) {
    Join-Path $TmpDir "yundu-daemon.exe"
  } else {
    throw "归档中未找到 yundu.exe，已中止安装。"
  }

  New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
  $BinPath = Join-Path $InstallDir "yundu.exe"
  Copy-Item -Force $ExtractedBin $BinPath

  Write-Host "已安装 yundu 至 $BinPath"
  $PathEntries = ($env:Path -split ";") | ForEach-Object { $_.Trim().TrimEnd("\") }
  if ($PathEntries -notcontains $InstallDir.TrimEnd("\")) {
    Write-Host "提示：请将 $InstallDir 加入系统 PATH 后重新打开终端。"
  }
  Write-Host "提示：如 Windows SmartScreen 提示未知发布者，可在核对 SHA-256 后点击“更多信息 -> 仍要运行”。"
  Write-Host "接下来请运行：yundu auth login && yundu doctor"
} finally {
  Remove-Item -Recurse -Force $TmpDir -ErrorAction SilentlyContinue
}
