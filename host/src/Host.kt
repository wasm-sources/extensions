package suwayomi.tachidesk.host

import android.content.Context
import androidx.preference.Preference
import androidx.preference.PreferenceScreen
import eu.kanade.tachiyomi.network.GET
import eu.kanade.tachiyomi.network.awaitSuccess
import eu.kanade.tachiyomi.source.ConfigurableSource
import eu.kanade.tachiyomi.source.Source
import eu.kanade.tachiyomi.source.SourceFactory
import eu.kanade.tachiyomi.source.model.SChapter
import eu.kanade.tachiyomi.source.model.SManga
import eu.kanade.tachiyomi.source.online.HttpSource
import eu.kanade.tachiyomi.source.sourcePreferences
import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.CacheControl
import suwayomi.tachidesk.manga.impl.extension.Extension
import suwayomi.tachidesk.manga.impl.util.AndroidManifestParser
import suwayomi.tachidesk.manga.impl.util.PackageTools
import suwayomi.tachidesk.manga.impl.util.network.isHostUnreachable
import uy.kohesive.injekt.Injekt
import uy.kohesive.injekt.api.get
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Path
import kotlin.io.path.nameWithoutExtension
import java.util.concurrent.ConcurrentHashMap
import java.util.zip.ZipFile

class Host(
    private val writer: ResponseWriter,
    private val extensionsRoot: String,
) {
    private val sourceCache = ConcurrentHashMap<Long, Source>()
    private val sourceJars = ConcurrentHashMap<Long, String>()
    private val screens = ConcurrentHashMap<Long, PreferenceScreen>()
    private val context: Context by lazy { Injekt.get<Context>() }

    suspend fun handle(
        method: String,
        params: JsonObject,
    ): JsonElement? =
        when (method) {
            "host.hello" -> hello()
            "apk.inspect" -> apkInspect(params)
            "apk.toJar" -> apkToJar(params)
            "jar.inspect" -> jarInspect(params)
            "jar.prepare" -> jarPrepare(params)
            "ext.load" -> extLoad(params)
            "ext.unload" -> extUnload(params)
            "source.info" -> sourceInfo(params)
            "source.popular" -> listPage(params, latest = false)
            "source.latest" -> listPage(params, latest = true)
            "source.search" -> search(params)
            "source.filters" -> filters(params)
            "source.mangaUpdate" -> mangaUpdate(params)
            "source.prepareChapters" -> prepareChapters(params)
            "source.urls" -> urls(params)
            "source.pageList" -> pageList(params)
            "source.imageUrl" -> imageUrl(params)
            "source.fetchImage" -> fetchImage(params)
            "source.fetchThumbnail" -> fetchThumbnail(params)
            "source.preferences" -> preferences(params)
            "source.setPreference" -> setPreference(params)
            "webview.open", "webview.close" -> throw RpcException(-32004, "webview is not supported by this host", null)
            else -> throw RpcException(-32601, "Method not found: $method", null)
        }

    suspend fun notify(
        method: String,
        params: JsonObject,
    ) {}

    private fun hello(): JsonObject =
        buildJsonObject {
            put("protocol", 1)
            put("hostVersion", hostVersion())
        }

    private fun apkInspect(params: JsonObject): JsonObject {
        val info = PackageTools.getPackageInfo(Path.of(requiredString(params, "apkPath")))
        val meta = info.applicationInfo.metaData
        return buildJsonObject {
            put("pkgName", info.packageName)
            put("versionName", info.versionName)
            put("versionCode", info.versionCode)
            put("label", info.applicationInfo.nonLocalizedLabel?.toString())
            put(
                "reqFeatures",
                buildJsonArray { info.reqFeatures.orEmpty().forEach { add(JsonPrimitive(it.name)) } },
            )
            put(
                "metaData",
                buildJsonObject { meta?.keySet()?.forEach { key -> put(key, meta.getString(key)) } },
            )
            put("signatureHash", PackageTools.getSignatureHash(info))
        }
    }

    private suspend fun apkToJar(params: JsonObject): JsonObject {
        val apk = Path.of(requiredString(params, "apkPath"))
        val jar =
            Extension.ExtensionPackage.Apk(apk, PackageTools.getPackageInfo(apk))
                .prepareJarAndIcons(Path.of(extensionsRoot))
        return buildJsonObject {
            put("jarPath", jar.toAbsolutePath().toString())
            put("assetsDir", apk.resolveSibling("${apk.nameWithoutExtension}_assets").toAbsolutePath().toString())
            put("iconPath", JsonNull)
        }
    }

    private fun jarInspect(params: JsonObject): JsonObject {
        val jar = Path.of(requiredString(params, "jarPath"))
        val manifest = parseJarManifest(jar)
        val metadata = Extension.ExtensionPackage.Jar(jar, manifest).metadata
        return buildJsonObject {
            put("pkgName", metadata.packageName)
            put("versionName", metadata.versionName)
            put("versionCode", metadata.versionCode)
            put("label", metadata.label)
            put(
                "reqFeatures",
                buildJsonArray { metadata.reqFeatures.forEach { add(JsonPrimitive(it)) } },
            )
            put(
                "metaData",
                buildJsonObject {
                    manifest.application?.metaData.orEmpty().forEach { entry ->
                        put(entry.name, entry.value)
                    }
                },
            )
            put("signatureHash", JsonNull)
        }
    }

    private suspend fun jarPrepare(params: JsonObject): JsonObject {
        val jar = Path.of(requiredString(params, "jarPath"))
        val prepared =
            Extension.ExtensionPackage.Jar(jar, parseJarManifest(jar))
                .prepareJarAndIcons(Path.of(extensionsRoot))
        return buildJsonObject {
            put("jarPath", prepared.toAbsolutePath().toString())
            put("assetsDir", jar.resolveSibling("${jar.nameWithoutExtension}_assets").toAbsolutePath().toString())
            put("iconPath", JsonNull)
        }
    }

    private fun parseJarManifest(jar: Path): AndroidManifestParser.AndroidManifest =
        ZipFile(jar.toFile()).use { zip ->
            val entry = zip.getEntry("AndroidManifest.xml") ?: throw RpcException(-32000, "AndroidManifest.xml not found in $jar", null)
            zip.getInputStream(entry).use { AndroidManifestParser.parse(it) }
        }

    private suspend fun extLoad(params: JsonObject): JsonArray {
        val jarPath = requiredString(params, "jarPath")
        val className = requiredString(params, "className")
        val sources = loadJar(jarPath, className)
        return buildJsonArray { sources.forEach { add(sourceInfoToJson(it)) } }
    }

    private fun extUnload(params: JsonObject): JsonNull {
        val ids = (params["sourceIds"] as? JsonArray)?.mapNotNull { it.optLong() } ?: emptyList()
        ids.forEach {
            sourceCache.remove(it)
            sourceJars.remove(it)
            screens.remove(it)
        }
        params["jarPath"]?.optString()?.let { jarPath ->
            PackageTools.jarLoaderMap.remove(File(jarPath).absolutePath)?.close()
        }
        return JsonNull
    }

    private suspend fun sourceInfo(params: JsonObject): JsonObject =
        sourceInfoToJson(resolveSource(sourceId(params), params))

    private suspend fun listPage(
        params: JsonObject,
        latest: Boolean,
    ): JsonElement {
        val source = resolveSource(sourceId(params), params)
        val page = pageNumber(params)
        val result = if (latest) source.getLatestUpdates(page) else source.getPopularManga(page)
        return mangasPageToJson(result)
    }

    private suspend fun search(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        val filterList = source.getFilterList()
        applyFilterChanges(filterList, filterChangesFromJson(params["filters"] as? JsonArray))
        val query = params["query"]?.optString() ?: ""
        return mangasPageToJson(source.getSearchManga(pageNumber(params), query, filterList))
    }

    private suspend fun filters(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        return filtersToJson(source.getFilterList())
    }

    private suspend fun mangaUpdate(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        val manga = smangaFromJson(requiredObject(params, "manga"))
        val chapters = chaptersParam(params)
        val fetchDetails = params["fetchDetails"]?.optBool() ?: false
        val fetchChapters = params["fetchChapters"]?.optBool() ?: false
        val fetchRelated = params["fetchRelated"]?.optBool() ?: false
        return buildJsonObject {
            if (!fetchDetails) put("manga", smangaToJson(manga))
            if (!fetchChapters) put("chapters", chaptersToJson(chapters))
            if (!fetchDetails && !fetchChapters && !fetchRelated) return@buildJsonObject
            val update = source.getMangaUpdate(manga, chapters, fetchDetails, fetchChapters)
            if (fetchDetails) put("manga", smangaToJson(update.resolveManga()))
            if (fetchChapters) put("chapters", chaptersToJson(update.resolveChapters()))
            if (fetchRelated) {
                try {
                    update.resolveRelated()?.let { list ->
                        put("related", buildJsonArray { list.forEach { add(smangaToJson(it)) } })
                    }
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Exception) {
                    writer.notifyLog("warn", "Related manga unavailable: ${error.javaClass.simpleName}")
                }
            }
        }
    }

    @Suppress("DEPRECATION")
    private suspend fun prepareChapters(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        val manga = smangaFromJson(requiredObject(params, "manga"))
        val chapters = chaptersParam(params)
        if (source is HttpSource) chapters.forEach { source.prepareNewChapter(it, manga) }
        return chaptersToJson(chapters)
    }

    private suspend fun urls(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        val http = source as? HttpSource
        val manga = params["manga"]?.takeUnless { it is JsonNull }?.jsonObject?.let { smangaFromJson(it) }
        val chapters = chaptersParam(params)
        val mangaUrl = if (http != null && manga != null) runCatching { http.getMangaUrl(manga) }.getOrNull() else null
        val chapterUrls =
            if (http != null) {
                chapters.map { runCatching { http.getChapterUrl(it) }.getOrNull() }
            } else {
                chapters.map { null }
            }
        return buildJsonObject {
            put("mangaUrl", mangaUrl)
            put(
                "chapterUrls",
                buildJsonArray { chapterUrls.forEach { add(it?.let(::JsonPrimitive) ?: JsonNull) } },
            )
        }
    }

    private suspend fun pageList(params: JsonObject): JsonElement {
        val source = resolveSource(sourceId(params), params)
        return pagesToJson(source.getPageList(schapterFromJson(requiredObject(params, "chapter"))))
    }

    private suspend fun imageUrl(params: JsonObject): JsonElement {
        val http = httpSource(params)
        return JsonPrimitive(http.getImageUrl(pageFromJson(requiredObject(params, "page"))))
    }

    private suspend fun fetchImage(params: JsonObject): JsonObject {
        val http = httpSource(params)
        val page = pageFromJson(requiredObject(params, "page"))
        val dest = requiredString(params, "destPath")
        val token = params["progressToken"]?.optString()
        val response = http.getImage(page)
        response.use {
            val bytes = File(dest).outputStream().buffered().use { out -> copyBody(it.body.byteStream(), out, page, token) }
            return buildJsonObject {
                put("contentType", it.header("Content-Type"))
                put("bytes", bytes)
            }
        }
    }

    private suspend fun fetchThumbnail(params: JsonObject): JsonObject {
        val http = httpSource(params)
        val url = requiredString(params, "url")
        val dest = requiredString(params, "destPath")
        val response = fetchThumbnailResponse(http, url)
        response.use {
            val bytes = File(dest).outputStream().buffered().use { out -> copyBody(it.body.byteStream(), out, null, null) }
            return buildJsonObject {
                put("contentType", it.header("Content-Type"))
                put("bytes", bytes)
            }
        }
    }

    private suspend fun fetchThumbnailResponse(
        http: HttpSource,
        url: String,
    ) = try {
        http.client.newCall(GET(url, http.headers, CacheControl.FORCE_NETWORK)).awaitSuccess()
    } catch (e: eu.kanade.tachiyomi.network.HttpException) {
        throw RpcException(-32001, "HTTP ${e.code}", buildJsonObject { put("httpCode", e.code) })
    } catch (e: java.io.IOException) {
        throw RpcException(-32002, e.message ?: "IO error", buildJsonObject { put("hostUnreachable", e.isHostUnreachable()) })
    }

    private suspend fun preferences(params: JsonObject): JsonElement {
        val id = sourceId(params)
        val source = resolveSource(id, params)
        val screen = buildScreen(source) ?: return JsonArray(emptyList())
        screens[id] = screen
        return preferencesJson(screen)
    }

    private suspend fun setPreference(params: JsonObject): JsonElement {
        val id = sourceId(params)
        val source = resolveSource(id, params)
        val screen = screens[id] ?: buildScreen(source) ?: throw RpcException(-32000, "source is not configurable", null)
        screens[id] = screen
        val position = params["position"]?.optInt() ?: throw RpcException(-32602, "missing position", null)
        val preference = screen.preferences[position]
        if (preference.isEnabled) {
            val value = params["value"] ?: throw RpcException(-32602, "missing value", null)
            val newValue = convertPreferenceValue(preference, value)
            preference.saveNewValue(newValue)
            preference.callChangeListener(newValue)
            sourceCache.remove(id)
        }
        return preferencesJson(screen)
    }

    private fun buildScreen(source: Source): PreferenceScreen? {
        val configurable = source as? ConfigurableSource ?: return null
        val screen = PreferenceScreen(context)
        screen.sharedPreferences = configurable.sourcePreferences()
        configurable.setupPreferenceScreen(screen)
        return screen
    }

    private fun preferencesJson(screen: PreferenceScreen): JsonArray =
        buildJsonArray { screen.preferences.forEach { add(preferenceToJson(it)) } }

    private fun convertPreferenceValue(
        preference: Preference,
        value: JsonElement,
    ): Any =
        when (preference.defaultValueType) {
            "String" -> value.optString() ?: throw RpcException(-32602, "expected string value", null)
            "Boolean" -> value.optBool() ?: throw RpcException(-32602, "expected boolean value", null)
            "Set<String>" ->
                (value as? JsonArray)?.mapNotNull { it.optString() }?.toSet()
                    ?: throw RpcException(-32602, "expected string array value", null)
            else -> throw RpcException(-32000, "Unsupported type conversion", null)
        }

    private suspend fun httpSource(params: JsonObject): HttpSource =
        (resolveSource(sourceId(params), params) as? HttpSource)
            ?: throw RpcException(-32004, "source is not an HttpSource", null)

    private suspend fun resolveSource(
        id: Long,
        params: JsonObject,
    ): Source {
        sourceCache[id]?.let { return it }
        val jarPath = params["jarPath"]?.optString() ?: sourceJars[id]
        val className = params["className"]?.optString()
        if (jarPath != null && className != null) loadJar(jarPath, className)
        return sourceCache[id] ?: throw RpcException(-32003, "Source $id not found", null)
    }

    private suspend fun loadJar(
        jarPath: String,
        className: String,
    ): List<Source> {
        val instance =
            try {
                PackageTools.loadExtensionSources(Path.of(jarPath), className)
            } catch (e: Exception) {
                throw RpcException(-32003, "failed to load $className from $jarPath: ${e.message}", null)
            }
        val sources =
            when (instance) {
                is Source -> listOf(instance)
                is SourceFactory -> instance.createSources()
                else -> throw RpcException(-32003, "Unknown source class type! ${instance.javaClass}", null)
            }
        sources.forEach {
            sourceCache[it.id] = it
            sourceJars[it.id] = jarPath
        }
        return sources
    }

    private fun copyBody(
        input: InputStream,
        output: OutputStream,
        page: eu.kanade.tachiyomi.source.model.Page?,
        token: String?,
    ): Long {
        val buffer = ByteArray(8192)
        var total = 0L
        var last = Int.MIN_VALUE
        while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            output.write(buffer, 0, read)
            total += read
            val percent = page?.progress?.value
            if (token != null && percent != null && percent != last) {
                last = percent
                writer.notifyProgress(token, percent)
            }
        }
        output.flush()
        return total
    }

    private fun chaptersParam(params: JsonObject): List<SChapter> =
        (params["chapters"] as? JsonArray)?.map { schapterFromJson(it.jsonObject) } ?: emptyList()

    private fun chaptersToJson(chapters: List<SChapter>): JsonArray = buildJsonArray { chapters.forEach { add(schapterToJson(it)) } }

    private fun sourceId(params: JsonObject): Long =
        params["sourceId"]?.optLong() ?: throw RpcException(-32602, "missing sourceId", null)

    private fun pageNumber(params: JsonObject): Int =
        params["page"]?.optInt() ?: throw RpcException(-32602, "missing page", null)

    private fun requiredString(
        params: JsonObject,
        key: String,
    ): String = params[key]?.optString() ?: throw RpcException(-32602, "missing $key", null)

    private fun requiredObject(
        params: JsonObject,
        key: String,
    ): JsonObject = params[key]?.takeUnless { it is JsonNull }?.jsonObject ?: throw RpcException(-32602, "missing $key", null)
}