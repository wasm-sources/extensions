import com.sun.net.httpserver.HttpServer
import eu.kanade.tachiyomi.network.NetworkHelper
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get
import java.io.IOException
import java.net.InetSocketAddress
import java.nio.file.Files
import kotlin.system.exitProcess

fun main() {
    val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
    val base = "http://127.0.0.1:${server.address.port}"
    val root = Files.createTempDirectory("solver-test")
    Files.writeString(
        root.resolve("server.conf"),
        """
        server.flareSolverrEnabled = true
        server.flareSolverrUrl = "$base"
        server.flareSolverrAsResponseFallback = true
        """.trimIndent(),
    )
    server.createContext("/page") {
        it.responseHeaders.set("Server", "cloudflare")
        it.sendResponseHeaders(403, -1)
        it.close()
    }
    server.createContext("/v1") {
        val command = it.requestBody.readBytes().decodeToString()
        val message = if ("flaresolverr" in command) "Challenge not detected!" else "Success"
        val body = """
            {"status":"ok","message":"$message","version":"3.1.1","startTimestamp":1,"endTimestamp":2,
            "solution":{"url":"$base/page","status":200,"response":"<html>local</html>",
            "cookies":[],"userAgent":"Test","headers":{},"contentType":"text/html"}}
        """.trimIndent().toByteArray()
        it.responseHeaders.set("Content-Type", "application/json")
        it.sendResponseHeaders(200, body.size.toLong())
        it.responseBody.use { stream -> stream.write(body) }
    }
    server.start()
    try {
        Class.forName("suwayomi.tachidesk.host.MainKt")
            .getDeclaredMethod("initContext", String::class.java)
            .apply { isAccessible = true }
            .invoke(null, root.toString())
        val client = Injekt.get<NetworkHelper>().client
        for (provider in listOf("byparr", "flaresolverr")) {
            val request = Request.Builder().url("$base/page/$provider").build()
            client.newCall(request).execute().use {
                check(it.code == 200 && it.body.string() == "<html>local</html>")
            }
        }
        val post = Request.Builder().url("$base/page").post("a=b".toRequestBody()).build()
        val failure = runCatching { client.newCall(post).execute().close() }.exceptionOrNull()
        check(failure is IOException && failure.message.orEmpty().contains("non-GET"))
        println("Solver compatibility tests passed")
        exitProcess(0)
    } catch (error: Throwable) {
        error.printStackTrace()
        exitProcess(1)
    }
}
