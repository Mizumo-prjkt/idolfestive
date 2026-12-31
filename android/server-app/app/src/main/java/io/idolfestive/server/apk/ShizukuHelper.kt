package io.idolfestive.server.apk

import android.content.Context
import android.content.pm.PackageManager
import rikka.shizuku.Shizuku
import java.io.File

enum class ShizukuStatus(val label: String) {
    NotInstalled("Not installed"),
    NotRunning("Not running"),
    PermissionRequired("Permission needed"),
    Ready("Ready"),
}

data class ShizukuCommandResult(
    val ok: Boolean,
    val exitCode: Int,
    val output: String,
)

/**
 * Optional Shizuku bridge enabling 1-tap privileged APK installation (bypassing Play Protect
 * sideload prompts) and 1-tap Android 12+ Phantom Process Killer mitigation.
 *
 * Gracefully degrades when Shizuku is absent or stopped.
 */
object ShizukuHelper {
    const val REQUEST_CODE = 4001

    fun checkStatus(context: Context): ShizukuStatus {
        val installed = runCatching {
            context.packageManager.getPackageInfo("moe.shizuku.privileged.api", 0)
            true
        }.getOrDefault(false)
        if (!installed) return ShizukuStatus.NotInstalled

        val binderAlive = runCatching { Shizuku.pingBinder() }.getOrDefault(false)
        if (!binderAlive) return ShizukuStatus.NotRunning

        val granted = runCatching {
            !Shizuku.isPreV11() && Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        return if (granted) ShizukuStatus.Ready else ShizukuStatus.PermissionRequired
    }

    fun requestPermission() {
        runCatching {
            if (Shizuku.pingBinder() && !Shizuku.isPreV11()) {
                Shizuku.requestPermission(REQUEST_CODE)
            }
        }
    }

    private fun startShizukuProcess(cmd: Array<String>): Process {
        val method = Shizuku::class.java.getDeclaredMethod(
            "newProcess",
            Array<String>::class.java,
            Array<String>::class.java,
            String::class.java,
        )
        method.isAccessible = true
        return method.invoke(null, cmd, null, null) as Process
    }

    fun runShellCommand(command: String): ShizukuCommandResult {
        return try {
            val proc = startShizukuProcess(arrayOf("sh", "-c", command))
            val stdout = proc.inputStream.bufferedReader().readText().trim()
            val stderr = proc.errorStream.bufferedReader().readText().trim()
            val code = proc.waitFor()
            val combined = listOf(stdout, stderr).filter { it.isNotEmpty() }.joinToString("\n")
            ShizukuCommandResult(
                ok = code == 0,
                exitCode = code,
                output = combined.ifEmpty { if (code == 0) "OK" else "exit $code" },
            )
        } catch (t: Throwable) {
            ShizukuCommandResult(
                ok = false,
                exitCode = -1,
                output = "Shizuku execution error: ${t.message ?: t}",
            )
        }
    }

    /**
     * Applies Android 12 (`device_config`) and Android 12L/13+ (`settings`) Phantom Process
     * Killer mitigations in one tap over Shizuku.
     */
    fun applyPhantomProcessMitigation(): ShizukuCommandResult {
        val cmd = listOf(
            "settings put global settings_enable_monitor_phantom_procs false",
            "/system/bin/device_config set_sync_disabled_for_tests persistent",
            "/system/bin/device_config put activity_manager max_phantom_processes 2147483647",
        ).joinToString(" ; ")
        val res = runShellCommand(cmd)
        val verify = runShellCommand(
            "settings get global settings_enable_monitor_phantom_procs && /system/bin/device_config get activity_manager max_phantom_processes"
        )
        return ShizukuCommandResult(
            ok = res.ok || verify.ok,
            exitCode = if (res.ok) 0 else res.exitCode,
            output = "Applied phantom process settings.\nCurrent values:\n${verify.output}",
        )
    }

    /**
     * Installs an APK via Shizuku's privileged `pm install-create` / `install-write` / `install-commit`
     * session pipeline (streams directly over stdin without copying to `/data/local/tmp`).
     */
    fun installApk(apkFile: File): ShizukuCommandResult {
        if (!apkFile.isFile) {
            return ShizukuCommandResult(false, -1, "APK file not found: ${apkFile.absolutePath}")
        }
        val size = apkFile.length()
        val createRes = runShellCommand("pm install-create -r -S $size")
        if (!createRes.ok) {
            return ShizukuCommandResult(false, createRes.exitCode, "pm install-create failed: ${createRes.output}")
        }
        val sessionId = Regex("\\[(\\d+)]").find(createRes.output)?.groupValues?.getOrNull(1)
            ?: return ShizukuCommandResult(false, -1, "Could not parse install session ID from: ${createRes.output}")

        return try {
            val writeProc = startShizukuProcess(
                arrayOf("pm", "install-write", "-S", size.toString(), sessionId, "base.apk", "-")
            )
            apkFile.inputStream().use { inp ->
                writeProc.outputStream.use { out ->
                    inp.copyTo(out, bufferSize = 128 * 1024)
                    out.flush()
                }
            }
            val writeOut = writeProc.inputStream.bufferedReader().readText().trim()
            val writeErr = writeProc.errorStream.bufferedReader().readText().trim()
            val writeCode = writeProc.waitFor()
            if (writeCode != 0) {
                runShellCommand("pm install-abandon $sessionId")
                return ShizukuCommandResult(
                    false,
                    writeCode,
                    "pm install-write failed: ${listOf(writeOut, writeErr).filter { it.isNotEmpty() }.joinToString(" ")}",
                )
            }
            val commitRes = runShellCommand("pm install-commit $sessionId")
            if (commitRes.ok && commitRes.output.contains("Success", ignoreCase = true)) {
                ShizukuCommandResult(true, 0, "Installed successfully via Shizuku (session $sessionId).")
            } else {
                ShizukuCommandResult(false, commitRes.exitCode, "pm install-commit failed: ${commitRes.output}")
            }
        } catch (t: Throwable) {
            runShellCommand("pm install-abandon $sessionId")
            ShizukuCommandResult(false, -1, "Shizuku install failed: ${t.message ?: t}")
        }
    }
}
