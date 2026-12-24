Upstream sync: 216ab6d473

Compared with extensions-source at d39460e4fa; the source checkout was pulled to 216ab6d473.

Upstream extension directories in the delta: 135
Rust crates removed for upstream deletions: kagane, imanevilgod, lusttoon, streamexunoriginal, toonz, webtoonclub.
Rust updates applied:
- Standalone extensions (all 43 bumped crates audited): FSI Comics pt-BR & details/latest, Toomics ja/th & rename, LMTOS -> Nanase Project, Coolmic, DongmanManhua/NaverComic/ShonenSemanal/Webtoons deferred API features, plus all 9 remaining behavior-changed standalone crates (kodokustudio, yellownote, yiqiqimanhua, cosmicscansid, comix, mangablackcat, lectormonline, comicklive, toonkotsu). The other 21 bumped crates had only upstream Kotlin variable-rename commit 8d39d0ce0b (zero runtime behavior change) and 5 were icon-only.
- Theme engines & sites: iken (chapter thumbnails, shield cookie 403 retry, chapterPagesFromHtml for azora/nyxscans/vortexscans, removed hijalascans), loneseal (toImageUrl upload/proxy rewrites, dreamteamsscans domain, ainzscansid rename/domain/apiUrl), madara (named status/adult meta_query keys, built-in Thai relative dates, archivePathFromHome chapter/details path fixes, allporncomicsco /manga/+ajax migration, topcomicpornonet new theme selectors, removed manhuaus & montetai), catharsis (aedex UUID/memo & packedChapters xorshift unpacking), mangacatalog (slug URLs, /series/ & /chapters/ layout, 6 domain updates), komikindo (komikindoid domain), wpcomics (removed blkomik).
Existing local work was preserved on safety branch backup/pre-upstream-sync-20261223-193311.

New or renamed upstream extensions without Rust crates

- all/capibaratraductor
- all/dokibl
- all/gelbooru
- all/googledrive
- all/kaktustoon
- all/lunaranime
- all/luscious
- all/mangataro
- all/nsfwalbum
- all/onisaga
- all/onlyhaven
- all/xcomic
- ar/dilar
- en/allanime
- en/crunchyrollmanga
- en/iromanga
- en/manhuausunoriginal
- en/neonichiban
- en/tsukicomics
- es/kumanga
- fr/blackarmy
- id/Luvyaa
- id/holotoon
- ja/mangarawai
- pt/mangalivre
- pt/montetai
- pt/sakuramangas
- pt/spectralx
- ru/webofcomics
- th/nanomanga
- tr/juratempest
- uk/hentaiukr
- vi/hentaicube
- zh/kutoon

Changed existing Rust crates

- all/comicklive -> sources/comicklive
- all/fsicomics -> sources/fsicomics
- all/kodokustudio -> sources/kodokustudio
- all/peppercarrot -> sources/peppercarrot
- all/toomics -> sources/toomics
- all/yaoime -> sources/yaoime
- all/yellownote -> sources/yellownote
- en/comix -> sources/comix
- en/coolmic -> sources/coolmic
- en/extrafabulouscomics -> sources/extrafabulouscomics
- en/hentaifc -> sources/hentaifc
- en/hentainexus -> sources/hentainexus
- en/infinitescan -> sources/infinitescan
- en/otranslations -> sources/otranslations
- en/questionablecontent -> sources/questionablecontent
- en/theinterpretationofshadows -> sources/theinterpretationofshadows
- en/tinyview -> sources/tinyview
- en/toongrab -> sources/toongrab
- en/toonkotsu -> sources/toonkotsu
- en/warforrayuba -> sources/warforrayuba
- es/homocdrs -> sources/homocdrs
- es/ichijou -> sources/ichijou
- es/ikuhentai -> sources/ikuhentai
- es/lectormonline -> sources/lectormonline
- es/lmtoonline -> sources/lmtoonline
- es/manhwaweb -> sources/manhwaweb
- es/sinergiasincontrol -> sources/sinergiasincontrol
- es/tmohentaiunoriginal -> sources/tmohentaiunoriginal
- id/cosmicscansid -> sources/cosmicscansid
- ja/mechacomic -> sources/mechacomic
- pt/fenixproject -> sources/fenixproject
- pt/karikari -> sources/karikari
- pt/superecchi -> sources/superecchi
- th/manga168 -> sources/manga168
- th/mangablackcat -> sources/mangablackcat
- th/niceoppai -> sources/niceoppai
- vi/mangamori -> sources/mangamori
- zh/hanime1 -> sources/hanime1
- zh/yiqiqimanhua -> sources/yiqiqimanhua

All existing standalone crates and theme engines in this repository are synchronized with upstream 216ab6d473; only new/renamed upstream extensions without Rust crates (listed above) remain unported.
