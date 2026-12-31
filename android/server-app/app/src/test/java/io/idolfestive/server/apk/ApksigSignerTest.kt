package io.idolfestive.server.apk

import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.io.FileOutputStream
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

class ApksigSignerTest {
    @Test
    fun generatesSelfSignedCertAndSignsVerifiableV1V2V3Apk() {
        val tmpDir = Files.createTempDirectory("idolfestive_apksig_test").toFile()
        try {
            val keystoreDir = File(tmpDir, "keystore")
            val unsignedApk = File(tmpDir, "unsigned.apk")
            val signedApk = File(tmpDir, "signed.apk")

            ZipOutputStream(FileOutputStream(unsignedApk)).use { zos ->
                zos.putNextEntry(ZipEntry("AndroidManifest.xml"))
                zos.write("manifest_placeholder".toByteArray())
                zos.closeEntry()
                zos.putNextEntry(ZipEntry("classes.dex"))
                zos.write("dex\n035\u0000stub".toByteArray())
                zos.closeEntry()
            }

            val result = ApksigSigner.signAndVerify(
                inputAlignedApk = unsignedApk,
                outputSignedApk = signedApk,
                keystoreDir = keystoreDir,
                minSdkVersion = 24,
            )

            assertTrue("Expected verified APK, errors=${result.errorSummary}", result.verified)
            assertTrue("Expected v2 verification", result.v2Verified)
            assertTrue("Expected v3 verification", result.v3Verified)
            assertTrue("Expected persisted keystore pk8", File(keystoreDir, "apk_signing.pk8").isFile)
            assertTrue("Expected persisted keystore cer", File(keystoreDir, "apk_signing.cer").isFile)
        } finally {
            tmpDir.deleteRecursively()
        }
    }
}
