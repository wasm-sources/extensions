package suwayomi.tachidesk.host

import eu.kanade.tachiyomi.App
import eu.kanade.tachiyomi.createAppModule
import eu.kanade.tachiyomi.network.NetworkHelper
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.koin.core.context.startKoin
import org.koin.dsl.module
import suwayomi.tachidesk.manga.impl.extension.Extension
import suwayomi.tachidesk.manga.impl.util.network.isHostUnreachable
import suwayomi.tachidesk.server.ApplicationDirs
import suwayomi.tachidesk.server.LooperThread
import suwayomi.tachidesk.server.ServerConfig
import suwayomi.tachidesk.server.androidCompat
import suwayomi.tachidesk.server.serverConfig
import suwayomi.tachidesk.server.util.ConfigTypeRegistration
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get
import xyz.nulldev.androidcompat.AndroidCompatInitializer
import xyz.nulldev.androidcompat.androidCompatModule
import xyz.nulldev.ts.config.CONFIG_PREFIX
import xyz.nulldev.ts.config.GlobalConfigManager
import xyz.nulldev.ts.config.configManagerModule
import xyz.nulldev.ts.config.initLoggerConfig
import java.io.File
import java.io.FileDescriptor
import java.io.FileOutputStream
import java.io.PrintStream
import java.util.concurrent.Executors

private const val HOST_VERSION = "2.4.2512"

fun main(args: Array<String>) {
    val dataRoot = args.getOrElse(0) { "${System.getProperty("user.dir")}/data" }
    val stdout = PrintStream(FileOutputStream(FileDescriptor.out), true, "UTF-8")
    System.setOut(PrintStream(FileOutputStream(FileDescriptor.err), true, "UTF-8"))
    initContext(dataRoot)
    val writer = ResponseWriter(stdout)
    runLoop(writer, Host(writer, ApplicationDirs(dataRoot).extensionsRoot))
    System.out.println("extension-host: stdin closed, exiting")
}

private fun initContext(dataRoot: String) {
    System.setProperty("$CONFIG_PREFIX.server.rootDir", dataRoot)

    LooperThread().apply { isDaemon = true }.start()

    ConfigTypeRegistration.registerCustomTypes()
    GlobalConfigManager.registerModule(ServerConfig.register { GlobalConfigManager.config })

    val applicationDirs = ApplicationDirs(dataRoot)
    initLoggerConfig(
        applicationDirs.dataRoot,
        serverConfig.maxLogFiles.value,
        serverConfig.maxLogFileSize.value,
        serverConfig.maxLogFolderSize.value,
    )

    listOf(
        applicationDirs.dataRoot,
        applicationDirs.extensionsRoot,
        applicationDirs.extensionsRoot + "/icon",
    ).forEach { File(it).mkdirs() }

    val app = App()
    startKoin {
        modules(
            createAppModule(app),
            androidCompatModule(),
            configManagerModule(),
            module { single { applicationDirs } },
        )
    }

    AndroidCompatInitializer().init()
    androidCompat.startApp(app)
    Extension.cleanupExtensionFiles()
    Injekt.get<NetworkHelper>()
    installHttpInterceptors()
}

private fun runLoop(
    writer: ResponseWriter,
    host: Host,
) {
    val json = Json { ignoreUnknownKeys = true }
    val reader = System.`in`.bufferedReader(Charsets.UTF_8)
    val executor = Executors.newCachedThreadPool()

    while (true) {
        val line = reader.readLine() ?: break
        if (line.isBlank()) continue

        val request =
            try {
                json.parseToJsonElement(line).jsonObject
            } catch (_: Exception) {
                writer.parseError()
                continue
            }
        dispatch(host, request, writer, executor)
    }
    executor.shutdown()
}

private fun dispatch(
    host: Host,
    request: JsonObject,
    writer: ResponseWriter,
    executor: java.util.concurrent.ExecutorService,
) {
    val id = request["id"]
    val method = request["method"]?.jsonPrimitive?.contentOrNull
    if (method == null) {
        writer.error(id, -32600, "Invalid Request", null)
        return
    }
    val params = request["params"] as? JsonObject ?: JsonObject(emptyMap())
    if (id == null || id is JsonNull) {
        executor.submit { runBlocking { host.notify(method, params) } }
        return
    }
    executor.submit { respond(host, method, params, id, writer) }
}

private fun respond(
    host: Host,
    method: String,
    params: JsonObject,
    id: JsonElement,
    writer: ResponseWriter,
) {
    val result: JsonElement? =
        try {
            runBlocking { host.handle(method, params) }
        } catch (e: RpcException) {
            writer.error(id, e.code, e.message ?: "", e.data)
            return
        } catch (e: UnsupportedOperationException) {
            writer.error(id, -32004, e.message ?: "unsupported operation", null)
            return
        } catch (e: eu.kanade.tachiyomi.network.HttpException) {
            writer.error(id, -32001, e.message ?: "HTTP ${e.code}", buildJsonObject { put("httpCode", e.code) })
            return
        } catch (e: java.io.IOException) {
            writer.error(
                id,
                -32002,
                e.message ?: "IO error",
                buildJsonObject { put("hostUnreachable", e.isHostUnreachable()) },
            )
            return
        } catch (e: Throwable) {
            val message = "${e.javaClass.name}: ${e.message}"
            writer.notifyLog("error", message)
            writer.error(id, -32000, message, buildJsonObject { put("class", e.javaClass.name); put("message", e.message ?: "") })
            return
        }
    writer.success(id, result)
}

fun hostVersion(): String = HOST_VERSION

class ResponseWriter(
    private val out: PrintStream,
) {
    private val lock = Any()

    fun success(
        id: JsonElement,
        result: JsonElement?,
    ) = write(
        buildJsonObject {
            put("jsonrpc", "2.0")
            put("id", id)
            put("result", result ?: JsonNull)
        },
    )

    fun error(
        id: JsonElement?,
        code: Int,
        message: String,
        data: JsonElement?,
    ) = write(
        buildJsonObject {
            put("jsonrpc", "2.0")
            put("id", id ?: JsonNull)
            put(
                "error",
                buildJsonObject {
                    put("code", code)
                    put("message", message)
                    if (data != null) put("data", data)
                },
            )
        },
    )

    fun parseError() = write(
        buildJsonObject {
            put("jsonrpc", "2.0")
            put("id", JsonNull)
            put(
                "error",
                buildJsonObject {
                    put("code", -32700)
                    put("message", "Parse error")
                },
            )
        },
    )

    fun notify(
        method: String,
        params: JsonObject,
    ) = write(
        buildJsonObject {
            put("jsonrpc", "2.0")
            put("method", method)
            put("params", params)
        },
    )

    fun notifyLog(
        level: String,
        msg: String,
    ) = notify(
        "log",
        buildJsonObject {
            put("level", level)
            put("msg", msg)
        },
    )

    fun notifyProgress(
        token: String,
        percent: Int,
    ) = notify(
        "progress",
        buildJsonObject {
            put("progressToken", token)
            put("percent", percent)
        },
    )

    private fun write(payload: JsonObject) {
        synchronized(lock) {
            out.println(payload.toString())
            out.flush()
        }
    }
}