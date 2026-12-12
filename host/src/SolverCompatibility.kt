package suwayomi.tachidesk.host

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import java.io.IOException

internal class SolverCompatibility(base: String) : Interceptor {
    private val endpoint = "${base.trimEnd('/')}/v1".toHttpUrlOrNull()

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        val body = request.body
        if (request.url != endpoint || request.method != "POST" || body == null || body.isOneShot() || body.isDuplex()) {
            return chain.proceed(request)
        }
        val buffer = Buffer()
        body.writeTo(buffer)
        val payload = try {
            Json.parseToJsonElement(buffer.readUtf8()).jsonObject
        } catch (_: IllegalArgumentException) {
            return chain.proceed(request)
        }
        val command = payload["cmd"]?.jsonPrimitive?.content ?: return chain.proceed(request)
        val proxy = (payload["proxy"] as? JsonObject)?.get("url")?.jsonPrimitive?.contentOrNull
        val call = if (proxy == null) request else request.newBuilder().header("X-Proxy-Server", proxy).build()
        val response = try {
            chain.proceed(call)
        } catch (error: IOException) {
            throw IOException("Cloudflare solver request failed: ${error.message}", error)
        }
        if (!response.isSuccessful) {
            response.close()
            throw IOException("Cloudflare solver returned HTTP ${response.code}")
        }
        val type = response.body.contentType()
        val text = response.body.string()
        val result = try {
            normalizeSolverResponse(command, text)
        } catch (error: IllegalArgumentException) {
            throw IOException("Invalid Cloudflare solver response", error)
        }
        return response.newBuilder().removeHeader("Content-Length").body(result.toResponseBody(type)).build()
    }
}

private fun normalizeSolverResponse(command: String, text: String): String {
    val result = Json.parseToJsonElement(text).jsonObject
    if (result["status"]?.jsonPrimitive?.content != "ok") throw IOException("Cloudflare solver reported failure")
    val solution = result["solution"]?.jsonObject ?: throw IOException("Missing solver solution")
    val message = result["message"]?.jsonPrimitive?.content.orEmpty()
    val clearance = solution["cookies"]?.jsonArray.orEmpty().any {
        it.jsonObject["name"]?.jsonPrimitive?.content == "cf_clearance" &&
            !it.jsonObject["value"]?.jsonPrimitive?.contentOrNull.isNullOrEmpty()
    }
    if (message == "Success" && !clearance) {
        if (command != "request.get") throw IOException("Byparr cannot return a non-GET response")
        if (solution["response"]?.jsonPrimitive?.contentOrNull.isNullOrBlank()) {
            throw IOException("Byparr returned no clearance cookie or page content")
        }
        return JsonObject(result + ("message" to JsonPrimitive("Challenge not detected!"))).toString()
    }
    return text
}
