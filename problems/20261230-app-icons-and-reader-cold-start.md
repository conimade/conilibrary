# 双 App 缺少启动图标且 ConiReader 冷启动白屏卡顿


## 提出
- 当前由用户提出：ConiReader 与 ConiLibrary 缺少应用 icon；ConiReader 启动存在白屏，要求启动秒开。


## 现象
- **环境**：Android 13+，ConiLibrary / ConiReader V2.0.0。
- **复现步骤**：安装两个 APK 后在桌面查看图标；从桌面或 ConiLibrary 冷启动 ConiReader。
- **预期结果**：桌面显示各自的应用图标；阅读器冷启动第一帧即呈现羊皮纸阅读背景并迅速进入正文排版状态。
- **实际结果**：Manifest 未声明 `android:icon`，系统使用默认图标；启动时默认白色主题背景先闪白，且主线程同步加载原生库、创建数据库并复制共享书籍，拖慢首帧与进入阅读器。


## 原因
- **问题原理**：两个模块 `src/main/res` 下均无 launcher 图标资源，Manifest 也未配置 `android:icon` / `android:roundIcon`。`ReaderActivity.onCreate` 在主线程同步执行 `System.loadLibrary`、`VplibRuntime` 初始化、Room 构建及 `runBlocking(Dispatchers.IO)` 的共享书籍复制，阻塞首帧；同时使用 `Theme.Material.Light.NoActionBar` 白色窗口背景，Compose 内容未就绪前即显示白屏。
- **代码定位**：`app-reader/src/main/AndroidManifest.xml`、`app-library/src/main/AndroidManifest.xml`、`app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`。
- **推理验证**：`onCreate` 中 `prepareSharedBook` 内部使用 `runBlocking` 等待数据库与文件 IO，且 `sharedRuntime` 同步加载 `.so`；窗口默认白色背景在首帧绘制前可见。

## 修复
- **修改方案**：
  1. 为两个 App 新增自适应图标（`mipmap-anydpi-v26/ic_launcher(.xml/_round)` + 矢量前景 + 背景色），并在 Manifest 中声明 `android:icon` / `android:roundIcon`。ConiLibrary 为书架书本图案，ConiReader 为展开书本图案。
  2. 为两个 App 定义主题 `Theme.ConiLibrary` / `Theme.ConiReader`，将窗口背景与状态栏/导航栏颜色匹配实际界面（阅读器为羊皮纸 `#F3E7D3`，图书馆为深色 `#1B1611`），并在 `values-v31` 配置 `windowSplashScreenBackground` / `windowSplashScreenAnimatedIcon`，消除白屏闪烁。
  3. `ReaderActivity` 先立即设置 Compose 根界面（羊皮纸背景 + 加载指示），再将数据库、原生运行时、内容存储、导入器及共享书籍准备全部放入 `Dispatchers.IO` 后台协程执行，完成后在主线程创建 ViewModel 并进入宿主界面；`ReaderOnlyHost` 对显式传入的 `initialBookId` 立即调用 `openBookInReader`，不再等待全库刷新。
- **改动文件**：
  - `app-reader/src/main/res/{values/colors.xml,values/themes.xml,values-v31/themes.xml,drawable/ic_launcher_foreground.xml,mipmap-anydpi-v26/ic_launcher*.xml}`
  - `app-library/src/main/res/{values/colors.xml,values/themes.xml,values-v31/themes.xml,drawable/ic_launcher_foreground.xml,mipmap-anydpi-v26/ic_launcher*.xml}`
  - `app-reader/src/main/AndroidManifest.xml`、`app-library/src/main/AndroidManifest.xml`
  - `app-reader/src/main/java/com/conimade/conireader/ReaderActivity.kt`
- **边界处理**：未修改数据库 Schema 与用户数据格式；`prepareSharedBook` 原有逻辑与异常兜底保持不变，仅迁移到 IO 线程；`onStop` 对尚未初始化的 ViewModel 做空安全处理，避免启动中退出的崩溃。

## 回归验证
- **自动化测试**：执行 `.\gradlew.bat :app-reader:assembleDebug :app-library:assembleDebug --offline -q`，编译与资源打包全部通过。
- **编译与部署**：两个 debug APK 成功产出。
- **手动验证建议**：
  1. 在 Android 桌面确认两个 App 图标正常显示且圆形图标裁切正常。
  2. 冷启动 ConiReader，确认无白色闪屏，首帧为羊皮纸背景，随后进入最近阅读/正文排版界面。
  3. 从 ConiLibrary 打开书籍跳转 ConiReader，确认共享书籍正常准备并直接打开目标书。
