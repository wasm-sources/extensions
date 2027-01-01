package hosttest

import eu.kanade.tachiyomi.source.model.Page
import eu.kanade.tachiyomi.source.model.SManga
import eu.kanade.tachiyomi.source.model.SMangaUpdate
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import suwayomi.tachidesk.host.HttpTape
import java.io.File
import java.io.IOException
import java.nio.file.Files

fun main() {
    val manga = SManga.create().apply { genre = " A, B, A, , " }
    check(manga.genres == listOf("A", "B"))
    val type = SManga::class.java
    val bridge = Class.forName("${type.name}\$DefaultImpls").getMethod("getGenres", type)
    check(bridge.invoke(null, manga) == manga.genres)
    check(type.getMethod("access\$getGenres\$jd", type).invoke(null, manga) == manga.genres)
    manga.genres = emptyList()
    check(manga.genres.isEmpty())
    check(Page::class.java.getConstructor().newInstance().url.isEmpty())
    val methods = SMangaUpdate::class.java.methods
    for (name in listOf("getManga", "getChapters", "getRelated")) {
        check(methods.any { it.name == name && it.returnType == Function1::class.java })
    }
    check(methods.any { it.name == "getManga" && it.returnType == type })
    check(methods.any { it.name == "getChapters" && it.returnType == List::class.java })
    println("PASS 1.6 and 1.7 model bridges")

    val dir = Files.createTempDirectory("test-tape").toFile()
    try {
        testRetry(dir)
    } finally {
        check(dir.deleteRecursively())
    }
}

private fun testRetry(dir: File) {
    val solver = "https://solver.invalid/proxy/v1".toHttpUrl()
    val request = Request.Builder().url("https://source.invalid/list").build()
    val solverRequest = Request.Builder().url(solver).build()
    var attempts = 0
    lateinit var client: OkHttpClient
    val builder = OkHttpClient.Builder()
        .addInterceptor { chain ->
            val response = chain.proceed(chain.request())
            if (response.code == 403) {
                response.close()
                client.newCall(solverRequest).execute().use { check(it.isSuccessful) }
                chain.proceed(chain.request())
            } else response
        }
        .addInterceptor { chain ->
            val solving = chain.request().url == solver
            val challenge = !solving && ++attempts == 1
            val text = when {
                solving -> """{"cf_clearance":"sensitive"}"""
                challenge -> "challenge"
                else -> "resolved"
            }
            Response.Builder()
                .request(chain.request())
                .protocol(Protocol.HTTP_1_1)
                .code(if (challenge) 403 else 200)
                .message("fixture")
                .header("SeT-Cookie", "sensitive")
                .header("Cookie", "sensitive")
                .header("AUTHORIZATION", "sensitive")
                .header("Proxy-Authorization", "sensitive")
                .header("X-Keep", "value")
                .body(text.toResponseBody())
                .build()
        }
    HttpTape(dir, false, solver).installOn(builder)
    client = builder.build()
    client.newCall(request).execute().use {
        check(it.header("Set-Cookie") == "sensitive")
        check(it.body.string() == "resolved")
    }
    check(attempts == 2)
    val files = dir.listFiles()!!.toList()
    check(files.size == 2 && files.none { "sensitive" in it.readText() })
    check(files.single { it.extension == "body" }.readText() == "resolved")
    val replay = OkHttpClient.Builder().addInterceptor { error("unexpected live request") }
    HttpTape(dir, true, solver).installOn(replay)
    client = replay.build()
    client.newCall(request).execute().use {
        check(it.code == 200 && it.body.string() == "resolved")
        check(it.header("X-Keep") == "value" && it.header("Set-Cookie") == null)
    }
    check(runCatching { client.newCall(solverRequest).execute().close() }.exceptionOrNull() is IOException)
    println("PASS challenge retry, private headers, solver exclusion and offline replay")
}
