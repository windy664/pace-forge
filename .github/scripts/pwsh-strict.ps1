# 所有 pwsh 步骤的统一入口：把「外部命令非零退出」变成终止性错误。
#
# PowerShell 默认不会因为 cargo / gh / python 返回非零而失败，只能靠每处手写
# `if ($LASTEXITCODE -ne 0)`；漏一处就是假绿。这里在脚本执行前打开严格模式，
# 于是漏掉的检查不再是静默通过，而是让整步失败。
#
# 在 workflow 里通过 defaults.run.shell 挂载：
#   shell: pwsh -NoProfile -File .github/scripts/pwsh-strict.ps1 {0}

$ErrorActionPreference = 'Stop'
# pwsh 7.3+：外部命令的非零退出遵循 $ErrorActionPreference（上面的 Stop）
$PSNativeCommandUseErrorActionPreference = $true

& $args[0]
