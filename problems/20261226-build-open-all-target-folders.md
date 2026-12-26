# 问题记录：build.cmd 构建完成后点击“打开目标文件夹”未能打开所有目标文件夹

## 现象
- **环境**：Windows 10/11，Windows PowerShell 5.1，ConiLibrary 仓库根目录 `build.cmd`（GUI 构建脚本 `tools/build_gui.ps1`）。
- **操作步骤**：运行 `build.cmd`，选择构建目标（Windows / Android / 全部）并等待构建完成，在成功界面点击“打开目标文件夹”。
- **预期结果**：所有目标产物文件夹分别被打开（Windows 目标为 `rust-core\target\x86_64-pc-windows-msvc\release` 与 `dist`；Android 目标为 APK 输出目录与 `app\src\main\jniLibs\arm64-v8a`）。
- **实际结果**：多个文件夹连续调用 `explorer.exe "<folder>"` 时，Windows Explorer 会复用/激活已打开的窗口，导致只看到一个或部分目标文件夹，未能打开所有目标文件夹。

## 根因
- **核心原因**：`Open-TargetFolders` 逐个用 `Start-Process explorer.exe` 传入裸路径打开文件夹，未指定新建窗口。Explorer 为单实例外壳，连续启动时可能把后续请求合并到已有窗口，或直接激活已打开的同一路径窗口。
- **代码定位**：`tools/build_gui.ps1` 中的 `Open-TargetFolders` 函数。
- **诊断佐证**：目标文件夹列表由 `Get-BuildTargetFolders` 正确生成（Windows 2 个、Android 2 个），但打开动作依赖 Explorer 默认的窗口复用策略。

## 修复
- **修改方案**：对每个去重后的目标文件夹使用 `explorer.exe /n,"<fullpath>"`，通过 `/n` 参数强制为每个文件夹打开独立的 Explorer 窗口；同时在调用前规范化完整路径并校验目录存在。
- **代码变更**：
```powershell
function Open-TargetFolders {
    param([string[]]$Folders)
    $opened = 0
    foreach ($folder in @($Folders | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -Unique)) {
        if (-not (Test-Path -LiteralPath $folder -PathType Container)) { continue }
        $full = [System.IO.Path]::GetFullPath($folder)
        Start-Process -FilePath 'explorer.exe' -ArgumentList ('/n,"' + $full + '"')
        $opened++
    }
    return $opened
}
```
- **边界处理**：仍使用 `-LiteralPath` 校验目录并通过 `Select-Object -Unique` 去重，空值与不存在的目录会被跳过；路径带空格/中文时通过双引号包裹传给 `explorer.exe`，不影响原有“打开目标文件夹”按钮状态和成功界面行为。

## 本机验证
- **自动化测试**：
  - PowerShell AST 语法解析 `tools\build_gui.ps1` 通过，UTF-8 BOM 保留。
  - `powershell -NoProfile -ExecutionPolicy Bypass -File tools\build_gui.ps1 2 -CheckOnly` 退出码 0，环境检测正常。
- **构建与部署**：本次仅修改构建脚本的文件夹打开函数，未改动产物生成流程，无需重新打包。
- **手动验证场景**：
  1. Windows 单目标构建成功后点击“打开目标文件夹”，应依次打开 release 目录与 `dist` 目录两个窗口。
  2. Android 单目标构建成功后点击“打开目标文件夹”，应依次打开 APK 输出目录与 `arm64-v8a` jniLibs 目录两个窗口。
  3. 同时构建 Windows + Android 成功后点击按钮，应打开上述全部目标文件夹窗口。
