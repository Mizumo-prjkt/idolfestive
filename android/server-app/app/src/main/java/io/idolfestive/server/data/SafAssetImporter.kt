package io.idolfestive.server.data

import android.content.Context
import android.net.Uri
import android.os.StatFs
import android.provider.OpenableColumns
import java.io.File

data class SafImportSlot(
    val id: String,
    val region: String,
    val label: String,
    val relativeDest: String,
    val useOriginalFilenameForTar: Boolean = false,
)

data class SafImportResult(
    val ok: Boolean,
    val destinationRelative: String = "",
    val bytesCopied: Long = 0,
    val message: String,
)

object SafAssetImporter {
    private const val SAFETY_MARGIN_BYTES: Long = 256L * 1024L * 1024L

    val REGIONS = listOf("All", "Core", "Global", "Japan")

    val PRESET_SLOTS = listOf(
        // Core workspace files & offline CDN archives (GL or JP .tar keeps original sifas-*.tar filename)
        SafImportSlot(
            id = "cdn_tar",
            region = "Core",
            label = "Offline CDN archive (.tar)",
            relativeDest = "sifas-gl-cdn-assets.tar",
            useOriginalFilenameForTar = true,
        ),
        SafImportSlot(
            id = "priv_key",
            region = "Core",
            label = "privatekey.pem",
            relativeDest = "privatekey.pem",
        ),
        SafImportSlot(
            id = "pub_key",
            region = "Core",
            label = "publickey.pem",
            relativeDest = "publickey.pem",
        ),
        SafImportSlot(
            id = "config",
            region = "Core",
            label = "config.json",
            relativeDest = "config.json",
        ),
        // Global (GL: EN / KO / ZH)
        SafImportSlot(
            id = "gl_master",
            region = "Global",
            label = "GL masterdata.db",
            relativeDest = "assets/db/gl/masterdata.db",
        ),
        SafImportSlot(
            id = "gl_dict_en",
            region = "Global",
            label = "GL dictionary_en_k.db",
            relativeDest = "assets/db/gl/dictionary_en_k.db",
        ),
        SafImportSlot(
            id = "gl_dict_ko",
            region = "Global",
            label = "GL dictionary_ko_k.db",
            relativeDest = "assets/db/gl/dictionary_ko_k.db",
        ),
        SafImportSlot(
            id = "gl_dict_zh",
            region = "Global",
            label = "GL dictionary_zh_k.db",
            relativeDest = "assets/db/gl/dictionary_zh_k.db",
        ),
        SafImportSlot(
            id = "gl_asset_a_en",
            region = "Global",
            label = "GL asset_a_en.db",
            relativeDest = "assets/db/gl/asset_a_en.db",
        ),
        SafImportSlot(
            id = "gl_asset_a_ko",
            region = "Global",
            label = "GL asset_a_ko.db",
            relativeDest = "assets/db/gl/asset_a_ko.db",
        ),
        SafImportSlot(
            id = "gl_asset_a_zh",
            region = "Global",
            label = "GL asset_a_zh.db",
            relativeDest = "assets/db/gl/asset_a_zh.db",
        ),
        SafImportSlot(
            id = "gl_asset_i_en",
            region = "Global",
            label = "GL asset_i_en.db",
            relativeDest = "assets/db/gl/asset_i_en.db",
        ),
        SafImportSlot(
            id = "gl_asset_i_ko",
            region = "Global",
            label = "GL asset_i_ko.db",
            relativeDest = "assets/db/gl/asset_i_ko.db",
        ),
        SafImportSlot(
            id = "gl_asset_i_zh",
            region = "Global",
            label = "GL asset_i_zh.db",
            relativeDest = "assets/db/gl/asset_i_zh.db",
        ),
        // Japan (JP: JA)
        SafImportSlot(
            id = "jp_master",
            region = "Japan",
            label = "JP masterdata.db",
            relativeDest = "assets/db/jp/masterdata.db",
        ),
        SafImportSlot(
            id = "jp_dict_ja",
            region = "Japan",
            label = "JP dictionary_ja_k.db",
            relativeDest = "assets/db/jp/dictionary_ja_k.db",
        ),
        SafImportSlot(
            id = "jp_asset_a_ja",
            region = "Japan",
            label = "JP asset_a_ja.db",
            relativeDest = "assets/db/jp/asset_a_ja.db",
        ),
        SafImportSlot(
            id = "jp_asset_i_ja",
            region = "Japan",
            label = "JP asset_i_ja.db",
            relativeDest = "assets/db/jp/asset_i_ja.db",
        ),
    )

    fun availableInternalBytes(workspaceDir: File): Long {
        val stat = StatFs(workspaceDir.absolutePath)
        return stat.availableBytes
    }

    fun queryDocumentMeta(context: Context, uri: Uri): Pair<String?, Long?> {
        var name: String? = null
        var size: Long? = null
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (nameIdx >= 0 && !cursor.isNull(nameIdx)) name = cursor.getString(nameIdx)
                if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) size = cursor.getLong(sizeIdx)
            }
        }
        return name to size
    }

    /**
     * Streams a SAF document directly into `/data/data/io.idolfestive.server/files/`
     * after verifying internal ext4 free space via `StatFs`.
     */
    fun importDocument(
        context: Context,
        workspaceDir: File,
        uri: Uri,
        slot: SafImportSlot,
        onProgress: (copiedBytes: Long, totalBytes: Long?) -> Unit,
    ): SafImportResult {
        val (docName, docSize) = queryDocumentMeta(context, uri)
        val freeBytes = availableInternalBytes(workspaceDir)

        if (docSize != null && docSize > 0L) {
            val required = docSize + SAFETY_MARGIN_BYTES
            if (freeBytes < required) {
                val needGib = required / (1024.0 * 1024.0 * 1024.0)
                val availGib = freeBytes / (1024.0 * 1024.0 * 1024.0)
                return SafImportResult(
                    ok = false,
                    message = String.format(
                        "Insufficient internal storage: need %.2f GiB (incl. 256 MiB margin), only %.2f GiB available.",
                        needGib,
                        availGib,
                    ),
                )
            }
        }

        val relDest = if (slot.useOriginalFilenameForTar && !docName.isNullOrBlank()) {
            val clean = docName.substringAfterLast('/').substringAfterLast('\\').trim()
            if (clean.startsWith("sifas-") && clean.endsWith(".tar", ignoreCase = true)) {
                clean
            } else {
                slot.relativeDest
            }
        } else {
            slot.relativeDest
        }

        val dstFile = File(workspaceDir, relDest)
        dstFile.parentFile?.mkdirs()
        val tmpFile = File(dstFile.parentFile, "${dstFile.name}.import.tmp")
        if (tmpFile.exists()) tmpFile.delete()

        return try {
            var copied = 0L
            val buf = ByteArray(256 * 1024)
            context.contentResolver.openInputStream(uri)?.use { inp ->
                tmpFile.outputStream().use { out ->
                    while (true) {
                        val n = inp.read(buf)
                        if (n <= 0) break
                        out.write(buf, 0, n)
                        copied += n
                        onProgress(copied, docSize)
                    }
                    out.flush()
                }
            } ?: return SafImportResult(false, message = "Could not open selected document.")

            if (dstFile.exists()) dstFile.delete()
            if (!tmpFile.renameTo(dstFile)) {
                tmpFile.delete()
                return SafImportResult(false, message = "Atomic rename into internal workspace failed.")
            }

            if (relDest == "privatekey.pem") {
                dstFile.setReadable(false, false)
                dstFile.setReadable(true, true)
                dstFile.setWritable(false, false)
                dstFile.setWritable(true, true)
            }

            SafImportResult(
                ok = true,
                destinationRelative = relDest,
                bytesCopied = copied,
                message = String.format(
                    "Imported %s (%.1f MiB). You can now delete the original copy in Downloads to reclaim storage.",
                    relDest,
                    copied / (1024.0 * 1024.0),
                ),
            )
        } catch (t: Throwable) {
            tmpFile.delete()
            SafImportResult(false, message = "Import failed: ${t.message}")
        }
    }
}
