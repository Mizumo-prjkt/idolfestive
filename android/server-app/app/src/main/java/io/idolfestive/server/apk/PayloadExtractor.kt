package io.idolfestive.server.apk

import android.content.Context
import java.io.File

data class ExtractedPayloads(
    val bridgeLibSo: File?,
    val unpackLibSo: File?,
    val mainShimSo: File?,
    val billingOverlayDex: File?,
    val stockDeltaCount: Int,
) {
    val bridgeReady: Boolean
        get() = bridgeLibSo?.isFile == true && (unpackLibSo?.isFile == true || mainShimSo?.isFile == true)

    val billingReady: Boolean
        get() = bridgeReady && billingOverlayDex?.isFile == true
}

/**
 * Extracts bundled ARM64 native bridge libraries, Private Exchange DEX overlay, and
 * stock delta manifests from APK `assets/payloads/` into the internal workspace so
 * Rust `idolfestive-clientdb` can patch SIFAS APKs completely offline on-device.
 */
object PayloadExtractor {
    private const val ASSET_ROOT = "payloads"

    fun ensureExtracted(context: Context, workspaceDir: File): ExtractedPayloads {
        val assetMap = listOf(
            "$ASSET_ROOT/arm64-v8a/libIdolFestive.so" to File(workspaceDir, "android/arm64-v8a/libIdolFestive.so"),
            "$ASSET_ROOT/arm64-v8a/libUnpackIdolFestive.so" to File(workspaceDir, "android/arm64-v8a/libUnpackIdolFestive.so"),
            "$ASSET_ROOT/arm64-v8a/libmain.so" to File(workspaceDir, "android/arm64-v8a/libmain.so"),
            "$ASSET_ROOT/billing-overlay/classes2.dex" to File(workspaceDir, "android/billing-overlay/classes2.dex"),
        )

        for ((assetPath, dstFile) in assetMap) {
            copyAssetIfPresent(context, assetPath, dstFile)
        }

        // Extract any bundled stock delta JSON manifests (e.g. gl_3.12.0.delta.json).
        var deltaCount = 0
        val deltaAssets = runCatching { context.assets.list("$ASSET_ROOT/stock_patches") }.getOrNull()
        if (deltaAssets != null) {
            for (name in deltaAssets) {
                if (name.endsWith(".delta.json")) {
                    val dst = File(workspaceDir, "android/stock_patches/$name")
                    if (copyAssetIfPresent(context, "$ASSET_ROOT/stock_patches/$name", dst)) {
                        deltaCount += 1
                    }
                }
            }
        } else {
            val existingDeltas = File(workspaceDir, "android/stock_patches")
                .listFiles { f -> f.isFile && f.name.endsWith(".delta.json") }
            deltaCount = existingDeltas?.size ?: 0
        }

        val bridgeSo = File(workspaceDir, "android/arm64-v8a/libIdolFestive.so").takeIf { it.isFile }
        val unpackSo = File(workspaceDir, "android/arm64-v8a/libUnpackIdolFestive.so").takeIf { it.isFile }
        val mainShimSo = File(workspaceDir, "android/arm64-v8a/libmain.so").takeIf { it.isFile }
        val billingDex = File(workspaceDir, "android/billing-overlay/classes2.dex").takeIf { it.isFile }

        return ExtractedPayloads(
            bridgeLibSo = bridgeSo,
            unpackLibSo = unpackSo,
            mainShimSo = mainShimSo,
            billingOverlayDex = billingDex,
            stockDeltaCount = deltaCount,
        )
    }

    private fun copyAssetIfPresent(context: Context, assetPath: String, dstFile: File): Boolean {
        return runCatching {
            context.assets.open(assetPath).use { input ->
                dstFile.parentFile?.mkdirs()
                val tmp = File(dstFile.parentFile, "${dstFile.name}.tmp")
                tmp.outputStream().use { out -> input.copyTo(out, bufferSize = 64 * 1024) }
                if (dstFile.exists()) dstFile.delete()
                tmp.renameTo(dstFile)
            }
            true
        }.getOrDefault(false)
    }
}
