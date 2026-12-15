# 给 Windows 产物签名。
#
# 正式证书通过两个 secret 注入：SIGNING_PFX_BASE64 / SIGNING_PFX_PASSWORD。
# 没配置时生成一张一次性自签名证书：它只证明"签名这一步是通的"，不会让别人的
# SmartScreen 变绿——根证书不在对方机器上。换正式证书时不用改 workflow。
#
# 用法：pwsh -NoProfile -File tools/release/sign_windows.ps1 -Files a.exe,b.exe

[CmdletBinding()]
param([Parameter(Mandatory = $true)][string[]]$Files)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

function Get-SignTool {
    $roots = @(
        "$env:ProgramFiles\Windows Kits\10\bin"
        "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    ) | Where-Object { Test-Path $_ }
    foreach ($root in $roots) {
        $candidates = Get-ChildItem $root -Directory |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path $_ }
        if ($candidates) { return @($candidates)[0] }
    }
    throw 'signtool.exe 未找到：runner 上缺少 Windows SDK'
}

$signTool = Get-SignTool
$pfxPath = Join-Path $env:RUNNER_TEMP 'pace-forge-signing.pfx'
$password = $env:SIGNING_PFX_PASSWORD
$selfSigned = $false

if ([string]::IsNullOrWhiteSpace($env:SIGNING_PFX_BASE64)) {
    $selfSigned = $true
    $password = [guid]::NewGuid().ToString('N')
    $secure = ConvertTo-SecureString -String $password -AsPlainText -Force
    $cert = New-SelfSignedCertificate `
        -Type CodeSigningCert `
        -Subject 'CN=pace-forge self-signed rehearsal' `
        -CertStoreLocation 'Cert:\CurrentUser\My' `
        -KeyUsage DigitalSignature `
        -NotAfter (Get-Date).AddDays(30) `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3')
    Export-PfxCertificate -Cert $cert -FilePath $pfxPath -Password $secure | Out-Null
    Write-Host '::warning::SIGNING_PFX_BASE64 未配置，使用一次性自签名证书；它不会消除 SmartScreen 警告'
} else {
    [IO.File]::WriteAllBytes($pfxPath, [Convert]::FromBase64String($env:SIGNING_PFX_BASE64))
    if ([string]::IsNullOrEmpty($password)) { throw 'SIGNING_PFX_PASSWORD 未配置，无法使用正式证书' }
}

try {
    foreach ($file in $Files) {
        if (-not (Test-Path $file)) { throw "待签名文件不存在: $file" }
        & $signTool sign /fd SHA256 /f $pfxPath /p $password /tr http://timestamp.digicert.com /td SHA256 $file
        if ($LASTEXITCODE -ne 0) { throw "签名失败: $file" }

        $signature = Get-AuthenticodeSignature -FilePath $file
        if (-not $signature.SignerCertificate) { throw "签名后读不到证书: $file" }
        if ($selfSigned) {
            Write-Host "已签名（自签名，未受信）: $file"
        } else {
            & $signTool verify /pa /v $file
            if ($LASTEXITCODE -ne 0) { throw "签名校验失败: $file" }
            Write-Host "已签名并校验: $file"
        }
    }
} finally {
    Remove-Item $pfxPath -Force -ErrorAction SilentlyContinue
    if ($selfSigned) {
        Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -Force -ErrorAction SilentlyContinue
    }
}
