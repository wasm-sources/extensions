package suwayomi.tachidesk.host

import androidx.preference.CheckBoxPreference
import androidx.preference.EditTextPreference
import androidx.preference.ListPreference
import androidx.preference.MultiSelectListPreference
import androidx.preference.Preference
import androidx.preference.SwitchPreferenceCompat
import eu.kanade.tachiyomi.source.Source
import eu.kanade.tachiyomi.source.model.Filter
import eu.kanade.tachiyomi.source.model.MangasPage
import eu.kanade.tachiyomi.source.model.Page
import eu.kanade.tachiyomi.source.model.SChapter
import eu.kanade.tachiyomi.source.model.SManga
import eu.kanade.tachiyomi.source.model.UpdateStrategy
import eu.kanade.tachiyomi.source.model.wireGenres
import eu.kanade.tachiyomi.source.online.HttpSource
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import kotlin.time.Instant

internal fun smangaToJson(manga: SManga): JsonObject =
    buildJsonObject {
        put("url", safe { manga.url })
        put("title", safe { manga.title })
        put("thumbnail_url", safe { manga.thumbnail_url })
        put("artist", safe { manga.artist })
        put("author", safe { manga.author })
        put("description", safe { manga.description })
        put("genre", safe { manga.genre })
        put("status", safe { manga.status } ?: 0)
        put("update_strategy", safe { manga.update_strategy.name } ?: "ALWAYS_UPDATE")
        put("initialized", safe { manga.initialized } ?: false)
        put("memo", safe { manga.memo } ?: JsonObject(emptyMap()))
        safe { manga.altTitles }?.takeIf { it.isNotEmpty() }?.let { list ->
            put("alt_titles", buildJsonArray { list.forEach { add(JsonPrimitive(it)) } })
        }
        safe { manga.banner }?.let { put("banner", it) }
        safe { manga.language }?.let { put("language", it) }
        safe { manga.originalLanguage }?.let { put("original_language", it) }
        safe { manga.contentRating }?.let { put("content_rating", contentRatingToJson(it)) }
        safe { manga.rating }?.let { rating ->
            put(
                "rating",
                buildJsonObject {
                    put("score", rating.score)
                    rating.votes?.let { put("votes", it) }
                },
            )
        }
        safe { manga.wireGenres() }?.takeIf { it.isNotEmpty() }?.let { list ->
            put("genres", buildJsonArray { list.forEach { add(JsonPrimitive(it)) } })
        }
        safe { manga.externalLinks }?.takeIf { it.isNotEmpty() }?.let { list ->
            put(
                "external_links",
                buildJsonArray {
                    list.forEach { link ->
                        add(
                            buildJsonObject {
                                put("label", link.label)
                                put("url", link.url)
                                link.language?.let { put("language", it) }
                            },
                        )
                    }
                },
            )
        }
        safe { manga.extraInfo }?.takeIf { it.isNotEmpty() }?.let { list ->
            put(
                "extra_info",
                buildJsonArray {
                    list.forEach { info ->
                        add(
                            buildJsonObject {
                                put("label", info.label)
                                put("value", info.value)
                            },
                        )
                    }
                },
            )
        }
        safe { manga.trackers }?.takeIf { it.isNotEmpty() }?.let { map ->
            put(
                "trackers",
                buildJsonObject {
                    map.entries.sortedBy { it.key.name }.forEach { (tracker, id) ->
                        put(tracker.name.lowercase(), id)
                    }
                },
            )
        }
        safe { manga.stats }?.takeIf { it.views != null || it.likes != null || it.followers != null }?.let { stats ->
            put(
                "stats",
                buildJsonObject {
                    stats.views?.let { put("views", it) }
                    stats.likes?.let { put("likes", it) }
                    stats.followers?.let { put("followers", it) }
                },
            )
        }
        safe { manga.readingMode }?.let { put("reading_mode", readingModeToJson(it)) }
    }

internal fun schapterToJson(chapter: SChapter): JsonObject =
    buildJsonObject {
        put("url", safe { chapter.url }.orEmpty())
        put("name", safe { chapter.name }.orEmpty())
        put("chapter_number", safe { chapter.chapter_number } ?: -1f)
        put("scanlator", safe { chapter.scanlator })
        put("date_upload", safe { chapter.date_upload } ?: 0L)
        put("memo", safe { chapter.memo } ?: JsonObject(emptyMap()))
        safe { chapter.thumbnail }?.let { thumb ->
            put(
                "thumbnail",
                buildJsonObject {
                    put("url", thumb.url)
                    put("aspectRatio", thumb.aspectRatio)
                },
            )
        }
        safe { chapter.volume }?.let { put("volume", it) }
        safe { chapter.number }?.let { put("number", it) }
        safe { chapter.scanlators }?.takeIf { it.isNotEmpty() }?.let { list ->
            put("scanlators", buildJsonArray { list.forEach { add(JsonPrimitive(it)) } })
        }
        safe { chapter.language }?.let { put("language", it) }
        when (val access = safe { chapter.contentAccess }) {
            null, is SChapter.ContentAccess.Open -> Unit
            is SChapter.ContentAccess.Unlocked -> put("content_access", buildJsonObject { put("type", "UNLOCKED") })
            is SChapter.ContentAccess.Locked -> put("content_access", buildJsonObject { put("type", "LOCKED") })
            is SChapter.ContentAccess.Scheduled ->
                put(
                    "content_access",
                    buildJsonObject {
                        put("type", "SCHEDULED")
                        put("unlockAtMs", access.unlockAt.toEpochMilliseconds())
                    },
                )
        }
        safe { chapter.note }?.let { put("note", it) }
        safe { chapter.stats }?.takeIf { it.views != null || it.likes != null }?.let { stats ->
            put(
                "stats",
                buildJsonObject {
                    stats.views?.let { put("views", it) }
                    stats.likes?.let { put("likes", it) }
                },
            )
        }
        if (safe { chapter.hasMusic } == true) {
            put("has_music", true)
        }
    }

private fun contentRatingToJson(rating: SManga.ContentRating): String =
    when (rating) {
        SManga.ContentRating.Everyone -> "EVERYONE"
        SManga.ContentRating.Teen -> "TEEN"
        SManga.ContentRating.Mature -> "MATURE"
        SManga.ContentRating.Adults -> "ADULTS"
    }

private fun readingModeToJson(mode: SManga.ReadingMode): String =
    when (mode) {
        SManga.ReadingMode.RightToLeft -> "RIGHT_TO_LEFT"
        SManga.ReadingMode.LeftToRight -> "LEFT_TO_RIGHT"
        SManga.ReadingMode.LongStrip -> "LONG_STRIP"
    }

internal fun mangasPageToJson(page: MangasPage): JsonObject =
    buildJsonObject {
        put("mangas", buildJsonArray { page.mangas.forEach { add(smangaToJson(it)) } })
        put("hasNextPage", page.hasNextPage)
    }

internal fun pagesToJson(pages: List<Page>): JsonArray =
    buildJsonArray {
        pages.forEach { page ->
            add(
                buildJsonObject {
                    put("index", page.index)
                    put("url", page.url)
                    put("imageUrl", page.imageUrl)
                    page.musicKey?.let { put("musicKey", it) }
                },
            )
        }
    }

internal fun filterToJson(filter: Filter<*>): JsonObject =
    when (filter) {
        is Filter.Header -> buildJsonObject {
            put("type", "Header")
            put("name", filter.name)
        }
        is Filter.Separator -> buildJsonObject {
            put("type", "Separator")
            put("name", filter.name)
        }
        is Filter.Select<*> -> buildJsonObject {
            put("type", "Select")
            put("name", filter.name)
            put("values", buildJsonArray { filter.displayValues.forEach { add(JsonPrimitive(it)) } })
            put("default", filter.state)
        }
        is Filter.Text -> buildJsonObject {
            put("type", "Text")
            put("name", filter.name)
            put("default", filter.state)
        }
        is Filter.CheckBox -> buildJsonObject {
            put("type", "CheckBox")
            put("name", filter.name)
            put("default", filter.state)
        }
        is Filter.TriState -> buildJsonObject {
            put("type", "TriState")
            put("name", filter.name)
            put(
                "default",
                when (filter.state) {
                    Filter.TriState.STATE_INCLUDE -> "INCLUDE"
                    Filter.TriState.STATE_EXCLUDE -> "EXCLUDE"
                    else -> "IGNORE"
                },
            )
        }
        is Filter.Sort -> buildJsonObject {
            put("type", "Sort")
            put("name", filter.name)
            put("values", buildJsonArray { filter.values.forEach { add(JsonPrimitive(it)) } })
            val selection = filter.state
            put(
                "default",
                if (selection == null) {
                    JsonNull
                } else {
                    buildJsonObject {
                        put("index", selection.index)
                        put("ascending", selection.ascending)
                    }
                },
            )
        }
        is Filter.Group<*> -> buildJsonObject {
            put("type", "Group")
            put("name", filter.name)
            put(
                "filters",
                buildJsonArray { filter.state.forEach { add(filterToJson(it as Filter<*>)) } },
            )
        }
        else -> throw RpcException(-32000, "unknown filter type ${filter.javaClass.name}", null)
    }

internal fun filtersToJson(filters: List<Filter<*>>): JsonArray = buildJsonArray { filters.forEach { add(filterToJson(it)) } }

internal fun preferenceToJson(preference: Preference): JsonObject =
    when (preference) {
        is SwitchPreferenceCompat -> preferenceJson("SwitchPreference", preference, preference.currentValue as Boolean, preference.defaultValue as Boolean)
        is CheckBoxPreference -> preferenceJson("CheckBoxPreference", preference, preference.currentValue as Boolean, preference.defaultValue as Boolean)
        is EditTextPreference -> buildJsonObject {
            basePreferenceFields(this, "EditTextPreference", preference)
            put("currentValue", (preference.currentValue as CharSequence?)?.toString())
            put("default", (preference.defaultValue as CharSequence?)?.toString())
            put("dialogTitle", preference.dialogTitle?.toString())
            put("dialogMessage", preference.dialogMessage?.toString())
            put("text", preference.text)
        }
        is ListPreference -> buildJsonObject {
            basePreferenceFields(this, "ListPreference", preference)
            put("currentValue", (preference.currentValue as CharSequence?)?.toString())
            put("default", (preference.defaultValue as CharSequence?)?.toString())
            put("entries", buildJsonArray { preference.entries.forEach { add(JsonPrimitive(it.toString())) } })
            put("entryValues", buildJsonArray { preference.entryValues.forEach { add(JsonPrimitive(it.toString())) } })
        }
        is MultiSelectListPreference -> buildJsonObject {
            basePreferenceFields(this, "MultiSelectListPreference", preference)
            put(
                "currentValue",
                (preference.currentValue as Collection<*>?)?.let { values ->
                    buildJsonArray { values.forEach { add(JsonPrimitive(it.toString())) } }
                } ?: JsonNull,
            )
            put(
                "default",
                (preference.defaultValue as Collection<*>?)?.let { values ->
                    buildJsonArray { values.forEach { add(JsonPrimitive(it.toString())) } }
                } ?: JsonNull,
            )
            put("dialogTitle", preference.dialogTitle?.toString())
            put("dialogMessage", preference.dialogMessage?.toString())
            put("entries", buildJsonArray { preference.entries.forEach { add(JsonPrimitive(it.toString())) } })
            put("entryValues", buildJsonArray { preference.entryValues.forEach { add(JsonPrimitive(it.toString())) } })
        }
        else -> throw RpcException(-32000, "unknown preference type ${preference.javaClass.name}", null)
    }

private fun preferenceJson(
    type: String,
    preference: Preference,
    current: Boolean,
    default: Boolean,
): JsonObject =
    buildJsonObject {
        basePreferenceFields(this, type, preference)
        put("currentValue", current)
        put("default", default)
    }

private fun basePreferenceFields(
    target: kotlinx.serialization.json.JsonObjectBuilder,
    type: String,
    preference: Preference,
) {
    target.put("type", type)
    target.put("key", preference.key)
    target.put("title", preference.title?.toString())
    target.put("summary", preference.summary?.toString())
    target.put("visible", preference.visible)
    target.put("enabled", preference.isEnabled)
}

internal fun sourceInfoToJson(source: Source): JsonObject =
    buildJsonObject {
        put("id", source.id)
        put("name", source.name)
        put("lang", source.lang)
        put("supportsLatest", source.supportsLatest)
        put("isConfigurable", source is eu.kanade.tachiyomi.source.ConfigurableSource)
        put("displayName", source.toString())
        put("baseUrl", runCatching { (source as? HttpSource)?.baseUrl }.getOrNull())
        put("homeUrl", runCatching { (source as? HttpSource)?.getHomeUrl() }.getOrNull())
    }

internal fun smangaFromJson(obj: JsonObject): SManga {
    val manga = SManga.create()
    obj["url"]?.optString()?.let { manga.url = it }
    obj["title"]?.optString()?.let { manga.title = it }
    manga.thumbnail_url = obj["thumbnail_url"]?.optString()
    manga.artist = obj["artist"]?.optString()
    manga.author = obj["author"]?.optString()
    manga.description = obj["description"]?.optString()
    manga.genre = obj["genre"]?.optString()
    manga.status = obj["status"]?.optInt() ?: 0
    manga.update_strategy = parseUpdateStrategy(obj["update_strategy"]?.optString())
    manga.initialized = obj["initialized"]?.optBool() ?: false
    manga.memo = obj["memo"]?.takeUnless { it is JsonNull }?.jsonObject ?: JsonObject(emptyMap())
    (obj["alt_titles"] as? JsonArray)?.mapNotNull { it.optString() }?.let { manga.altTitles = it }
    manga.banner = obj["banner"]?.optString()
    manga.language = obj["language"]?.optString()
    manga.originalLanguage = obj["original_language"]?.optString()
    manga.contentRating = parseContentRating(obj["content_rating"]?.optString())
    obj["rating"]?.takeUnless { it is JsonNull }?.jsonObject?.let { r ->
        r["score"]?.optInt()?.let { score -> manga.rating = SManga.Rating(score, r["votes"]?.optInt()) }
    }
    (obj["genres"] as? JsonArray)?.mapNotNull { it.optString() }?.let { manga.genres = it }
    (obj["external_links"] as? JsonArray)?.mapNotNull { el ->
        val link = el.jsonObject
        val label = link["label"]?.optString() ?: return@mapNotNull null
        val url = link["url"]?.optString() ?: return@mapNotNull null
        SManga.ExternalLink(label, url, link["language"]?.optString())
    }?.let { manga.externalLinks = it }
    (obj["extra_info"] as? JsonArray)?.mapNotNull { el ->
        val info = el.jsonObject
        val label = info["label"]?.optString() ?: return@mapNotNull null
        val value = info["value"]?.optString() ?: return@mapNotNull null
        SManga.ExtraInfo(label, value)
    }?.let { manga.extraInfo = it }
    obj["trackers"]?.takeUnless { it is JsonNull }?.jsonObject?.let { map ->
        manga.trackers = map.entries.mapNotNull { (k, v) ->
            val tracker = SManga.Tracker.entries.firstOrNull { it.name.equals(k, ignoreCase = true) } ?: return@mapNotNull null
            val id = v.optString() ?: return@mapNotNull null
            tracker to id
        }.toMap()
    }
    obj["stats"]?.takeUnless { it is JsonNull }?.jsonObject?.let { s ->
        manga.stats = SManga.Stats(s["views"]?.optLong(), s["likes"]?.optLong(), s["followers"]?.optLong())
    }
    manga.readingMode = parseReadingMode(obj["reading_mode"]?.optString())
    return manga
}

internal fun schapterFromJson(obj: JsonObject): SChapter {
    val chapter = SChapter.create()
    chapter.url = obj["url"]?.optString().orEmpty()
    chapter.name = obj["name"]?.optString().orEmpty()
    chapter.chapter_number = obj["chapter_number"]?.optFloat() ?: -1f
    chapter.scanlator = obj["scanlator"]?.optString()
    chapter.date_upload = obj["date_upload"]?.optLong() ?: 0L
    chapter.memo = obj["memo"]?.takeUnless { it is JsonNull }?.jsonObject ?: JsonObject(emptyMap())
    obj["thumbnail"]?.takeUnless { it is JsonNull }?.jsonObject?.let { t ->
        t["url"]?.optString()?.let { url ->
            chapter.thumbnail = SChapter.Thumbnail(url, t["aspectRatio"]?.optDouble() ?: 1.0)
        }
    }
    chapter.volume = obj["volume"]?.optString()
    chapter.number = obj["number"]?.optString()
    (obj["scanlators"] as? JsonArray)?.mapNotNull { it.optString() }?.let { chapter.scanlators = it }
    chapter.language = obj["language"]?.optString()
    obj["content_access"]?.takeUnless { it is JsonNull }?.jsonObject?.let { ca ->
        chapter.contentAccess = when (ca["type"]?.optString()) {
            "UNLOCKED" -> SChapter.ContentAccess.Unlocked
            "LOCKED" -> SChapter.ContentAccess.Locked
            "SCHEDULED" -> ca["unlockAtMs"]?.optLong()?.let {
                SChapter.ContentAccess.Scheduled(Instant.fromEpochMilliseconds(it))
            } ?: SChapter.ContentAccess.Locked
            else -> SChapter.ContentAccess.Open
        }
    }
    chapter.note = obj["note"]?.optString()
    obj["stats"]?.takeUnless { it is JsonNull }?.jsonObject?.let { s ->
        chapter.stats = SChapter.Stats(s["views"]?.optLong(), s["likes"]?.optLong())
    }
    chapter.hasMusic = obj["has_music"]?.optBool() ?: false
    return chapter
}

internal fun pageFromJson(obj: JsonObject): Page =
    Page(
        index = obj["index"]?.optInt() ?: 0,
        url = obj["url"]?.optString() ?: "",
        imageUrl = obj["imageUrl"]?.optString(),
    ).also { it.musicKey = obj["musicKey"]?.optString() }

private fun parseContentRating(value: String?): SManga.ContentRating? =
    when (value) {
        "EVERYONE" -> SManga.ContentRating.Everyone
        "TEEN" -> SManga.ContentRating.Teen
        "MATURE" -> SManga.ContentRating.Mature
        "ADULTS" -> SManga.ContentRating.Adults
        else -> null
    }

private fun parseReadingMode(value: String?): SManga.ReadingMode? =
    when (value) {
        "RIGHT_TO_LEFT" -> SManga.ReadingMode.RightToLeft
        "LEFT_TO_RIGHT" -> SManga.ReadingMode.LeftToRight
        "LONG_STRIP" -> SManga.ReadingMode.LongStrip
        else -> null
    }

internal fun JsonElement.optDouble(): Double? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.doubleOrNull

internal fun filterChangesFromJson(array: JsonArray?): List<FilterChange> =
    array?.map { changeFromJson(it.jsonObject) } ?: emptyList()

private fun changeFromJson(obj: JsonObject): FilterChange =
    FilterChange(
        position = obj["position"]?.optInt() ?: throw RpcException(-32602, "missing filter position", null),
        selectState = obj["selectState"]?.optInt(),
        textState = obj["textState"]?.optString(),
        checkBoxState = obj["checkBoxState"]?.optBool(),
        triState = obj["triState"]?.optString()?.let { TriState.valueOf(it) },
        sortState =
            obj["sortState"]?.takeUnless { it is JsonNull }?.jsonObject?.let {
                SortSelection(
                    it["index"]?.optInt() ?: throw RpcException(-32602, "missing sort index", null),
                    it["ascending"]?.optBool() ?: throw RpcException(-32602, "missing sort ascending", null),
                )
            },
        groupChange = obj["groupChange"]?.takeUnless { it is JsonNull }?.jsonObject?.let { changeFromJson(it) },
    )

private fun parseUpdateStrategy(value: String?): UpdateStrategy =
    if (value == null) UpdateStrategy.ALWAYS_UPDATE else UpdateStrategy.valueOf(value)

internal fun JsonElement.optString(): String? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.contentOrNull

internal fun JsonElement.optInt(): Int? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.intOrNull

internal fun JsonElement.optLong(): Long? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.longOrNull

internal fun JsonElement.optFloat(): Float? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.floatOrNull

internal fun JsonElement.optBool(): Boolean? = (this as? JsonPrimitive)?.takeUnless { it is JsonNull }?.booleanOrNull

private inline fun <T> safe(block: () -> T): T? = try { block() } catch (_: Exception) { null }

internal enum class TriState { IGNORE, INCLUDE, EXCLUDE }

internal data class SortSelection(val index: Int, val ascending: Boolean)

internal data class FilterChange(
    val position: Int,
    val selectState: Int?,
    val textState: String?,
    val checkBoxState: Boolean?,
    val triState: TriState?,
    val sortState: SortSelection?,
    val groupChange: FilterChange?,
)

internal fun applyFilterChanges(
    filterList: List<Filter<*>>,
    changes: List<FilterChange>,
) {
    changes.forEach { change ->
        when (val filter = filterList[change.position]) {
            is Filter.Header, is Filter.Separator -> Unit
            is Filter.Select<*> -> filter.state = change.selectState ?: throw RpcException(-32000, "Expected select state change at position ${change.position}", null)
            is Filter.Text -> filter.state = change.textState ?: throw RpcException(-32000, "Expected text state change at position ${change.position}", null)
            is Filter.CheckBox -> filter.state = change.checkBoxState ?: throw RpcException(-32000, "Expected checkbox state change at position ${change.position}", null)
            is Filter.TriState -> filter.state = change.triState?.ordinal ?: throw RpcException(-32000, "Expected tri state change at position ${change.position}", null)
            is Filter.Group<*> -> {
                @Suppress("UNCHECKED_CAST")
                val children = filter.state as List<Filter<*>>
                applyFilterChanges(children, listOf(change.groupChange ?: throw RpcException(-32000, "Expected group change at position ${change.position}", null)))
            }
            is Filter.Sort -> filter.state = change.sortState?.let { Filter.Sort.Selection(it.index, it.ascending) } ?: throw RpcException(-32000, "Expected sort state change at position ${change.position}", null)
        }
    }
}