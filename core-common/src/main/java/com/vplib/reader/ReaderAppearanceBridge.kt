package com.vplib.reader

import uniffi.vplib.AppearanceChangedCallback
import uniffi.vplib.AppearanceContrastReportDto
import uniffi.vplib.PaperColorPresetDto
import uniffi.vplib.QuickAppearancePresetDto
import uniffi.vplib.ReaderAppearanceDto
import uniffi.vplib.TextColorPresetDto
import uniffi.vplib.VplibRuntimeInterface

/**
 * V2.2 Android host bridge for the three-way decoupled reader appearance
 * (paper color, text color, paper texture) exposed by `vplib-ffi` (T-2207).
 *
 * Updates and LAN-synced remote changes fire through the Rust appearance
 * callback stream so Compose UI and the renderer can hot-update without
 * re-pagination.
 */
class ReaderAppearanceBridge(private val runtime: VplibRuntimeInterface) {
    fun current(): ReaderAppearanceDto = runtime.getReaderAppearance()

    fun update(config: ReaderAppearanceDto): ReaderAppearanceDto =
        runtime.updateReaderAppearance(config)

    /** LWW merge of a config received over LAN sync; notifies listeners if applied. */
    fun applyRemote(remote: ReaderAppearanceDto): ReaderAppearanceDto =
        runtime.applyRemoteReaderAppearance(remote)

    fun paperPresets(): List<PaperColorPresetDto> = runtime.paperColorPresets()

    fun textPresets(): List<TextColorPresetDto> = runtime.textColorPresets()

    fun quickPresets(): List<QuickAppearancePresetDto> = runtime.quickAppearancePresets()

    fun contrast(paperHex: String, textHex: String): AppearanceContrastReportDto =
        runtime.checkAppearanceContrast(paperHex, textHex)

    fun optimizeText(paperHex: String, textHex: String): String =
        runtime.optimizeTextContrast(paperHex, textHex)

    fun observe(listener: (ReaderAppearanceDto) -> Unit): ULong =
        runtime.registerAppearanceCallback(object : AppearanceChangedCallback {
            override fun onAppearanceChanged(config: ReaderAppearanceDto) {
                listener(config)
            }
        })

    fun stopObserving(handle: ULong) {
        runtime.unregisterAppearanceCallback(handle)
    }

    companion object {
        const val DEFAULT_PAPER_HEX = "#FBF9F5"
        const val DEFAULT_TEXT_HEX = "#181818"
        const val DEFAULT_TEXTURE_ID = "cotton"
        const val DEFAULT_TEXTURE_INTENSITY = 0.35
        const val DEFAULT_TEXTURE_SCALE = 1.0

        fun default(): ReaderAppearanceDto = ReaderAppearanceDto(
            paperColorPreset = "ivory",
            paperColorHex = DEFAULT_PAPER_HEX,
            customPaperHistory = emptyList(),
            textColorPreset = "ink_black",
            textColorHex = DEFAULT_TEXT_HEX,
            customTextHistory = emptyList(),
            paperTextureId = DEFAULT_TEXTURE_ID,
            textureIntensity = DEFAULT_TEXTURE_INTENSITY,
            textureScale = DEFAULT_TEXTURE_SCALE,
            updatedAtMs = 0L,
        )
    }
}
