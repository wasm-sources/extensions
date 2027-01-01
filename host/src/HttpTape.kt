package suwayomi.tachidesk.host

import eu.kanade.tachiyomi.network.NetworkHelper
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.Headers
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaTypeOrNull
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import suwayomi.tachidesk.server.serverConfig
import java.io.File
import java.io.IOException
import java.security.MessageDigest

class HttpTape(
    private val dir: File,
    private val replay: Boolean,
    private val solver: HttpUrl,
) : Interceptor {
    private val json = Json { prettyPrint = true }

    private val sensitive = setOf("set-cookie", "cookie", "authorization", "proxy-authorization")

    fun installOn(builder: OkHttpClient.Builder) {
        builder.interceptors().add(0, this)
    }

    private fun isSolver(url: HttpUrl): Boolean =
        solver.scheme == url.scheme && solver.host == url.host &&
            solver.port == url.port && solver.encodedPath.trimEnd('/') == url.encodedPath.trimEnd('/')

    private fun solverResponse(chain: Interceptor.Chain): Response {
        if (replay) throw IOException("tape: solver unavailable during replay")
        val response = try {
            chain.proceed(chain.request())
        } catch (error: IOException) {
            System.err.println("Solver failure: ${error.javaClass.simpleName}")
            throw error
        }
        if (!response.isSuccessful) {
            System.err.println("Solver failure: HTTP ${response.code}")
        } else {
            val preview = response.peekBody(4096).string()
            if (Regex("""^\s*\{\s*"status"\s*:\s*"error"\s*[,}]""").containsMatchIn(preview)) {
                System.err.println("Solver failure: solver returned an error")
            }
        }
        return response
    }

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        if (isSolver(request.url)) return solverResponse(chain)
        val exact = tapeName(request)
        val name = when {
            !replay || File(dir, "$exact.json").exists() -> exact
            else -> cachedRecording(request) ?: exact
        }
        val meta = File(dir, "$name.json")
        val body = File(dir, "$name.body")
        if (replay || meta.exists()) return play(request, meta, body)
        val response = chain.proceed(request)
        if (isSolver(response.request.url)) return response
        val bytes = response.body.bytes()
        dir.mkdirs()
        body.writeBytes(bytes)
        meta.writeText(
            json.encodeToString(
                kotlinx.serialization.json.JsonObject.serializer(),
                buildJsonObject {
                    put("method", request.method)
                    put("request", request.url.toString())
                    put("url", response.request.url.toString())
                    put("code", response.code)
                    put("message", response.message)
                    put(
                        "headers",
                        buildJsonArray {
                            response.headers.forEach { (key, value) ->
                                if (key.lowercase() !in sensitive) {
                                    add(buildJsonArray {
                                        add(JsonPrimitive(key))
                                        add(JsonPrimitive(value))
                                    })
                                }
                            }
                        },
                    )
                },
            ),
        )
        return response.newBuilder().body(bytes.toResponseBody(response.body.contentType())).build()
    }

    private fun play(
        request: Request,
        meta: File,
        body: File,
    ): Response {
        if (!meta.exists()) throw IOException("tape: no recording for ${request.method} ${request.url}")
        val m = json.parseToJsonElement(meta.readText()).jsonObject
        val headers =
            Headers.Builder().apply {
                m.getValue("headers").jsonArray.forEach { addUnsafeNonAscii(it.jsonArray[0].jsonPrimitive.content, it.jsonArray[1].jsonPrimitive.content) }
            }.build()
        return Response.Builder()
            .request(request.newBuilder().url(m.getValue("url").jsonPrimitive.content).build())
            .protocol(Protocol.HTTP_1_1)
            .code(m.getValue("code").jsonPrimitive.int)
            .message(m.getValue("message").jsonPrimitive.content)
            .headers(headers)
            .body(body.readBytes().toResponseBody(headers["Content-Type"]?.toMediaTypeOrNull()))
            .build()
    }

    private fun cacheKey(url: okhttp3.HttpUrl): String? {
        val parameter = when (url.host) {
            "api.mangak.io", "api.comizy.io", "api.toontop.io" -> {
                if (!url.encodedPath.matches(Regex("/titles/[^/]+/chapters"))) return null
                "cv"
            }
            "hipapi1.s3file.top" -> {
                if (url.encodedPath !in setOf("/v1/mangas", "/v1/manga/chapters")) return null
                "_"
            }
            "astral-manga.fr" -> {
                if (url.pathSegments.first() != "manga") return null
                "_"
            }
            "www.xasiat.com" -> {
                if (url.encodedPath != "/search/search" && url.pathSegments.first() != "albums") return null
                "_"
            }
            else -> return null
        }
        val value = url.queryParameterValues(parameter).singleOrNull() ?: return null
        if (!value.matches(Regex("[0-9]{13}"))) return null
        return url.newBuilder().removeAllQueryParameters(parameter).build().toString()
    }

    private fun cachedRecording(request: Request): String? {
        if (request.method != "GET") return null
        val key = cacheKey(request.url) ?: return null
        val matches = dir.listFiles().orEmpty().mapNotNull { file ->
            if (file.extension != "json" || !file.name.startsWith("${request.url.host}-")) return@mapNotNull null
            val meta = json.parseToJsonElement(file.readText()).jsonObject
            val url = meta.getValue("request").jsonPrimitive.content.toHttpUrlOrNull() ?: return@mapNotNull null
            if (meta.getValue("method").jsonPrimitive.content != "GET" || cacheKey(url) != key) return@mapNotNull null
            file.nameWithoutExtension to meta.getValue("code").jsonPrimitive.int
        }.sortedBy { it.first }
        val (first, status) = matches.firstOrNull() ?: return null
        if (status != 200 && status != 404 && !(request.url.host == "hipapi1.s3file.top" && status == 400)) return null
        val body = File(dir, "$first.body").toPath()
        for ((name, code) in matches.drop(1)) {
            if (code != status || java.nio.file.Files.mismatch(body, File(dir, "$name.body").toPath()) != -1L) return null
        }
        return first
    }

    private fun tapeName(request: Request): String {
        val buffer = Buffer()
        val body = request.body
        if (body is MultipartBody && body.type == MultipartBody.FORM) {
            val form = MultipartBody.Builder("recorded-form-boundary").setType(body.type)
            body.parts.forEach { form.addPart(it) }
            form.build().writeTo(buffer)
        } else {
            body?.writeTo(buffer)
        }
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update("${request.method} ${request.url}\n".toByteArray())
        digest.update(buffer.readByteArray())
        val hex = digest.digest().joinToString("") { "%02x".format(it) }.take(16)
        return "${request.url.host}-$hex"
    }
}

fun installHttpTape() {
    val dir = System.getenv("HOST_HTTP_TAPE") ?: return
    val replay = System.getenv("HOST_HTTP_TAPE_MODE") == "replay"
    val network = uy.kohesive.injekt.Injekt.getInstance<NetworkHelper>(NetworkHelper::class.java)
    val builder =
        NetworkHelper::class.java.getDeclaredMethod("getBaseClientBuilder").let {
            it.isAccessible = true
            it.invoke(network) as OkHttpClient.Builder
        }
    val solver = "${serverConfig.flareSolverrUrl.value.trimEnd('/')}/v1".toHttpUrl()
    HttpTape(File(dir), replay, solver).installOn(builder)
    val client = builder.build()
    NetworkHelper::class.java.getDeclaredField("client\$delegate").apply { isAccessible = true }.set(network, lazyOf(client))
}
