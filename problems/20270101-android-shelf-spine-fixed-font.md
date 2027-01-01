# 问题报告：Android 书架侧封字体大小固定

## 问题

L2 书架支持双指缩放，整体 `graphicsLayer` 缩放导致书脊标题字号随滚轮/缩放变化。

## 解决方案

- `core-common/.../L2ShelfScreen.kt`：`ShelfSpine` 新增 `zoom` 参数；标题 `fontSize`/`lineHeight`/`letterSpacing` 改为除以 `zoom`，使视觉字号固定为 8sp，不受缩放影响。

## 验证

- `./gradlew.bat :core-common:compileDebugKotlin` 通过。
