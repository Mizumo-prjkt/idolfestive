package io.idolfestive.server.apk

import com.android.apksig.ApkSigner
import com.android.apksig.ApkVerifier
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.PKCS8EncodedKeySpec
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

data class ApkSignResult(
    val signedApk: File,
    val verified: Boolean,
    val v1Verified: Boolean,
    val v2Verified: Boolean,
    val v3Verified: Boolean,
    val errorSummary: String? = null,
)

/**
 * In-process APK signer powered by Google's official `com.android.tools.build:apksig`.
 *
 * Persists a stable RSA-2048 signing keypair and self-signed X.509 v3 certificate under
 * `<keystoreDir>/apk_signing.pk8` and `<keystoreDir>/apk_signing.cer` so re-patched APKs
 * keep the same signature across updates without needing `keytool` or `apksigner` binaries.
 */
object ApksigSigner {
    private const val KEY_FILE = "apk_signing.pk8"
    private const val CERT_FILE = "apk_signing.cer"

    fun ensureSigningCredentials(keystoreDir: File): Pair<PrivateKey, X509Certificate> {
        keystoreDir.mkdirs()
        val keyFile = File(keystoreDir, KEY_FILE)
        val certFile = File(keystoreDir, CERT_FILE)

        if (keyFile.isFile && certFile.isFile) {
            val pkcs8 = PKCS8EncodedKeySpec(keyFile.readBytes())
            val key = KeyFactory.getInstance("RSA").generatePrivate(pkcs8)
            val cert = CertificateFactory.getInstance("X.509")
                .generateCertificate(ByteArrayInputStream(certFile.readBytes())) as X509Certificate
            return key to cert
        }

        val kpg = KeyPairGenerator.getInstance("RSA")
        kpg.initialize(2048, SecureRandom())
        val pair = kpg.generateKeyPair()
        val certDer = buildSelfSignedX509CertDer(pair.public.encoded, pair.private)
        val cert = CertificateFactory.getInstance("X.509")
            .generateCertificate(ByteArrayInputStream(certDer)) as X509Certificate

        val tmpKey = File(keystoreDir, "$KEY_FILE.tmp")
        val tmpCert = File(keystoreDir, "$CERT_FILE.tmp")
        tmpKey.writeBytes(pair.private.encoded)
        tmpCert.writeBytes(certDer)
        tmpKey.renameTo(keyFile)
        tmpCert.renameTo(certFile)
        keyFile.setReadable(false, false)
        keyFile.setReadable(true, true)
        keyFile.setWritable(false, false)
        keyFile.setWritable(true, true)

        return pair.private to cert
    }

    fun signAndVerify(
        inputAlignedApk: File,
        outputSignedApk: File,
        keystoreDir: File,
        minSdkVersion: Int = 24,
    ): ApkSignResult {
        val (privateKey, cert) = ensureSigningCredentials(keystoreDir)
        outputSignedApk.parentFile?.mkdirs()

        val signerConfig = ApkSigner.SignerConfig.Builder(
            "idolfestive",
            privateKey,
            listOf(cert),
        ).build()

        val tmpOut = File(outputSignedApk.parentFile, "${outputSignedApk.name}.sign.tmp")
        if (tmpOut.exists()) tmpOut.delete()

        ApkSigner.Builder(listOf(signerConfig))
            .setMinSdkVersion(minSdkVersion)
            .setV1SigningEnabled(true)
            .setV2SigningEnabled(true)
            .setV3SigningEnabled(true)
            .setInputApk(inputAlignedApk)
            .setOutputApk(tmpOut)
            .build()
            .sign()

        if (outputSignedApk.exists()) outputSignedApk.delete()
        if (!tmpOut.renameTo(outputSignedApk)) {
            tmpOut.copyTo(outputSignedApk, overwrite = true)
            tmpOut.delete()
        }

        val verification = ApkVerifier.Builder(outputSignedApk)
            .setMinCheckedPlatformVersion(minSdkVersion)
            .build()
            .verify()

        val errors = verification.errors.map { it.toString() }
        return ApkSignResult(
            signedApk = outputSignedApk,
            verified = verification.isVerified,
            v1Verified = verification.isVerifiedUsingV1Scheme,
            v2Verified = verification.isVerifiedUsingV2Scheme,
            v3Verified = verification.isVerifiedUsingV3Scheme,
            errorSummary = errors.takeIf { it.isNotEmpty() }?.joinToString("; "),
        )
    }

    /**
     * Builds a minimal standards-compliant DER-encoded X.509 v3 self-signed certificate
     * signed with SHA256withRSA (OID 1.2.840.113549.1.1.11).
     */
    internal fun buildSelfSignedX509CertDer(
        subjectPublicKeyInfoDer: ByteArray,
        privateKey: PrivateKey,
    ): ByteArray {
        // AlgorithmIdentifier: sha256WithRSAEncryption (1.2.840.113549.1.1.11) + NULL
        val sha256WithRsaAlgId = derSequence(
            derOid(intArrayOf(1, 2, 840, 113549, 1, 1, 11)),
            byteArrayOf(0x05, 0x00),
        )

        // Version [0] EXPLICIT INTEGER v3 (2)
        val version = derExplicit(0, derInteger(BigInteger.valueOf(2)))

        // Positive 64-bit random serial number
        val serialBytes = ByteArray(8)
        SecureRandom().nextBytes(serialBytes)
        serialBytes[0] = (serialBytes[0].toInt() and 0x7F).toByte()
        if (serialBytes[0].toInt() == 0) serialBytes[0] = 1
        val serial = derInteger(BigInteger(1, serialBytes))

        // Subject / Issuer DN: CN=IdolFestive Local Patcher, O=IdolFestive
        val dn = derSequence(
            derRdn(intArrayOf(2, 5, 4, 3), "IdolFestive Local Patcher"),
            derRdn(intArrayOf(2, 5, 4, 10), "IdolFestive"),
        )

        // Validity: now - 1 day to +25 years (GeneralizedTime for post-2049 safety)
        val nowMs = System.currentTimeMillis()
        val notBefore = Date(nowMs - 86_400_000L)
        val notAfter = Date(nowMs + 25L * 365L * 86_400_000L)
        val validity = derSequence(
            derGeneralizedTime(notBefore),
            derGeneralizedTime(notAfter),
        )

        val tbsCert = derSequence(
            version,
            serial,
            sha256WithRsaAlgId,
            dn,
            validity,
            dn,
            subjectPublicKeyInfoDer,
        )

        val sig = Signature.getInstance("SHA256withRSA")
        sig.initSign(privateKey)
        sig.update(tbsCert)
        val sigBytes = sig.sign()

        return derSequence(
            tbsCert,
            sha256WithRsaAlgId,
            derBitString(sigBytes),
        )
    }

    private fun derLength(len: Int): ByteArray {
        if (len < 128) return byteArrayOf(len.toByte())
        val out = ByteArrayOutputStream()
        var remaining = len
        val bytes = mutableListOf<Byte>()
        while (remaining > 0) {
            bytes.add(0, (remaining and 0xFF).toByte())
            remaining = remaining ushr 8
        }
        out.write(0x80 or bytes.size)
        bytes.forEach { out.write(it.toInt()) }
        return out.toByteArray()
    }

    private fun derTag(tag: Int, content: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(tag)
        out.write(derLength(content.size))
        out.write(content)
        return out.toByteArray()
    }

    private fun derSequence(vararg items: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        items.forEach { out.write(it) }
        return derTag(0x30, out.toByteArray())
    }

    private fun derSet(vararg items: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        items.forEach { out.write(it) }
        return derTag(0x31, out.toByteArray())
    }

    private fun derExplicit(tagNumber: Int, inner: ByteArray): ByteArray =
        derTag(0xA0 or tagNumber, inner)

    private fun derInteger(v: BigInteger): ByteArray = derTag(0x02, v.toByteArray())

    private fun derBitString(bytes: ByteArray): ByteArray {
        val content = ByteArray(bytes.size + 1)
        content[0] = 0
        System.arraycopy(bytes, 0, content, 1, bytes.size)
        return derTag(0x03, content)
    }

    private fun derOid(arcs: IntArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(arcs[0] * 40 + arcs[1])
        for (i in 2 until arcs.size) {
            var v = arcs[i]
            val enc = mutableListOf<Int>()
            enc.add(v and 0x7F)
            v = v ushr 7
            while (v > 0) {
                enc.add(0, (v and 0x7F) or 0x80)
                v = v ushr 7
            }
            enc.forEach { out.write(it) }
        }
        return derTag(0x06, out.toByteArray())
    }

    private fun derUtf8String(s: String): ByteArray = derTag(0x0C, s.toByteArray(Charsets.UTF_8))

    private fun derRdn(oid: IntArray, value: String): ByteArray =
        derSet(derSequence(derOid(oid), derUtf8String(value)))

    private fun derGeneralizedTime(date: Date): ByteArray {
        val fmt = SimpleDateFormat("yyyyMMddHHmmss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }
        return derTag(0x18, fmt.format(date).toByteArray(Charsets.US_ASCII))
    }
}
