package eu.kanade.tachiyomi.source.model

import android.net.Uri
import eu.kanade.tachiyomi.network.ProgressListener
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonObject
import java.io.Serializable
import kotlin.time.Instant

@Suppress("UNUSED", "PropertyName")
interface SManga : Serializable {
    var url: String
    var title: String
    var altTitles: List<String>
    var thumbnail_url: String?
    var banner: String?
    var artist: String?
    var author: String?
    var status: Int
    var language: String?
    var originalLanguage: String?
    var contentRating: ContentRating?
    var rating: Rating?
    var description: String?
    @Deprecated("Provide SManga.genres instead")
    var genre: String?
    var genres: List<String>
        get() = genre.orEmpty().split(',').map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        set(value) { genre = value.joinToString(", ") }
    var externalLinks: List<ExternalLink>
    var extraInfo: List<ExtraInfo>
    var trackers: Map<Tracker, String>
    var stats: Stats
    var readingMode: ReadingMode?
    var update_strategy: UpdateStrategy
    var memo: JsonObject
    var initialized: Boolean

    fun copy(): SManga =
        SMangaImpl().also { copy ->
            copy.url = url
            copy.title = title
            copy.altTitles = altTitles
            copy.thumbnail_url = thumbnail_url
            copy.banner = banner
            copy.artist = artist
            copy.author = author
            copy.status = status
            copy.language = language
            copy.originalLanguage = originalLanguage
            copy.contentRating = contentRating
            copy.rating = rating
            copy.description = description
            copy.genre = genre
            wireGenres()?.let { copy.genres = it }
            copy.externalLinks = externalLinks
            copy.extraInfo = extraInfo
            copy.trackers = trackers
            copy.stats = stats
            copy.readingMode = readingMode
            copy.update_strategy = update_strategy
            copy.memo = memo
            copy.initialized = initialized
        }

    class Rating(
        val score: Int,
        val votes: Int? = null,
    )

    class ExternalLink(
        val label: String,
        val url: String,
        val language: String? = null,
    )

    class ExtraInfo(
        val label: String,
        val value: String,
    )

    enum class Tracker {
        AniList,
        Bangumi,
        Comick,
        Hikka,
        Kitsu,
        MangaBaka,
        MangaUpdates,
        MyAnimeList,
        Shikimori,
        AnimePlanet,
        NovelUpdates,
    }

    data class Stats(
        val views: Long? = null,
        val likes: Long? = null,
        val followers: Long? = null,
    )

    enum class ContentRating {
        Everyone,
        Teen,
        Mature,
        Adults,
    }

    enum class ReadingMode {
        RightToLeft,
        LeftToRight,
        LongStrip,
    }

    companion object {
        const val UNKNOWN = 0
        const val ONGOING = 1
        const val COMPLETED = 2
        const val LICENSED = 3
        const val PUBLISHING_FINISHED = 4
        const val CANCELLED = 5
        const val ON_HIATUS = 6
        const val DROPPED = 7
        const val UPCOMING = 8

        fun create(): SManga = SMangaImpl()
    }
}

internal fun SManga.wireGenres(): List<String>? =
    if (this is SMangaImpl) explicitGenres else genres

class SMangaImpl : SManga {
    override lateinit var url: String
    override lateinit var title: String
    override var altTitles: List<String> = emptyList()
    override var thumbnail_url: String? = null
    override var banner: String? = null
    override var artist: String? = null
    override var author: String? = null
    override var status: Int = 0
    override var language: String? = null
    override var originalLanguage: String? = null
    override var contentRating: SManga.ContentRating? = null
    override var rating: SManga.Rating? = null
    override var description: String? = null
    @Deprecated("Provide SManga.genres instead")
    override var genre: String? = null
    internal var explicitGenres: List<String>? = null
        private set
    override var genres: List<String>
        get() = explicitGenres ?: super.genres
        set(value) { explicitGenres = value }
    override var externalLinks: List<SManga.ExternalLink> = emptyList()
    override var extraInfo: List<SManga.ExtraInfo> = emptyList()
    override var trackers: Map<SManga.Tracker, String> = emptyMap()
    override var stats: SManga.Stats = SManga.Stats()
    override var readingMode: SManga.ReadingMode? = null
    override var update_strategy: UpdateStrategy = UpdateStrategy.ALWAYS_UPDATE
    override var memo: JsonObject = JsonObject(emptyMap())
    override var initialized: Boolean = false
}

@Suppress("UNUSED", "PropertyName")
interface SChapter : Serializable {
    var url: String
    var name: String
    var thumbnail: Thumbnail?
    var volume: String?
    var chapter_number: Float
    var number: String?
    @Deprecated("Provide SChapter.scanlators instead")
    var scanlator: String?
    var scanlators: List<String>
    var date_upload: Long
    var language: String?
    var contentAccess: ContentAccess
    var note: String?
    var stats: Stats
    var hasMusic: Boolean
    var memo: JsonObject

    fun copyFrom(other: SChapter) {
        url = other.url
        name = other.name
        thumbnail = other.thumbnail
        volume = other.volume
        chapter_number = other.chapter_number
        number = other.number
        scanlator = other.scanlator
        scanlators = other.scanlators
        date_upload = other.date_upload
        language = other.language
        contentAccess = other.contentAccess
        note = other.note
        stats = other.stats
        hasMusic = other.hasMusic
        memo = other.memo
    }

    class Thumbnail(
        val url: String,
        val aspectRatio: Double = 1.0,
    )

    data class Stats(
        val views: Long? = null,
        val likes: Long? = null,
    )

    sealed interface ContentAccess {
        data object Open : ContentAccess
        data object Unlocked : ContentAccess
        data object Locked : ContentAccess
        data class Scheduled(val unlockAt: Instant) : ContentAccess
    }

    companion object {
        fun create(): SChapter = SChapterImpl()
    }
}

class SChapterImpl : SChapter {
    override lateinit var url: String
    override lateinit var name: String
    override var thumbnail: SChapter.Thumbnail? = null
    override var volume: String? = null
    override var chapter_number: Float = -1f
    override var number: String? = null
    @Deprecated("Provide SChapter.scanlators instead")
    override var scanlator: String? = null
    override var scanlators: List<String> = emptyList()
    override var date_upload: Long = 0L
    override var language: String? = null
    override var contentAccess: SChapter.ContentAccess = SChapter.ContentAccess.Open
    override var note: String? = null
    override var stats: SChapter.Stats = SChapter.Stats()
    override var hasMusic: Boolean = false
    override var memo: JsonObject = JsonObject(emptyMap())
}

@Suppress("UNUSED")
open class Page(
    val index: Int,
    val url: String = "",
    var imageUrl: String? = null,
    @Transient var uri: Uri? = null,
) : ProgressListener {
    var musicKey: String? = null

    constructor() : this(0)

    constructor(
        url: String = "",
        imageUrl: String? = null,
        musicKey: String? = null,
    ) : this(0, url, imageUrl, null) {
        this.musicKey = musicKey
    }

    @Transient
    private val _progress = MutableStateFlow(0)

    val progress: StateFlow<Int> = _progress.asStateFlow()

    override fun update(
        bytesRead: Long,
        contentLength: Long,
        done: Boolean,
    ) {
        _progress.value =
            if (contentLength > 0) {
                (100 * bytesRead / contentLength).toInt()
            } else {
                -1
            }
    }
}

@Suppress("UNUSED")
class SMangaUpdate(
    val manga: suspend () -> SManga,
    val chapters: suspend () -> List<SChapter>,
    val related: (suspend () -> List<SManga>)? = null,
) {
    private var cachedManga: SManga? = null
    private var cachedChapters: List<SChapter>? = null

    constructor(
        manga: SManga,
        chapters: List<SChapter>,
    ) : this({ manga }, { chapters }, null) {
        cachedManga = manga
        cachedChapters = chapters
    }

    constructor(
        manga: SManga,
        chapters: List<SChapter>,
        related: List<SManga>? = null,
    ) : this({ manga }, { chapters }, related?.let { list -> suspend { list } }) {
        cachedManga = manga
        cachedChapters = chapters
    }

    constructor(
        manga: SManga,
        chapters: suspend () -> List<SChapter>,
        related: (suspend () -> List<SManga>)? = null,
    ) : this({ manga }, chapters, related) {
        cachedManga = manga
    }

    @JvmName("getManga")
    fun getMangaLegacy(): SManga = cachedManga ?: runBlocking { resolveManga() }

    @JvmName("getChapters")
    fun getChaptersLegacy(): List<SChapter> = cachedChapters ?: runBlocking { resolveChapters() }

    suspend fun resolveManga(): SManga = cachedManga ?: manga().also { cachedManga = it }

    suspend fun resolveChapters(): List<SChapter> = cachedChapters ?: chapters().also { cachedChapters = it }

    suspend fun resolveRelated(): List<SManga>? = related?.invoke()
}
