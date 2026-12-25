# 실제 창에 붙여넣어 보는 점검(CI 에서 사용)
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = "Stop"
$tmp = Join-Path ([IO.Path]::GetTempPath()) "clipstash-paste"
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

function Paste([string]$Title, [string]$Text, [string]$How) {
  $out = Join-Path $tmp "result.txt"
  $a = @("--paste-test", $Title, $Text, $out)
  if ($How) { $a += $How }
  Start-Process $Exe -ArgumentList $a -Wait
  Start-Sleep -Milliseconds 700
  Write-Host "  $(Get-Content $out -Raw -Encoding utf8)"
}
function Check([string]$Name, [string]$Got, [string]$Want) {
  if ($Got -ne $Want) { throw "$Name 실패: '$Want' 이어야 하는데 '$Got'" }
  Write-Host "OK  $Name"
}

# 1. 보통 입력 칸: Ctrl+V 와 Shift+Insert
$form = Join-Path $tmp "form.ps1"
$formLog = Join-Path $tmp "form.txt"
@'
param($log)
Add-Type -AssemblyName System.Windows.Forms
$f = New-Object Windows.Forms.Form; $f.Text = "PasteForm"
$t = New-Object Windows.Forms.TextBox; $t.Dock = "Fill"; $f.Controls.Add($t)
$t.Add_TextChanged({ [IO.File]::WriteAllText($log, $t.Text) })
$f.Add_Shown({ $t.Focus() })
$f.ShowDialog() | Out-Null
'@ | Set-Content -Encoding utf8 $form
$p = Start-Process pwsh -ArgumentList "-NoProfile", "-STA", "-WindowStyle", "Hidden", "-File", $form, $formLog -PassThru
try {
  Start-Sleep -Seconds 5
  Paste "PasteForm" "one"
  Check "보통 창 Ctrl+V" (Get-Content $formLog -Raw) "one"
  Paste "PasteForm" "two" "shiftinsert"
  Check "Shift+Insert 키" (Get-Content $formLog -Raw) "onetwo"
} finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }

# 2. 터미널: 예전 방식(Ctrl+V)은 ^V(0x16)가 들어가고, 지금 방식은 글만 들어가야 함
$conLog = Join-Path $tmp "console.bin"
Remove-Item $conLog -ErrorAction SilentlyContinue
$p = Start-Process conhost.exe -ArgumentList "python", "$PSScriptRoot\paste_target.py", "PasteConsole", $conLog -PassThru
try {
  Start-Sleep -Seconds 4
  Paste "PasteConsole" "old" "ctrlv"
  $before = [IO.File]::ReadAllBytes($conLog)
  Write-Host "  예전 방식으로 들어온 바이트: $([BitConverter]::ToString($before))"
  if ($before -notcontains 0x16) { throw "예전 방식 재현이 안 됨(0x16 이 없음)" }
  Paste "PasteConsole" "pkg-update"
  $all = [IO.File]::ReadAllBytes($conLog)
  $new = [Text.Encoding]::ASCII.GetString($all[$before.Length..($all.Length - 1)])
  Check "터미널에 글만 붙여넣기" $new "pkg-update"
} finally { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
