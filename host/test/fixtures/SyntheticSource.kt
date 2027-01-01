package hosttest

import eu.kanade.tachiyomi.source.CatalogueSource
import eu.kanade.tachiyomi.source.model.Filter
import eu.kanade.tachiyomi.source.model.FilterList
import eu.kanade.tachiyomi.source.model.MangasPage
import eu.kanade.tachiyomi.source.model.Page
import eu.kanade.tachiyomi.source.model.SChapter
import eu.kanade.tachiyomi.source.model.SManga
import eu.kanade.tachiyomi.source.model.SMangaUpdate

class QueryFilter(
    name: String,
) : Filter.Text(name)

class SyntheticSource : CatalogueSource {
    override val id = 424242L
    override val name = "Synthetic"
    override val lang = "en"
    override val supportsLatest = true

    override fun toString(): String = "$name (${lang.uppercase()})"

    override fun getFilterList(): FilterList = FilterList(QueryFilter("Query"))

    override suspend fun getPopularManga(page: Int): MangasPage = pageOf("popular-$page")

    override suspend fun getLatestUpdates(page: Int): MangasPage = pageOf("latest-$page")

    override suspend fun getSearchManga(
        page: Int,
        query: String,
        filters: FilterList,
    ): MangasPage {
        val text = (filters[0] as Filter.Text).state
        return pageOf("search-$page-$query-$text")
    }

    override suspend fun getMangaUpdate(
        manga: SManga,
        chapters: List<SChapter>,
        fetchDetails: Boolean,
        fetchChapters: Boolean,
    ): SMangaUpdate {
        check(manga.url == "/callbacks")
        return SMangaUpdate(
            manga = {
                check(fetchDetails)
                manga.copy().apply {
                    title = "updated"
                    genres = listOf("A", "B")
                }
            },
            chapters = {
                check(fetchChapters)
                listOf(SChapter.create().apply { scanlators = listOf("group") })
            },
            related = {
                check(!fetchDetails)
                listOf(manga)
            },
        )
    }

    override suspend fun getPageList(chapter: SChapter): List<Page> = listOf(Page(0, "https://example.invalid/1.jpg", null))

    private fun pageOf(tag: String): MangasPage {
        val manga =
            SManga.create().apply {
                url = "/$tag"
                title = "Ünïcode 漫画 😀 $tag"
            }
        return MangasPage(listOf(manga), true)
    }
}
