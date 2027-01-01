import ctypes
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import TracebackType
from typing import NotRequired, Self, TextIO, TypeAlias, TypedDict, cast
from urllib.parse import urlsplit

JsonValue: TypeAlias = (
    bool | int | float | str | list["JsonValue"] | dict[str, "JsonValue"] | None
)
JsonObject: TypeAlias = dict[str, JsonValue]


class ExtConf(TypedDict):
    manga_index: NotRequired[int]
    chapter_index: NotRequired[int]
    skip_page_list: NotRequired[bool]
    fallback_manga: NotRequired[dict[str, str]]
    jar: str
    langs: list[str]
    query: str
    missing: dict[str, str]
    refresh_filters: NotRequired[bool]
    wait_for_filters: NotRequired[bool]
    wait_for_preferences_filters: NotRequired[bool]
    skip_search_query: NotRequired[bool]
    skip_select: NotRequired[bool]
    skip_sort: NotRequired[list[int]]


HERE = Path(__file__).resolve().parent
BUILD = HERE.parents[1] / "host/build"
if "SUWAYOMI_SERVER" in os.environ:
    server = Path(os.environ["SUWAYOMI_SERVER"])
    SERVER_JAR = server / "server/build/Suwayomi-Server-v2.4.2512.jar"
    HOST_JAR = server / "rust/extension-host/build/extension-host.jar"
else:
    SERVER_JAR = Path(
        os.environ.get("SERVER_JAR", BUILD / "Suwayomi-Server-v2.4.2373.jar")
    )
    HOST_JAR = BUILD / "extension-host.jar"
SEP = ";" if os.name == "nt" else ":"

EXTS: dict[str, ExtConf] = {
    "lectorhentai": {
        "jar": "tachiyomi-all.lectorhentai-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jiulingmanhua": {
        "jar": "tachiyomi-zh.jiulingmanhua-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaislayer": {
        "jar": "tachiyomi-ar.hentaislayer-v1.6.1.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamulti": {
        "jar": "tachiyomi-all.mangamulti-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaclub": {
        "jar": "tachiyomi-all.mangaclub-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuadui": {
        "jar": "tachiyomi-zh.manhuadui-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jiuermanhua": {
        "jar": "tachiyomi-zh.jiuermanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "valirscans": {
        "jar": "tachiyomi-en.valirscans-v1.6.34.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "noveldex": {
        "jar": "tachiyomi-en.noveldex-v1.6.12.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kaynscans": {
        "jar": "tachiyomi-en.kaynscans-v1.6.43.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "elftoon": {
        "jar": "tachiyomi-en.elftoon-v1.6.16.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "drakescans": {
        "jar": "tachiyomi-en.drakescans-v1.6.60.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "divascans": {
        "jar": "tachiyomi-en.divascans-v1.6.37.jar",
        "langs": ["en"],
        "query": "love",
        "refresh_filters": True,
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vinnieveritas": {
        "jar": "tachiyomi-all.vinnieVeritas-v1.6.1.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dynastyscans": {
        "jar": "tachiyomi-en.dynasty-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangablackcat": {
        "jar": "tachiyomi-th.onemanga-v1.6.2.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pornhwa18": {
        "jar": "tachiyomi-id.pornhwa18-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ikiru": {
        "jar": "tachiyomi-id.mangatale-v1.6.66.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "punkrecords": {
        "jar": "tachiyomi-all.littlegarden-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabab": {
        "jar": "tachiyomi-ar.arabhentai-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "silentquill": {
        "jar": "tachiyomi-en.armageddon-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zealplane": {
        "jar": "tachiyomi-all.zealplane-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thrivemoe": {
        "jar": "tachiyomi-id.thrivemoe-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yuriisland": {
        "jar": "tachiyomi-es.yuriisland-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webfandom": {
        "jar": "tachiyomi-ru.webfandom-v1.6.1.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "huakacomic": {
        "jar": "tachiyomi-zh.huakacomic-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fropi": {
        "jar": "tachiyomi-en.fropi-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cloudinsect": {
        "jar": "tachiyomi-all.cloudinsect-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rutoki": {
        "jar": "tachiyomi-ru.rutoki-v1.6.0.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaifox": {
        "jar": "tachiyomi-all.hentaifox-v1.6.22.jar",
        "langs": ["en", "all"],
        "query": "love",
        "missing": {"url": "/gallery/999999999/", "title": "missing"},
    },
    "comix": {
        "jar": "tachiyomi-en.comix-v1.6.71.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/title/zzzzz-missing", "title": "missing"},
    },
    "manhatok": {
        "jar": "tachiyomi-ar.manhatok-v1.6.20.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "/2099/01/zzzz-missing.html", "title": "missing"},
    },
    "duoscans": {
        "jar": "tachiyomi-pt.duoscans-v1.6.19.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "/2099/01/zzzz-missing.html", "title": "missing"},
    },
    "readichithewitchmangaonline": {
        "jar": "tachiyomi-en.readichithewitchmangaonline-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {
            "url": "https://ww2.readichithewitch.com/manga/zzzz-missing/",
            "title": "missing",
        },
    },
    "readberserkmanga": {
        "jar": "tachiyomi-en.readberserkmanga-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {
            "url": "https://readberserk.com/manga/zzzz-missing/",
            "title": "missing",
        },
    },
    "manhwaddict": {
        "jar": "tachiyomi-en.manhwaddict-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/manga/zzzz-missing/", "title": "missing"},
    },
    "yaoiscanme": {
        "jar": "tachiyomi-en.yaoiscanme-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/manga/zzzz-missing/", "title": "missing"},
    },
    "fmteam": {
        "jar": "tachiyomi-fr.fmteam-v1.6.10.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "/comics/zzzz-missing", "title": "missing"},
    },
    "phoenixscans": {
        "jar": "tachiyomi-it.phoenixscans-v1.6.10.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "/comics/zzzz-missing", "title": "missing"},
    },
    "deathtollscans": {
        "jar": "tachiyomi-en.deathtollscans-v1.6.7.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/series/zzzz-missing/", "title": "missing"},
    },
    "nifteam": {
        "jar": "tachiyomi-it.nifteam-v1.6.8.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "/series/zzzz-missing/", "title": "missing"},
    },
    "arhentai": {
        "jar": "tachiyomi-ar.arhentai-v1.6.62.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arabtaku": {
        "jar": "tachiyomi-ar.arabtaku-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shijiescans": {
        "jar": "tachiyomi-tr.shijiescans-v1.6.3.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arbxcomix": {
        "jar": "tachiyomi-ar.arbxcomix-v1.6.62.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "azora": {
        "jar": "tachiyomi-ar.azora-v1.6.78.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "orionscans": {
        "jar": "tachiyomi-en.orionscans-v1.6.29.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zinmanganet": {
        "jar": "tachiyomi-en.zinmanganet-v1.6.64.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zinmangaart": {
        "jar": "tachiyomi-en.zinmangaart-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thebeginningaftertheendmangaonline": {
        "jar": "tachiyomi-en.thebeginningaftertheendmangaonline-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ruridragonmangaonline": {
        "jar": "tachiyomi-en.ruridragonmangaonline-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readmanga18": {
        "jar": "tachiyomi-en.readmanga18-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doctruyen5s": {
        "jar": "tachiyomi-vi.doctruyen5s-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "guya": {
        "jar": "tachiyomi-en.guya-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hachirumi": {
        "jar": "tachiyomi-en.hachirumi-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hanman18": {
        "jar": "tachiyomi-zh.hanman18-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eighteenporncomic": {
        "jar": "tachiyomi-en.eighteenporncomic-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "goda": {
        "jar": "tachiyomi-en.goda-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaitokyo": {
        "jar": "tachiyomi-pt.hentaitokyo-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "uzaymanga": {
        "jar": "tachiyomi-tr.uzaymanga-v1.6.50.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tenshimanga": {
        "jar": "tachiyomi-tr.tenshimanga-v1.6.9.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xarthunter": {
        "jar": "tachiyomi-all.xarthunter-v1.6.5.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ftvhunter": {
        "jar": "tachiyomi-all.ftvhunter-v1.6.5.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "maidmanga": {
        "jar": "tachiyomi-id.maidmanga-v1.6.16.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "crotpedia": {
        "jar": "tachiyomi-id.crotpedia-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawuwu": {
        "jar": "tachiyomi-ja.rawuwu-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawsakura": {
        "jar": "tachiyomi-ja.rawsakura-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fansubscathentai": {
        "jar": "tachiyomi-ca.fansubscathentai-v1.6.2.jar",
        "langs": ["ca"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fansubscat": {
        "jar": "tachiyomi-ca.fansubscat-v1.6.2.jar",
        "langs": ["ca"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalt": {
        "jar": "tachiyomi-ja.mangalt-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "magkan": {
        "jar": "tachiyomi-ja.magkan-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicgardo": {
        "jar": "tachiyomi-ja.comicgardo-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicyours": {
        "jar": "tachiyomi-ja.comicyours-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "erisscans": {
        "jar": "tachiyomi-en.erisscans-v1.6.29.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "grimscans": {
        "jar": "tachiyomi-en.grimscans-v1.6.28.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaizap": {
        "jar": "tachiyomi-all.hentaizap-v1.6.14.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "merlinscans": {
        "jar": "tachiyomi-tr.merlinscans-v1.6.12.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwa18cc": {
        "jar": "tachiyomi-all.manhwa18cc-v1.6.67.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "utsukushii": {
        "jar": "tachiyomi-bg.utsukushii-v1.6.3.jar",
        "langs": ["bg"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "scanvf": {
        "jar": "tachiyomi-fr.scanvf-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tusachxinhxinh": {
        "jar": "tachiyomi-vi.tusachxinhxinh-v1.6.10.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "soaicacomic": {
        "jar": "tachiyomi-vi.soaicacomic-v1.6.12.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawlh": {
        "jar": "tachiyomi-ja.rawlh-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "welovemangaone": {
        "jar": "tachiyomi-ja.welovemangaone-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "klmanga": {
        "jar": "tachiyomi-ja.klmanga-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "syosetuunoriginal": {
        "jar": "tachiyomi-ja.syosetuunoriginal-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuaplusorg": {
        "jar": "tachiyomi-en.manhuaplusorg-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "roseveil": {
        "jar": "tachiyomi-id.roseveil-v1.6.7.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "soulscans": {
        "jar": "tachiyomi-id.soulscans-v1.6.11.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jmanga": {
        "jar": "tachiyomi-ja.jmanga-v1.6.15.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawotaku": {
        "jar": "tachiyomi-ja.rawotaku-v1.6.6.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hipertoon": {
        "jar": "tachiyomi-pt.hipertoon-v1.6.12.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hipercool": {
        "jar": "tachiyomi-pt.hipercool-v1.6.66.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabat": {
        "jar": "tachiyomi-en.mangabat-v1.6.29.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vegitoons": {
        "jar": "tachiyomi-pt.vegitoons-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "coomer": {
        "jar": "tachiyomi-all.coomer-v1.6.5.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pawchive": {
        "jar": "tachiyomi-all.pawchive-v1.6.8.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaruhu": {
        "jar": "tachiyomi-tr.mangaruhu-v1.6.12.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nhentaiyaoi": {
        "jar": "tachiyomi-all.nhentaiyaoi-v1.6.62.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aquamanga": {
        "jar": "tachiyomi-en.aquamanga-v1.6.81.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kensscan": {
        "jar": "tachiyomi-en.kensscan-v1.6.63.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lgbtics": {
        "jar": "tachiyomi-en.lgbtics-v1.6.64.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahot": {
        "jar": "tachiyomi-en.mangahot-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonily": {
        "jar": "tachiyomi-en.toonily-v1.6.81.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zazamanga": {
        "jar": "tachiyomi-en.zazamanga-v1.6.66.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "noindexscan": {
        "jar": "tachiyomi-pt.noindexscan-v1.6.68.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalek": {
        "jar": "tachiyomi-ar.mangalek-v1.6.80.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaspark": {
        "jar": "tachiyomi-ar.mangaspark-v1.6.71.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangastarz": {
        "jar": "tachiyomi-ar.mangastarz-v1.6.76.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cocomic": {
        "jar": "tachiyomi-en.cocomic-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "madaradex": {
        "jar": "tachiyomi-en.madaradex-v1.6.71.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yakshacomics": {
        "jar": "tachiyomi-en.yakshacomics-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fleurblanche": {
        "jar": "tachiyomi-pt.fleurblanche-v1.6.69.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hotcabaretscan": {
        "jar": "tachiyomi-pt.hotcabaretscan-v1.6.63.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaisekaithai": {
        "jar": "tachiyomi-th.mangaisekaithai-v1.6.63.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ruyamanga": {
        "jar": "tachiyomi-tr.ruyamanga-v1.6.67.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tonizutoon": {
        "jar": "tachiyomi-tr.tonizutoon-v1.6.65.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fastestmanga": {
        "jar": "tachiyomi-all.fastestmanga-v1.6.62.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentai20ink": {
        "jar": "tachiyomi-all.hentai20ink-v1.6.62.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yonabar": {
        "jar": "tachiyomi-ar.yonabar-v1.6.63.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "allporncomic": {
        "jar": "tachiyomi-en.allporncomic-v1.6.69.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "battleinfivesecondsaftermeeting": {
        "jar": "tachiyomi-en.battleinfivesecondsaftermeeting-v1.6.63.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cartoonporn": {
        "jar": "tachiyomi-en.cartoonporn-v1.6.63.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "frierenonline": {
        "jar": "tachiyomi-en.frierenonline-v1.6.62.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadistrict": {
        "jar": "tachiyomi-en.mangadistrict-v1.6.81.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "novelcrow": {
        "jar": "tachiyomi-en.novelcrow-v1.6.64.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rubycomics": {
        "jar": "tachiyomi-en.rubycomics-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "topmanhuafan": {
        "jar": "tachiyomi-en.topmanhuafan-v1.6.63.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoonscan": {
        "jar": "tachiyomi-en.webtoonscan-v1.6.63.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "otascans": {
        "jar": "tachiyomi-id.otascans-v1.6.67.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "goodtoon": {
        "jar": "tachiyomi-ko.goodtoon-v1.6.66.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "laviniafansub": {
        "jar": "tachiyomi-tr.laviniafansub-v1.6.69.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lunascans": {
        "jar": "tachiyomi-tr.lunascans-v1.6.67.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "merlinmanga": {
        "jar": "tachiyomi-tr.merlinmanga-v1.6.62.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nonafansub": {
        "jar": "tachiyomi-tr.nonafansub-v1.6.62.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sacguzellik": {
        "jar": "tachiyomi-tr.sacguzellik-v1.6.62.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hongtrateam": {
        "jar": "tachiyomi-vi.hongtrateam-v1.6.63.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jellycomics": {
        "jar": "tachiyomi-vi.jellycomics-v1.6.65.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "quadaocute": {
        "jar": "tachiyomi-vi.quadaocute-v1.6.63.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyentuoitho": {
        "jar": "tachiyomi-vi.truyentuoitho-v1.6.70.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rokaricomics": {
        "jar": "tachiyomi-en.rokaricomics-v1.6.7.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bloomscans": {
        "jar": "tachiyomi-es.bloomscans-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatv": {
        "jar": "tachiyomi-es.mangatv-v1.6.7.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luvyaa": {
        "jar": "tachiyomi-id.Luvyaa-v1.6.8.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "apkomik": {
        "jar": "tachiyomi-id.apkomik-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "astralscans": {
        "jar": "tachiyomi-id.astralscans-v1.6.13.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiktap": {
        "jar": "tachiyomi-id.komiktap-v1.6.7.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacan": {
        "jar": "tachiyomi-id.mangacan-v1.6.3.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasusu": {
        "jar": "tachiyomi-id.mangasusu-v1.6.7.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tmomanhwa": {
        "jar": "tachiyomi-es.tmomanhwa-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toongodcc": {
        "jar": "tachiyomi-en.toongodcc-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leermanhwas": {
        "jar": "tachiyomi-es.leermanhwas-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwabuddy": {
        "jar": "tachiyomi-en.manhwabuddy-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gwtb": {
        "jar": "tachiyomi-en.gwtb-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "existentialcomics": {
        "jar": "tachiyomi-en.existentialcomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalay": {
        "jar": "tachiyomi-id.mangalay-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "supermega": {
        "jar": "tachiyomi-en.supermega-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gunnerkriggcourt": {
        "jar": "tachiyomi-en.gunnerkriggcourt-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "imanevilgod": {
        "jar": "tachiyomi-en.imanevilgod-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "clonemanga": {
        "jar": "tachiyomi-en.clonemanga-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "visionhaze": {
        "jar": "tachiyomi-en.visionhaze-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bryaoi": {
        "jar": "tachiyomi-pt.bryaoi-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "loadingartist": {
        "jar": "tachiyomi-en.loadingartist-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "oglaf": {
        "jar": "tachiyomi-en.oglaf-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "elanschool": {
        "jar": "tachiyomi-en.elanschool-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "patchfriday": {
        "jar": "tachiyomi-en.patchfriday-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuashe": {
        "jar": "tachiyomi-zh.manhuashe-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nikkangecchan": {
        "jar": "tachiyomi-ja.nikkangecchan-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vixenlogic": {
        "jar": "tachiyomi-en.vixenlogic-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "oots": {
        "jar": "tachiyomi-en.oots-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "solarandsundry": {
        "jar": "tachiyomi-en.solarandsundry-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaithaicom": {
        "jar": "tachiyomi-th.hentaithaicom-v1.6.3.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "swordscomic": {
        "jar": "tachiyomi-en.swordscomic-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "elvosque": {
        "jar": "tachiyomi-es.elvosque-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bh3": {
        "jar": "tachiyomi-zh.bh3-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mahouirexnohentaikarte": {
        "jar": "tachiyomi-en.mahouirexnohentaikarte-v1.6.58.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "megatokyo": {
        "jar": "tachiyomi-en.megatokyo-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "irovedout": {
        "jar": "tachiyomi-en.irovedout-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thegirlfromrandomchattingmangaonline": {
        "jar": "tachiyomi-en.thegirlfromrandomchattingmangaonline-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "honkaiimpact": {
        "jar": "tachiyomi-en.honkaiimpact-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xyzcomics": {
        "jar": "tachiyomi-en.xyzcomics-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "randowiz": {
        "jar": "tachiyomi-en.randowiz-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaicomics": {
        "jar": "tachiyomi-pt.hentaicomics-v1.6.2.jar",
        "langs": ["pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dennomavo": {
        "jar": "tachiyomi-ja.dennomavo-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sabrinaonline": {
        "jar": "tachiyomi-en.sabrinaonline-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readhorimiyaonline": {
        "jar": "tachiyomi-en.readhorimiyaonline-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "oduto": {
        "jar": "tachiyomi-ar.oduto-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "collectedcurios": {
        "jar": "tachiyomi-en.collectedcurios-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "darklegacycomics": {
        "jar": "tachiyomi-en.darklegacycomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pelateam": {
        "jar": "tachiyomi-it.pelateam-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "egscomics": {
        "jar": "tachiyomi-en.egscomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaithainet": {
        "jar": "tachiyomi-th.hentaithainet-v1.6.2.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thepropertyofhate": {
        "jar": "tachiyomi-en.thepropertyofhate-v1.6.7.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicnettai": {
        "jar": "tachiyomi-ja.comicnettai-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "darkscience": {
        "jar": "tachiyomi-en.darkscience-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cutiecomics": {
        "jar": "tachiyomi-en.cutiecomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangarw": {
        "jar": "tachiyomi-ja.mangarw-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "digitalcomicmuseum": {
        "jar": "tachiyomi-en.digitalcomicmuseum-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "reallifecomics": {
        "jar": "tachiyomi-en.reallifecomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ohtawebcomic": {
        "jar": "tachiyomi-ja.ohtawebcomic-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fairiesvstentacles": {
        "jar": "tachiyomi-en.fairiesvstentacles-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aurora": {
        "jar": "tachiyomi-en.aurora-v1.6.5.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "saturdaymorningbreakfastcomics": {
        "jar": "tachiyomi-en.saturdaymorningbreakfastcomics-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "schlockmercenary": {
        "jar": "tachiyomi-en.schlockmercenary-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arabmanhwa": {
        "jar": "tachiyomi-ar.arabmanhwa-v1.6.58.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaikisu": {
        "jar": "tachiyomi-en.hentaikisu-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "transfusions": {
        "jar": "tachiyomi-en.transfusions-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comics18": {
        "jar": "tachiyomi-es.comics18-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comichubfree": {
        "jar": "tachiyomi-en.comichubfree-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabolt": {
        "jar": "tachiyomi-en.mangabolt-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "keenspot": {
        "jar": "tachiyomi-en.keenspot-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "explosm": {
        "jar": "tachiyomi-en.explosm-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ilikecomix": {
        "jar": "tachiyomi-en.ilikecomix-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "muitohentai": {
        "jar": "tachiyomi-pt.muitohentai-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "infinitescan": {
        "jar": "tachiyomi-en.infinitescan-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nortverse": {
        "jar": "tachiyomi-en.nortverse-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eshadow": {
        "jar": "tachiyomi-ar.eshadow-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaikai": {
        "jar": "tachiyomi-pt.hentaikai-v1.6.1.jar",
        "langs": ["pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaimode": {
        "jar": "tachiyomi-es.hentaimode-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "enchiladascan": {
        "jar": "tachiyomi-es.enchiladascan-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "visormangaunoriginal": {
        "jar": "tachiyomi-es.visormangaunoriginal-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readvagabondmanga": {
        "jar": "tachiyomi-en.readvagabondmanga-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zeurelscan": {
        "jar": "tachiyomi-it.zeurelscan-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiyoga": {
        "jar": "tachiyomi-en.hentaiyoga-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "questionablecontent": {
        "jar": "tachiyomi-en.questionablecontent-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fokascans": {
        "jar": "tachiyomi-es.fokascans-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiarchive": {
        "jar": "tachiyomi-it.hentaiarchive-v1.6.2.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicsgate": {
        "jar": "tachiyomi-ar.comicsgate-v1.6.1.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "brasilhentai": {
        "jar": "tachiyomi-pt.brasilhentai-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jumprookie": {
        "jar": "tachiyomi-ja.jumprookie-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaidad": {
        "jar": "tachiyomi-en.hentaidad-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangayi": {
        "jar": "tachiyomi-en.mangayi-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thedrawplay": {
        "jar": "tachiyomi-en.thedrawplay-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gcomics": {
        "jar": "tachiyomi-es.gcomics-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoonhentai": {
        "jar": "tachiyomi-en.webtoonhentai-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sinergiasincontrol": {
        "jar": "tachiyomi-es.sinergiasincontrol-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nukibooks": {
        "jar": "tachiyomi-ja.nukibooks-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "complexbowler": {
        "jar": "tachiyomi-en.complexbowler-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "grrlpower": {
        "jar": "tachiyomi-en.grrlpower-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "porncomix": {
        "jar": "tachiyomi-en.porncomix-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "superhentai": {
        "jar": "tachiyomi-pt.superhentai-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaifc": {
        "jar": "tachiyomi-en.hentaifc-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "momonga": {
        "jar": "tachiyomi-ja.momonga-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwax": {
        "jar": "tachiyomi-en.manhwax-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ranoa": {
        "jar": "tachiyomi-es.ranoa-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vgperson": {
        "jar": "tachiyomi-en.vgperson-v1.6.9.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tmohentaiunoriginal": {
        "jar": "tachiyomi-es.tmohentaiunoriginal-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawdex": {
        "jar": "tachiyomi-ko.rawdex-v1.6.57.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nuxscans": {
        "jar": "tachiyomi-en.nuxscans-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiknextgonline": {
        "jar": "tachiyomi-id.komiknextgonline-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "brscans": {
        "jar": "tachiyomi-pt.brscans-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "snafucomic": {
        "jar": "tachiyomi-en.snafucomic-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "longjinman": {
        "jar": "tachiyomi-zh.longjinman-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaifusion": {
        "jar": "tachiyomi-pt.hentaifusion-v1.6.1.jar",
        "langs": ["pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "exhentainetbr": {
        "jar": "tachiyomi-pt.exhentainetbr-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tcbscans": {
        "jar": "tachiyomi-en.tcbscans-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cathexis": {
        "jar": "tachiyomi-en.cathexis-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dongmanmanhua": {
        "jar": "tachiyomi-zh.dongmanmanhua-v1.6.1.jar",
        "langs": ["zh-Hans"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hanime1": {
        "jar": "tachiyomi-zh.hanime1-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bakaloli": {
        "jar": "tachiyomi-en.bakaloli-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hqdesexo": {
        "jar": "tachiyomi-pt.hqdesexo-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yureiscan": {
        "jar": "tachiyomi-fr.yureiscan-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aralosbd": {
        "jar": "tachiyomi-fr.aralosbd-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "melapelacomics": {
        "jar": "tachiyomi-es.melapelacomics-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "colorizedmangas": {
        "jar": "tachiyomi-en.colorizedmangas-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "warforrayuba": {
        "jar": "tachiyomi-en.warforrayuba-v1.6.6.jar",
        "fallback_manga": {
            "title": "master-list-2.json",
            "url": "https://raw.githubusercontent.com/xrabohrok/WarMap/main/tools/master-list-2.json",
        },
        "manga_index": 1,
        "chapter_index": -2,
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rumanhuaunoriginal": {
        "jar": "tachiyomi-zh.rumanhuaunoriginal-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangotoons": {
        "jar": "tachiyomi-pt.mangotoons-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bendezomnihero": {
        "jar": "tachiyomi-pt.bendezomnihero-v1.6.2.jar",
        "langs": ["pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaonline": {
        "jar": "tachiyomi-pt.mangaonline-v1.6.59.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "koronaxscan": {
        "jar": "tachiyomi-id.koronaxscan-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "superhq": {
        "jar": "tachiyomi-pt.superhq-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leslievictims": {
        "jar": "tachiyomi-en.leslievictims-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaupjapan": {
        "jar": "tachiyomi-ja.mangaupjapan-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "buttsmithy": {
        "jar": "tachiyomi-en.buttsmithy-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/zzzz-missing/", "title": "missing"},
    },
    "manga1000": {
        "jar": "tachiyomi-ja.manga1000-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "broccolisoup": {
        "jar": "tachiyomi-en.broccolisoup-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hdporncomics": {
        "jar": "tachiyomi-en.hdporncomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwaz": {
        "jar": "tachiyomi-en.manhwaz-v1.6.44.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komikav": {
        "jar": "tachiyomi-id.komikav-v1.6.8.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatik": {
        "jar": "tachiyomi-ar.mangatik-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sanyteam": {
        "jar": "tachiyomi-vi.sanyteam-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "babesrater": {
        "jar": "tachiyomi-en.babesrater-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiclub": {
        "jar": "tachiyomi-zh.hentaiclub-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mikrokosmosfansub": {
        "jar": "tachiyomi-tr.mikrokosmosfansub-v1.6.19.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ddtoon": {
        "jar": "tachiyomi-ko.ddtoon-v1.6.1.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zerosumonline": {
        "jar": "tachiyomi-ja.zerosumonline-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rule34comic": {
        "jar": "tachiyomi-en.rule34comic-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toptoon": {
        "jar": "tachiyomi-zh.toptoon-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "locorabiazine": {
        "jar": "tachiyomi-es.locorabiazine-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "niceoppai": {
        "jar": "tachiyomi-th.niceoppai-v1.6.33.jar",
        "manga_index": 1,
        "chapter_index": -1,
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jcomic": {
        "jar": "tachiyomi-zh.jcomic-v1.6.4.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kingsmanga": {
        "jar": "tachiyomi-th.kingsmanga-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "scantradunion": {
        "jar": "tachiyomi-fr.scantradunion-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "budingmanhua": {
        "jar": "tachiyomi-zh.budingmanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jjaptoon": {
        "jar": "tachiyomi-ko.jjaptoon-v1.6.1.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaipill": {
        "jar": "tachiyomi-en.hentaipill-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pornhwame": {
        "jar": "tachiyomi-en.pornhwame-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dassouscan": {
        "jar": "tachiyomi-fr.dassouscan-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "faichisubs": {
        "jar": "tachiyomi-tr.faichisubs-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangad": {
        "jar": "tachiyomi-th.mangad-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "plumacomics": {
        "jar": "tachiyomi-pt.plumacomics-v1.6.53.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentai18": {
        "jar": "tachiyomi-en.hentai18-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mundohentai": {
        "jar": "tachiyomi-pt.mundohentai-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lorangeteam": {
        "jar": "tachiyomi-vi.lorangeteam-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "insanosscan": {
        "jar": "tachiyomi-es.insanosscan-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicmeteor": {
        "jar": "tachiyomi-ja.comicmeteor-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakuro": {
        "jar": "tachiyomi-ja.mangakuro-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "superecchi": {
        "jar": "tachiyomi-pt.superecchi-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "twi4": {
        "jar": "tachiyomi-ja.twi4-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zazhimi": {
        "jar": "tachiyomi-zh.zazhimi-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiyaoi": {
        "jar": "tachiyomi-pt.hentaiyaoi-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "guazimanhua": {
        "jar": "tachiyomi-zh.guazimanhua-v1.6.8.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eightmusesxxx": {
        "jar": "tachiyomi-en.eightmusesxxx-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shiraiscans": {
        "jar": "tachiyomi-pt.shiraiscans-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangarawjp": {
        "jar": "tachiyomi-ja.mangarawjp-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "teletruyen": {
        "jar": "tachiyomi-vi.teletruyen-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaidatia": {
        "jar": "tachiyomi-pt.hentaidatia-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kumopoi": {
        "jar": "tachiyomi-id.kumopoi-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bakkin": {
        "jar": "tachiyomi-en.bakkin-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "catharsisworld": {
        "jar": "tachiyomi-es.catharsisworld-v1.6.15.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jisumanhua": {
        "jar": "tachiyomi-zh.jisumanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dm5": {
        "jar": "tachiyomi-zh.dm5-v1.6.4.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eightmuses": {
        "jar": "tachiyomi-en.eightmuses-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "erofus": {
        "jar": "tachiyomi-en.erofus-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ezmanga": {
        "jar": "tachiyomi-en.ezmanga-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "qiscans": {
        "jar": "tachiyomi-en.qiscans-v1.6.5.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luascans": {
        "jar": "tachiyomi-en.luascans-v1.6.54.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "omegascans": {
        "jar": "tachiyomi-en.omegascans-v1.6.53.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaicosplay": {
        "jar": "tachiyomi-all.hentaicosplay-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiimage": {
        "jar": "tachiyomi-all.hentaiimage-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lumoskomik": {
        "jar": "tachiyomi-id.lumoskomik-v1.6.60.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hwago": {
        "jar": "tachiyomi-id.hwago-v1.6.61.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "puremanga": {
        "jar": "tachiyomi-ru.puremanga-v1.6.8.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "inkstory": {
        "jar": "tachiyomi-ru.inkstory-v1.6.9.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komikindoid": {
        "jar": "tachiyomi-id.komikindoid-v1.6.5.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiko": {
        "jar": "tachiyomi-fr.komiko-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hotmanga": {
        "jar": "tachiyomi-fr.hotmanga-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arcrelight": {
        "jar": "tachiyomi-en.arcrelight-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "assortedscans": {
        "jar": "tachiyomi-en.assortedscans-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaworldadult": {
        "jar": "tachiyomi-it.mangaworldadult-v1.6.3.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaworld": {
        "jar": "tachiyomi-it.mangaworld-v1.6.3.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bladetoons": {
        "jar": "tachiyomi-pt.bladetoons-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "imperiodabritannia": {
        "jar": "tachiyomi-pt.imperiodabritannia-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwalandmom": {
        "jar": "tachiyomi-id.manhwalandmom-v1.6.14.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwaindo": {
        "jar": "tachiyomi-id.manhwaindo-v1.6.15.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sayhentai": {
        "jar": "tachiyomi-vi.sayhentai-v1.6.26.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rumanhua": {
        "jar": "tachiyomi-zh.rumanhua-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dumanwu": {
        "jar": "tachiyomi-zh.dumanwu-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "monochromescans": {
        "jar": "tachiyomi-en.monochromescans-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "monochromecustom": {
        "jar": "tachiyomi-en.monochromecustom-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "traduccionesmoonlight": {
        "jar": "tachiyomi-es.traduccionesmoonlight-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectorasteria": {
        "jar": "tachiyomi-es.lectorasteria-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pixhentai": {
        "jar": "tachiyomi-id.pixhentai-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaicrot": {
        "jar": "tachiyomi-id.hentaicrot-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiorigines": {
        "jar": "tachiyomi-fr.hentaiorigines-v1.6.59.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kenscans": {
        "jar": "tachiyomi-en.kenscans-v1.6.40.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "renascans": {
        "jar": "tachiyomi-en.renascans-v1.6.31.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "senkuro": {
        "jar": "tachiyomi-ru.senkuro-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "senkognito": {
        "jar": "tachiyomi-ru.senkognito-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vcpvmp": {
        "jar": "tachiyomi-es.vcpvmp-v1.6.10.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "torchcomics": {
        "jar": "tachiyomi-ja.torchcomics-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "animegdrclub": {
        "jar": "tachiyomi-it.animegdrclub-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yiffcomics": {
        "jar": "tachiyomi-en.yiffcomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "navyteam": {
        "jar": "tachiyomi-vi.navyteam-v1.6.4.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatoki": {
        "jar": "tachiyomi-ko.mangatoki-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "omniscientscan": {
        "jar": "tachiyomi-es.omniscientscan-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaibox": {
        "jar": "tachiyomi-vi.hentaibox-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eternalmangas": {
        "jar": "tachiyomi-es.eternalmangas-v1.6.33.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yiqiqimanhua": {
        "jar": "tachiyomi-zh.yiqiqimanhua-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatuk": {
        "jar": "tachiyomi-ar.mangatuk-v1.6.1.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "novelaschafas": {
        "jar": "tachiyomi-es.novelaschafas-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "myadultcomics": {
        "jar": "tachiyomi-en.myadultcomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mikagogo": {
        "jar": "tachiyomi-zh.mikagogo-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bigsolo": {
        "jar": "tachiyomi-fr.bigsolo-v1.6.8.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onepiecetube": {
        "jar": "tachiyomi-de.onepiecetube-v1.6.1.jar",
        "langs": ["de"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "storyaboutus": {
        "jar": "tachiyomi-id.storyaboutus-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwa210": {
        "jar": "tachiyomi-en.manhwa210-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "inmanga": {
        "jar": "tachiyomi-es.inmanga-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "chaostrad": {
        "jar": "tachiyomi-fr.chaostrad-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatepesi": {
        "jar": "tachiyomi-tr.mangatepesi-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thefarside": {
        "jar": "tachiyomi-en.thefarside-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yomonga": {
        "jar": "tachiyomi-ja.yomonga-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "senmanga": {
        "jar": "tachiyomi-ja.senmanga-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawbaka": {
        "jar": "tachiyomi-ja.rawbaka-v1.6.58.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "revivalscans": {
        "jar": "tachiyomi-en.revivalscans-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ravenmanga": {
        "jar": "tachiyomi-es.ravenmanga-v1.6.8.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectormangalat": {
        "jar": "tachiyomi-es.lectormangalat-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lhentaiunoriginal": {
        "jar": "tachiyomi-es.lhentaiunoriginal-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "milftoon": {
        "jar": "tachiyomi-en.milftoon-v1.6.60.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eahentai": {
        "jar": "tachiyomi-en.eahentai-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hypercomic": {
        "jar": "tachiyomi-en.hypercomic-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "keikomik": {
        "jar": "tachiyomi-id.keikomik-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicstracker": {
        "jar": "tachiyomi-fr.comicstracker-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "clowncorps": {
        "jar": "tachiyomi-en.clowncorps-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "heytoon": {
        "jar": "tachiyomi-en.heytoon-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaifull": {
        "jar": "tachiyomi-en.hentaifull-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "areakomik": {
        "jar": "tachiyomi-id.areakomik-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bullymanga": {
        "jar": "tachiyomi-th.bullymanga-v1.6.4.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaikun": {
        "jar": "tachiyomi-en.hentaikun-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "omicaso": {
        "jar": "tachiyomi-id.omicaso-v1.6.5.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lolobun": {
        "jar": "tachiyomi-en.lolobun-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "furyosquad": {
        "jar": "tachiyomi-fr.furyosquad-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "quadrinhosdesexo": {
        "jar": "tachiyomi-pt.quadrinhosdesexo-v1.6.0.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nnhanman": {
        "jar": "tachiyomi-zh.nnhanman-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicland": {
        "jar": "tachiyomi-en.comicland-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arabshentai": {
        "jar": "tachiyomi-ar.arabshentai-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaifantasy": {
        "jar": "tachiyomi-it.hentaifantasy-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonjai": {
        "jar": "tachiyomi-th.toonjai-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tidalscans": {
        "jar": "tachiyomi-en.tidalscans-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zerobyw": {
        "jar": "tachiyomi-zh.zerobyw-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "megahentai": {
        "jar": "tachiyomi-pt.megahentai-v1.6.0.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentara": {
        "jar": "tachiyomi-en.hentara-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mantrazscan": {
        "jar": "tachiyomi-es.mantrazscan-v1.6.60.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mynimeku": {
        "jar": "tachiyomi-id.mynimeku-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangarawink": {
        "jar": "tachiyomi-ja.mangarawink-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toongrab": {
        "jar": "tachiyomi-en.toongrab-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangapill": {
        "jar": "tachiyomi-en.mangapill-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaihere": {
        "jar": "tachiyomi-en.hentaihere-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonhub": {
        "jar": "tachiyomi-en.toonhub-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komikrealm": {
        "jar": "tachiyomi-id.komikrealm-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pandatoons": {
        "jar": "tachiyomi-ko.pandatoons-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "streamexunoriginal": {
        "jar": "tachiyomi-en.streamexunoriginal-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacherri": {
        "jar": "tachiyomi-en.mangacherri-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "terrahistoricus": {
        "jar": "tachiyomi-zh.terrahistoricus-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thegioitruyen": {
        "jar": "tachiyomi-vi.thegioitruyen-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bacakomikpics": {
        "jar": "tachiyomi-id.bacakomikpics-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonkor": {
        "jar": "tachiyomi-ko.toonkor-v1.6.14.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bdplus": {
        "jar": "tachiyomi-fr.bdplus-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manben": {
        "jar": "tachiyomi-zh.manben-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lapkzone": {
        "jar": "tachiyomi-pt.lapkzone-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xomanga": {
        "jar": "tachiyomi-en.xomanga-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nameetoon": {
        "jar": "tachiyomi-ko.nameetoon-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cerisescans": {
        "jar": "tachiyomi-pt.cerisescans-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "horahentai": {
        "jar": "tachiyomi-pt.horahentai-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "otranslations": {
        "jar": "tachiyomi-en.otranslations-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dokiraw": {
        "jar": "tachiyomi-ja.dokiraw-v1.6.20.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakawaii": {
        "jar": "tachiyomi-fr.mangakawaii-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zipcomic": {
        "jar": "tachiyomi-en.zipcomic-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangavault": {
        "jar": "tachiyomi-es.mangavault-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoonoku": {
        "jar": "tachiyomi-tr.webtoonoku-v1.6.4.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ungtycomics": {
        "jar": "tachiyomi-vi.ungtycomics-v1.6.7.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "alkhariqun": {
        "jar": "tachiyomi-ar.alkhariqun-v1.6.0.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hcomic": {
        "jar": "tachiyomi-zh.hcomic-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hmanga": {
        "jar": "tachiyomi-es.hmanga-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicgrast": {
        "jar": "tachiyomi-ja.comicgrast-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "eggporncomics": {
        "jar": "tachiyomi-en.eggporncomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ganganonline": {
        "jar": "tachiyomi-ja.ganganonline-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamac": {
        "jar": "tachiyomi-tr.mangamac-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaxiaosi": {
        "jar": "tachiyomi-zh.mangaxiaosi-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hachiraw": {
        "jar": "tachiyomi-ja.hachiraw-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fenixproject": {
        "jar": "tachiyomi-pt.fenixproject-v1.6.60.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kumaraw": {
        "jar": "tachiyomi-ja.kumaraw-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "girlstop": {
        "jar": "tachiyomi-en.girlstop-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mymangalist": {
        "jar": "tachiyomi-en.mymangalist-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaraw": {
        "jar": "tachiyomi-ja.mangaraw-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nemesisscans": {
        "jar": "tachiyomi-tr.nemesisscans-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nartag": {
        "jar": "tachiyomi-es.nartag-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kemonocafe": {
        "jar": "tachiyomi-en.kemonocafe-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "/theeye/zzzz-missing/", "title": "missing"},
    },
    "manhwalike": {
        "jar": "tachiyomi-en.manhwalike-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "navercomic": {
        "jar": "tachiyomi-ko.navercomic-v1.6.3.jar",
        "manga_index": 1,
        "chapter_index": -1,
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "acomics": {
        "jar": "tachiyomi-ru.acomics-v1.6.10.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nexcomic": {
        "jar": "tachiyomi-en.nexcomic-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mh1234": {
        "jar": "tachiyomi-zh.mh1234-v1.6.6.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mythtoons": {
        "jar": "tachiyomi-en.mythtoons-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyenhentai18": {
        "jar": "tachiyomi-vi.truyenhentai18-v1.6.14.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "scanr": {
        "jar": "tachiyomi-fr.scanr-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "daysneo": {
        "jar": "tachiyomi-ja.daysneo-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yagamiproject": {
        "jar": "tachiyomi-ru.yagamiproject-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doujins": {
        "jar": "tachiyomi-en.doujins-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangademon": {
        "jar": "tachiyomi-en.mangademon-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahen": {
        "jar": "tachiyomi-en.mangahen-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mikudoujin": {
        "jar": "tachiyomi-th.mikudoujin-v1.6.9.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manwame": {
        "jar": "tachiyomi-zh.manwame-v1.6.0.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "risentoons": {
        "jar": "tachiyomi-pt.risentoons-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jabrascan": {
        "jar": "tachiyomi-es.jabrascan-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamee": {
        "jar": "tachiyomi-ja.mangamee-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectortmoonlineunoriginal": {
        "jar": "tachiyomi-es.lectortmoonlineunoriginal-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiforce": {
        "jar": "tachiyomi-en.hentaiforce-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luminaretranslations": {
        "jar": "tachiyomi-en.luminaretranslations-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuaplustop": {
        "jar": "tachiyomi-en.manhuaplustop-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cartoon18": {
        "jar": "tachiyomi-zh.cartoon18-v1.6.6.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ariatoon": {
        "jar": "tachiyomi-ar.ariatoon-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kaliscansorg": {
        "jar": "tachiyomi-en.kaliscansorg-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rocksmanga": {
        "jar": "tachiyomi-ar.rocksmanga-v1.6.61.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kanman": {
        "jar": "tachiyomi-zh.kanman-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readhindimanga": {
        "jar": "tachiyomi-hi.readhindimanga-v1.6.2.jar",
        "langs": ["hi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "inkora": {
        "jar": "tachiyomi-en.inkora-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "babesource": {
        "jar": "tachiyomi-en.babesource-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nekohentai": {
        "jar": "tachiyomi-th.nekohentai-v1.6.0.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bocchimanga": {
        "jar": "tachiyomi-th.bocchimanga-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jestful": {
        "jar": "tachiyomi-ja.jestful-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwa18": {
        "jar": "tachiyomi-en.manhwa18-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zettahq": {
        "jar": "tachiyomi-pt.zettahq-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "asuratoons": {
        "jar": "tachiyomi-en.asuratoons-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ikuhentai": {
        "jar": "tachiyomi-es.ikuhentai-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "plottwistnofansub": {
        "jar": "tachiyomi-es.plottwistnofansub-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "megabanana": {
        "jar": "tachiyomi-es.megabanana-v1.6.0.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pramramadhan": {
        "jar": "tachiyomi-id.pramramadhan-v1.6.4.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ninkocomics": {
        "jar": "tachiyomi-en.ninkocomics-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "oppaistream": {
        "jar": "tachiyomi-en.oppaistream-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "teamshadowi": {
        "jar": "tachiyomi-en.teamshadowi-v1.6.5.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "roumanwu": {
        "jar": "tachiyomi-zh.roumanwu-v1.6.26.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalivreblog": {
        "jar": "tachiyomi-pt.mangalivreblog-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectormonline": {
        "jar": "tachiyomi-es.lectormonline-v1.6.7.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangafreak": {
        "jar": "tachiyomi-en.mangafreak-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "theduckwebcomics": {
        "jar": "tachiyomi-en.theduckwebcomics-v1.6.6.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "orckumangas": {
        "jar": "tachiyomi-es.orckumangas-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "piescans": {
        "jar": "tachiyomi-tr.piescans-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "utifa": {
        "jar": "tachiyomi-zh.utifa-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "idolgravureprincessdate": {
        "jar": "tachiyomi-ja.idolgravureprincessdate-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "darthsdroids": {
        "jar": "tachiyomi-en.darthsdroids-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahome": {
        "jar": "tachiyomi-en.mangahome-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamoins": {
        "jar": "tachiyomi-fr.mangamoins-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lmtoonline": {
        "jar": "tachiyomi-es.lmtoonline-v1.6.4.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hqnow": {
        "jar": "tachiyomi-pt.hqnow-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mh160": {
        "jar": "tachiyomi-zh.mh160-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectortmounoriginal": {
        "jar": "tachiyomi-es.lectortmounoriginal-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lgbtoon": {
        "jar": "tachiyomi-en.lgbtoon-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toon11": {
        "jar": "tachiyomi-ko.toon11-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pandasuki": {
        "jar": "tachiyomi-pt.pandasuki-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lanortrad": {
        "jar": "tachiyomi-fr.lanortrad-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaflix": {
        "jar": "tachiyomi-pt.mangaflix-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dynasty": {
        "jar": "tachiyomi-es.dynasty-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yurivan": {
        "jar": "tachiyomi-en.yurivan-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gaugaumonsterplus": {
        "jar": "tachiyomi-ja.gaugaumonsterplus-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaboomers": {
        "jar": "tachiyomi-cs.mangaboomers-v1.6.2.jar",
        "langs": ["cs"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ikanmh": {
        "jar": "tachiyomi-zh.ikanmh-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangeek": {
        "jar": "tachiyomi-pt.mangeek-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "newxtoon": {
        "jar": "tachiyomi-ko.newxtoon-v1.6.4.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arvenscansnet": {
        "jar": "tachiyomi-en.arvenscansnet-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luxmanga": {
        "jar": "tachiyomi-en.luxmanga-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwa18dash": {
        "jar": "tachiyomi-en.manhwa18dash-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangitto": {
        "jar": "tachiyomi-tr.mangitto-v1.6.3.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "wolfdotcom": {
        "jar": "tachiyomi-ko.wolfdotcom-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mimihentai": {
        "jar": "tachiyomi-vi.mimihentai-v1.6.8.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rehanman": {
        "jar": "tachiyomi-zh.rehanman-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ragnascans": {
        "jar": "tachiyomi-es.ragnascans-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahotweb": {
        "jar": "tachiyomi-ja.mangahotweb-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "killsixbilliondemons": {
        "jar": "tachiyomi-en.killsixbilliondemons-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangashiina": {
        "jar": "tachiyomi-es.mangashiina-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "celestialmoon": {
        "jar": "tachiyomi-es.celestialmoon-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kadocomi": {
        "jar": "tachiyomi-ja.kadocomi-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sssscanlator": {
        "jar": "tachiyomi-pt.sssscanlator-v1.6.61.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "spnmanga": {
        "jar": "tachiyomi-es.spnmanga-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "astratoons": {
        "jar": "tachiyomi-pt.astratoons-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xsnvshen": {
        "jar": "tachiyomi-zh.xsnvshen-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "timelinecomics": {
        "jar": "tachiyomi-pt.timelinecomics-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "animy": {
        "jar": "tachiyomi-pt.animy-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kappabeast": {
        "jar": "tachiyomi-en.kappabeast-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyenhentaiz": {
        "jar": "tachiyomi-vi.truyenhentaiz-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "whytoon": {
        "jar": "tachiyomi-th.whytoon-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangade": {
        "jar": "tachiyomi-en.mangade-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyenqq": {
        "jar": "tachiyomi-vi.truyenqq-v1.6.27.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cookmana": {
        "refresh_filters": True,
        "jar": "tachiyomi-ko.cookmana-v1.6.0.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaplexe": {
        "jar": "tachiyomi-fr.mangaplexe-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lycantoons": {
        "jar": "tachiyomi-pt.lycantoons-v1.6.4.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaorigin": {
        "jar": "tachiyomi-ar.mangaorigin-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "relamanhua": {
        "jar": "tachiyomi-zh.relamanhua-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aniverse": {
        "jar": "tachiyomi-fr.aniverse-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "desirescans": {
        "jar": "tachiyomi-en.desirescans-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aftertoon": {
        "jar": "tachiyomi-tr.aftertoon-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentailek": {
        "jar": "tachiyomi-ar.hentailek-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "topmanga": {
        "jar": "tachiyomi-en.topmanga-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "animexnovel": {
        "jar": "tachiyomi-pt.animexnovel-v1.6.20.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectorjpg": {
        "jar": "tachiyomi-es.lectorjpg-v1.6.51.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fastscan": {
        "jar": "tachiyomi-vi.fastscan-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aerotoon": {
        "jar": "tachiyomi-tr.aerotoon-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatime": {
        "jar": "tachiyomi-ar.mangatime-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyenggvn": {
        "jar": "tachiyomi-vi.truyenggvn-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "platinumlilyscan": {
        "jar": "tachiyomi-es.platinumlilyscan-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "klto9": {
        "jar": "tachiyomi-ja.klto9-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamx": {
        "jar": "tachiyomi-es.mangamx-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamob": {
        "jar": "tachiyomi-en.mangamob-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaivnx": {
        "jar": "tachiyomi-vi.hentaivnx-v1.6.8.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "animesama": {
        "jar": "tachiyomi-fr.animesama-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "spoilerplus": {
        "jar": "tachiyomi-ja.spoilerplus-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "blossomscans": {
        "jar": "tachiyomi-fr.blossomscans-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rinkocomics": {
        "jar": "tachiyomi-en.rinkocomics-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaswat": {
        "jar": "tachiyomi-ar.mangaswat-v1.6.65.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komix": {
        "jar": "tachiyomi-en.komix-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vyvymanga": {
        "jar": "tachiyomi-en.vyvymanga-v1.6.47.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nettruyenzz": {
        "jar": "tachiyomi-vi.nettruyenzz-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "myhentaicomics": {
        "jar": "tachiyomi-en.myhentaicomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaivnreal": {
        "jar": "tachiyomi-vi.hentaivnreal-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thienthaitruyen": {
        "jar": "tachiyomi-vi.thienthaitruyen-v1.6.13.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hyakuro": {
        "jar": "tachiyomi-en.hyakuro-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ninehentai": {
        "jar": "tachiyomi-en.ninehentai-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "stellarsaber": {
        "jar": "tachiyomi-ar.stellarsaber-v1.6.36.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaar": {
        "jar": "tachiyomi-ar.mangaar-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangako": {
        "jar": "tachiyomi-es.mangako-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kaobeimanhua": {
        "jar": "tachiyomi-zh.kaobeimanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bbato": {
        "jar": "tachiyomi-en.bbato-v1.6.6.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwah": {
        "jar": "tachiyomi-en.manhwah-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadiyari": {
        "jar": "tachiyomi-tr.mangadiyari-v1.6.3.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ucracizgiroman": {
        "jar": "tachiyomi-tr.ucracizgiroman-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manga168": {
        "jar": "tachiyomi-th.manga168-v1.6.6.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "teamx": {
        "jar": "tachiyomi-ar.teamx-v1.6.37.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyen18": {
        "jar": "tachiyomi-vi.truyen18-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pornhwadbreader": {
        "jar": "tachiyomi-en.pornhwadbreader-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kisslove": {
        "jar": "tachiyomi-ja.kisslove-v1.6.23.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "themanga": {
        "jar": "tachiyomi-id.themanga-v1.6.51.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamori": {
        "jar": "tachiyomi-vi.mangamori-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamelon": {
        "jar": "tachiyomi-en.mangamelon-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lxmangaorg": {
        "jar": "tachiyomi-vi.lxmangaorg-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mimi": {
        "jar": "tachiyomi-vi.mimi-v1.6.9.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "okutoon": {
        "jar": "tachiyomi-tr.okutoon-v1.6.6.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readcomicsonlinelol": {
        "jar": "tachiyomi-en.readcomicsonlinelol-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "marumaru": {
        "jar": "tachiyomi-ko.marumaru-v1.6.1.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangafox": {
        "jar": "tachiyomi-en.mangafox-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jeazscans": {
        "jar": "tachiyomi-es.jeazscans-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leercapitulo": {
        "jar": "tachiyomi-es.leercapitulo-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luvevaland": {
        "jar": "tachiyomi-vi.luvevaland-v1.6.7.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangathnet": {
        "jar": "tachiyomi-th.mangathnet-v1.6.2.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "baetoon": {
        "jar": "tachiyomi-en.baetoon-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonz": {
        "jar": "tachiyomi-en.toonz-v1.6.8.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yomumangas": {
        "jar": "tachiyomi-pt.yomumangas-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatoshokanz": {
        "jar": "tachiyomi-ja.mangatoshokanz-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "minuscreators": {
        "jar": "tachiyomi-es.minuscreators-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kodansha": {
        "jar": "tachiyomi-en.kodansha-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "banchanscan": {
        "jar": "tachiyomi-fr.banchanscan-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vietmanhwa": {
        "jar": "tachiyomi-vi.vietmanhwa-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "geasscomics": {
        "jar": "tachiyomi-pt.geasscomics-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "paradisescans": {
        "jar": "tachiyomi-en.paradisescans-v1.6.25.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ortegascans": {
        "jar": "tachiyomi-fr.ortegascans-v1.6.7.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pointzerotoons": {
        "jar": "tachiyomi-pt.pointzerotoons-v1.6.4.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "oriyami": {
        "jar": "tachiyomi-en.oriyami-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nicomanga": {
        "jar": "tachiyomi-ja.nicomanga-v1.6.17.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadar": {
        "jar": "tachiyomi-ar.mangadar-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lesporoiniens": {
        "jar": "tachiyomi-fr.lesporoiniens-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hatsu": {
        "jar": "tachiyomi-id.hatsu-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vinahentai": {
        "jar": "tachiyomi-vi.vinahentai-v1.6.26.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "akaitomangas": {
        "jar": "tachiyomi-pt.akaitomangas-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bacami": {
        "jar": "tachiyomi-id.bacami-v1.6.3.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arabtoons": {
        "jar": "tachiyomi-ar.arabtoons-v1.6.58.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwaonline": {
        "jar": "tachiyomi-es.manhwaonline-v1.6.62.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "juratempest": {
        "jar": "tachiyomi-tr.juratempest-v1.6.5.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "monomanga": {
        "jar": "tachiyomi-tr.monomanga-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "solarisscans": {
        "jar": "tachiyomi-fr.solarisscans-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangameets": {
        "jar": "tachiyomi-ja.mangameets-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "otakusic": {
        "jar": "tachiyomi-vi.otakusic-v1.6.6.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "otakuangel": {
        "jar": "tachiyomi-tr.otakuangel-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mgkomik": {
        "jar": "tachiyomi-id.mgkomik-v1.6.82.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cotruyenday": {
        "jar": "tachiyomi-vi.cotruyenday-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dilib": {
        "jar": "tachiyomi-vi.dilib-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "saikaiscan": {
        "jar": "tachiyomi-pt.saikaiscan-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "multporn": {
        "jar": "tachiyomi-en.multporn-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komikucom": {
        "wait_for_filters": True,
        "jar": "tachiyomi-id.komikucom-v1.6.38.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ikmmh": {
        "jar": "tachiyomi-zh.ikmmh-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoonclub": {
        "jar": "tachiyomi-en.webtoonclub-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuatop": {
        "jar": "tachiyomi-en.manhuatop-v1.6.62.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doujinhentai": {
        "jar": "tachiyomi-es.doujinhentai-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangarawclub": {
        "jar": "tachiyomi-en.mangarawclub-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "myhentaigallery": {
        "jar": "tachiyomi-en.myhentaigallery-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "reinbach": {
        "jar": "tachiyomi-en.reinbach-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readrealm": {
        "jar": "tachiyomi-th.readrealm-v1.6.0.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "loppytoon": {
        "jar": "tachiyomi-vi.loppytoon-v1.6.8.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatown": {
        "jar": "tachiyomi-en.mangatown-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangastash": {
        "jar": "tachiyomi-en.mangastash-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangastop": {
        "jar": "tachiyomi-pt.mangastop-v1.6.14.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaportali": {
        "jar": "tachiyomi-tr.mangaportali-v1.6.5.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "scanhentaimenu": {
        "jar": "tachiyomi-fr.scanhentaimenu-v1.6.61.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "voyceme": {
        "jar": "tachiyomi-en.voyceme-v1.6.9.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakatana": {
        "jar": "tachiyomi-en.mangakatana-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zettruyen": {
        "jar": "tachiyomi-vi.zettruyen-v1.6.18.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hattoriscans": {
        "jar": "tachiyomi-tr.hattoriscans-v1.6.6.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sacachispa": {
        "jar": "tachiyomi-en.sacachispa-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangauno": {
        "jar": "tachiyomi-en.mangauno-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacix": {
        "jar": "tachiyomi-tr.mangacix-v1.6.3.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentairead": {
        "jar": "tachiyomi-en.hentairead-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaizonebeta": {
        "jar": "tachiyomi-fr.hentaizonebeta-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahub": {
        "jar": "tachiyomi-ru.mangahub-v1.6.26.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mycomic": {
        "jar": "tachiyomi-zh.mycomic-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "heavenmanga": {
        "jar": "tachiyomi-es.heavenmanga-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwaweb": {
        "jar": "tachiyomi-es.manhwaweb-v1.6.19.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xipimanhua": {
        "jar": "tachiyomi-zh.xipimanhua-v1.6.4.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "spicyscan": {
        "jar": "tachiyomi-es.spicyscan-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "egotoons": {
        "jar": "tachiyomi-pt.egotoons-v1.6.12.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "stonescape": {
        "jar": "tachiyomi-en.stonescape-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiku": {
        "jar": "tachiyomi-id.komiku-v1.6.4.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabz": {
        "jar": "tachiyomi-zh.mangabz-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leituramanga": {
        "jar": "tachiyomi-pt.leituramanga-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "keroscans": {
        "jar": "tachiyomi-en.keroscans-v1.6.10.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "blacktoon": {
        "jar": "tachiyomi-ko.blacktoon-v1.6.3.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "astralmanga": {
        "jar": "tachiyomi-fr.astralmanga-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leesincomic": {
        "jar": "tachiyomi-vi.leesincomic-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "colorcitoscan": {
        "jar": "tachiyomi-es.colorcitoscan-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "olympusscanlation": {
        "jar": "tachiyomi-es.olympusscanlation-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tomilolib": {
        "jar": "tachiyomi-ru.tomilolib-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leermangaesp": {
        "jar": "tachiyomi-es.leermangaesp-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zonatmoorgunoriginal": {
        "jar": "tachiyomi-es.zonatmoorgunoriginal-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hangtruyenonline": {
        "jar": "tachiyomi-vi.hangtruyenonline-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangashi": {
        "jar": "tachiyomi-ru.mangashi-v1.6.53.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ryukomik": {
        "jar": "tachiyomi-id.ryukomik-v1.6.3.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "musicbookjp": {
        "jar": "tachiyomi-ja.musicbookjp-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manwamanhua": {
        "jar": "tachiyomi-zh.manwamanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rimuscans": {
        "jar": "tachiyomi-fr.rimuscans-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamen": {
        "jar": "tachiyomi-ru.mangamen-v1.6.3.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lusttoon": {
        "jar": "tachiyomi-en.lusttoon-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cuutruyen": {
        "jar": "tachiyomi-vi.cuutruyen-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "piccoma": {
        "jar": "tachiyomi-ja.piccoma-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sinhsieusao": {
        "jar": "tachiyomi-vi.sinhsieusao-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhastro": {
        "jar": "tachiyomi-pt.manhastro-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "wurmz": {
        "jar": "tachiyomi-id.wurmz-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "daomeoden": {
        "jar": "tachiyomi-vi.daomeoden-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "suicaodex": {
        "jar": "tachiyomi-vi.suicaodex-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hiveworks": {
        "jar": "tachiyomi-en.hiveworks-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO_PATH", "title": "missing"},
    },
    "comicfuz": {
        "jar": "tachiyomi-ja.comicfuz-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zonatmoto": {
        "jar": "tachiyomi-es.zonatmoto-v1.6.4.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangainua": {
        "jar": "tachiyomi-uk.mangainua-v1.6.17.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lezhincomics": {
        "jar": "tachiyomi-ja.lezhincomics-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangack": {
        "jar": "tachiyomi-en.mangack-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadenizi": {
        "jar": "tachiyomi-tr.mangadenizi-v1.6.9.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "khotruyen": {
        "jar": "tachiyomi-vi.khotruyen-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "taimumangas": {
        "jar": "tachiyomi-pt.taimumangas-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ciaoplus": {
        "jar": "tachiyomi-ja.ciaoplus-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dropescan": {
        "jar": "tachiyomi-pt.dropescan-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "weebcentral": {
        "jar": "tachiyomi-en.weebcentral-v1.6.28.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatales": {
        "jar": "tachiyomi-ar.mangatales-v1.6.6.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shinigami": {
        "jar": "tachiyomi-id.shinigami-v1.6.86.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyentvn": {
        "jar": "tachiyomi-vi.truyentvn-v1.6.4.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "taiyo": {
        "jar": "tachiyomi-pt.taiyo-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaruu": {
        "jar": "tachiyomi-ja.mangaruu-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "taosect": {
        "jar": "tachiyomi-pt.taosect-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mokuro": {
        "jar": "tachiyomi-ja.mokuro-v1.6.9.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalix": {
        "jar": "tachiyomi-en.mangalix-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "wamanga": {
        "jar": "tachiyomi-ru.wamanga-v1.6.4.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "astramanga": {
        "jar": "tachiyomi-ru.astramanga-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ynjn": {
        "jar": "tachiyomi-ja.ynjn-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacrab": {
        "jar": "tachiyomi-es.mangacrab-v1.6.26.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onereader": {
        "jar": "tachiyomi-pt.onereader-v1.6.4.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nexusscanlation": {
        "jar": "tachiyomi-es.nexusscanlation-v1.6.8.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "honeymanga": {
        "jar": "tachiyomi-uk.honeymanga-v1.6.15.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "atsumaru": {
        "wait_for_filters": True,
        "jar": "tachiyomi-en.atsumaru-v1.6.30.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kingcomix": {
        "jar": "tachiyomi-en.kingcomix-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "revistasequadrinhos": {
        "jar": "tachiyomi-pt.revistasequadrinhos-v1.6.1.jar",
        "langs": ["pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doujindesu": {
        "jar": "tachiyomi-id.doujindesu-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "seikowo": {
        "jar": "tachiyomi-vi.seikowo-v1.6.8.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lectorxd": {
        "jar": "tachiyomi-es.lectorxd-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zenko": {
        "jar": "tachiyomi-uk.zenko-v1.6.10.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "holonometria": {
        "jar": "tachiyomi-all.holonometria-v1.6.1.jar",
        "langs": ["en", "id", "ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yespornpics": {
        "jar": "tachiyomi-all.yespornpics-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "foamgirl": {
        "jar": "tachiyomi-all.foamgirl-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "airibox": {
        "jar": "tachiyomi-all.airibox-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kiutaku": {
        "jar": "tachiyomi-all.kiutaku-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dbnewhope": {
        "jar": "tachiyomi-all.dbnewhope-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onepiecefans": {
        "jar": "tachiyomi-all.onepiecefans-v1.6.2.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xiutaku": {
        "jar": "tachiyomi-all.xiutaku-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sandraandwoo": {
        "jar": "tachiyomi-all.sandraandwoo-v1.6.1.jar",
        "langs": ["de", "en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaipaw": {
        "jar": "tachiyomi-all.hentaipaw-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hennojin": {
        "jar": "tachiyomi-all.hennojin-v1.6.1.jar",
        "langs": ["en", "ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mayotune": {
        "jar": "tachiyomi-all.mayotune-v1.6.2.jar",
        "langs": ["en", "ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "everiaclubcom": {
        "jar": "tachiyomi-all.everiaclubcom-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "freeadultcomix": {
        "jar": "tachiyomi-all.freeadultcomix-v1.6.2.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ithinkilikeyou": {
        "jar": "tachiyomi-all.ithinkilikeyou-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "photos18": {
        "jar": "tachiyomi-all.photos18-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pornsticky": {
        "jar": "tachiyomi-all.pornsticky-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leagueoflegends": {
        "jar": "tachiyomi-all.leagueoflegends-v1.6.1.jar",
        "langs": [
            "cs",
            "de",
            "el",
            "en",
            "es",
            "es-419",
            "fr",
            "hu",
            "it",
            "ja",
            "ko",
            "pl",
            "pt-BR",
            "ro",
            "ru",
            "tr",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gocomics": {
        "jar": "tachiyomi-all.gocomics-v1.6.3.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kodokustudio": {
        "jar": "tachiyomi-all.kodokustudio-v1.6.60.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rule34": {
        "jar": "tachiyomi-all.rule34-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rokuhentai": {
        "jar": "tachiyomi-all.rokuhentai-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "qtoonunoriginal": {
        "jar": "tachiyomi-all.qtoonunoriginal-v1.6.3.jar",
        "langs": ["en", "es", "fr", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalotus": {
        "jar": "tachiyomi-all.mangalotus-v1.6.1.jar",
        "langs": ["all", "en", "ja", "ko", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "digimonweb": {
        "jar": "tachiyomi-all.digimonweb-v1.6.1.jar",
        "langs": ["en", "ja", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "d9comics": {
        "jar": "tachiyomi-all.d9comics-v1.6.1.jar",
        "langs": ["en", "es", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "historyofhyrule": {
        "jar": "tachiyomi-all.historyofhyrule-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "wporncomics": {
        "jar": "tachiyomi-all.wporncomics-v1.6.1.jar",
        "langs": ["de", "en", "es", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sexkomix2": {
        "jar": "tachiyomi-all.sexkomix2-v1.6.0.jar",
        "langs": ["de", "en", "es", "pt", "ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thelibraryofohara": {
        "jar": "tachiyomi-all.thelibraryofohara-v1.6.2.jar",
        "langs": ["ar", "en", "es", "fr", "id", "it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thehentai": {
        "jar": "tachiyomi-all.thehentai-v1.6.3.jar",
        "langs": ["en", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentairun": {
        "jar": "tachiyomi-all.hentairun-v1.6.2.jar",
        "langs": ["all", "de", "en", "es", "fr", "ja", "ko", "ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cinblue": {
        "jar": "tachiyomi-all.cinblue-v1.6.1.jar",
        "langs": ["all", "en", "ja", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "baobua": {
        "jar": "tachiyomi-all.baobua-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "inkrush": {
        "jar": "tachiyomi-all.inkrush-v1.6.3.jar",
        "langs": ["en", "id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "swordmangas": {
        "jar": "tachiyomi-all.swordmangas-v1.6.1.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doudoudoujin": {
        "jar": "tachiyomi-all.doudoudoujin-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cosplaytele": {
        "refresh_filters": True,
        "jar": "tachiyomi-all.cosplaytele-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yaoihavenreborn": {
        "jar": "tachiyomi-all.yaoihavenreborn-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dragonballmultiverse": {
        "jar": "tachiyomi-all.dragonballmultiverse-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cosplayrule34": {
        "jar": "tachiyomi-all.cosplayrule34-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatoon": {
        "jar": "tachiyomi-all.mangatoon-v1.6.4.jar",
        "langs": ["en", "es", "fr", "id", "pt-BR", "th", "vi", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nakedpics": {
        "jar": "tachiyomi-all.nakedpics-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jjcos": {
        "jar": "tachiyomi-all.jjcos-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "junmeitu": {
        "jar": "tachiyomi-all.junmeitu-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "susunova": {
        "jar": "tachiyomi-all.susunova-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "achymanga": {
        "wait_for_filters": True,
        "jar": "tachiyomi-all.achymanga-v1.6.1.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "saymanhwa": {
        "jar": "tachiyomi-all.saymanhwa-v1.6.6.jar",
        "langs": [
            "ar",
            "de",
            "en",
            "es",
            "fil",
            "fr",
            "id",
            "ja",
            "pt",
            "th",
            "vi",
            "zh-Hans",
            "zh-Hant",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gaoqingpao": {
        "jar": "tachiyomi-all.gaoqingpao-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doujiva": {
        "jar": "tachiyomi-all.doujiva-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "twicomi": {
        "jar": "tachiyomi-all.twicomi-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "taddyink": {
        "jar": "tachiyomi-all.taddyink-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwa18net": {
        "jar": "tachiyomi-all.manhwa18net-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "misskon": {
        "jar": "tachiyomi-all.misskon-v1.6.6.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "danbooru": {
        "jar": "tachiyomi-all.danbooru-v1.6.3.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "simplyhentai": {
        "jar": "tachiyomi-all.simplyhentai-v1.6.4.jar",
        "langs": ["de", "en", "es", "fr", "it", "ja", "ko", "pl", "ru", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "baramangaonline": {
        "jar": "tachiyomi-all.baramangaonline-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonspace": {
        "jar": "tachiyomi-all.toonspace-v1.6.2.jar",
        "langs": [
            "ar",
            "de",
            "en",
            "es",
            "fr",
            "it",
            "ja",
            "ko",
            "pt",
            "ru",
            "tr",
            "uk",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaomega": {
        "jar": "tachiyomi-all.mangaomega-v1.6.2.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yskcomics": {
        "jar": "tachiyomi-all.yskcomics-v1.6.3.jar",
        "langs": ["ar", "en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xasiatalbums": {
        "jar": "tachiyomi-all.xasiatalbums-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fsicomics": {
        "jar": "tachiyomi-all.fsicomics-v1.6.4.jar",
        "langs": ["de", "en", "es", "fr", "it", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "myreadingmanga": {
        "jar": "tachiyomi-all.myreadingmanga-v1.6.2.jar",
        "langs": [
            "ar",
            "de",
            "en",
            "es",
            "id",
            "it",
            "ja",
            "ko",
            "pt-BR",
            "ru",
            "tr",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicskingdom": {
        "jar": "tachiyomi-all.comicskingdom-v1.6.1.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fourkhd": {
        "jar": "tachiyomi-all.fourkhd-v1.6.5.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "everiaclub": {
        "jar": "tachiyomi-all.everiaclub-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ososedki": {
        "jar": "tachiyomi-all.ososedki-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "plumics": {
        "jar": "tachiyomi-all.plumics-v1.6.2.jar",
        "langs": ["en", "es", "fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangapluscreators": {
        "jar": "tachiyomi-all.mangapluscreators-v1.6.2.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "novelcool": {
        "jar": "tachiyomi-all.novelcool-v1.6.2.jar",
        "langs": ["de", "en", "es", "fr", "it", "pt-BR", "ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadraft": {
        "jar": "tachiyomi-all.mangadraft-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "niadd": {
        "jar": "tachiyomi-all.niadd-v1.6.7.jar",
        "langs": ["de", "en", "es", "fr", "it", "pt-BR", "ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawkumame": {
        "jar": "tachiyomi-all.rawkumame-v1.6.4.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "globalcomix": {
        "jar": "tachiyomi-all.globalcomix-v1.6.3.jar",
        "langs": [
            "ar",
            "bg",
            "bn",
            "cs",
            "da",
            "de",
            "el",
            "en",
            "es",
            "fa",
            "fi",
            "fil",
            "fr",
            "he",
            "hi",
            "hu",
            "id",
            "it",
            "ja",
            "ko",
            "ms",
            "nl",
            "pl",
            "pt",
            "pt-BR",
            "ro",
            "ru",
            "sl",
            "sq",
            "sv",
            "ta",
            "th",
            "tr",
            "uk",
            "ur",
            "vi",
            "zh-Hans",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "internetarchive": {
        "jar": "tachiyomi-all.internetarchive-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "galleryepic": {
        "jar": "tachiyomi-all.galleryepic-v1.6.2.jar",
        "langs": ["en", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yaoime": {
        "jar": "tachiyomi-all.yaoime-v1.6.3.jar",
        "langs": [
            "ar",
            "cs",
            "de",
            "en",
            "es",
            "es-419",
            "fa",
            "fr",
            "hu",
            "id",
            "it",
            "ja",
            "ko",
            "mn",
            "pl",
            "pt",
            "pt-BR",
            "ru",
            "th",
            "tr",
            "uk",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pornpics": {
        "jar": "tachiyomi-all.pornpics-v1.6.3.jar",
        "langs": ["en"],
        "refresh_filters": True,
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonlook": {
        "jar": "tachiyomi-all.toonlook-v1.6.3.jar",
        "langs": ["all", "en", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pandachaika": {
        "jar": "tachiyomi-all.pandachaika-v1.6.3.jar",
        "langs": ["all", "en", "id", "ja", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "peppercarrot": {
        "jar": "tachiyomi-all.peppercarrot-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "swarm": {
        "jar": "tachiyomi-all.swarm-v1.6.0.jar",
        "langs": [
            "en",
            "es",
            "es-419",
            "fr",
            "id",
            "ko",
            "pl",
            "pt-BR",
            "ru",
            "th",
            "tr",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoons": {
        "jar": "tachiyomi-all.webtoons-v1.6.5.jar",
        "langs": ["de", "en", "es", "fr", "id", "th", "zh-Hant"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onisaga": {
        "jar": "tachiyomi-all.onisaga-v1.6.7.jar",
        "langs": ["all", "en", "es", "es-419", "fr", "ja", "pt", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicklive": {
        "jar": "tachiyomi-all.comicklive-v1.6.10.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaball": {
        "jar": "tachiyomi-all.mangaball-v1.6.8.jar",
        "langs": [
            "ar",
            "bg",
            "bn",
            "ca",
            "cs",
            "da",
            "de",
            "el",
            "en",
            "es",
            "fa",
            "fi",
            "fr",
            "he",
            "hi",
            "hu",
            "id",
            "is",
            "it",
            "ja",
            "kn",
            "ko",
            "ml",
            "ms",
            "ne",
            "nl",
            "no",
            "pl",
            "pt-BR",
            "ro",
            "ru",
            "sk",
            "sl",
            "sq",
            "sr",
            "sv",
            "ta",
            "th",
            "tr",
            "uk",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "projectsuki": {
        "jar": "tachiyomi-all.projectsuki-v1.6.3.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicboost": {
        "jar": "tachiyomi-ja.comicboost-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "arknightscomics": {
        "jar": "tachiyomi-en.arknightscomics-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mlbblore": {
        "jar": "tachiyomi-en.mlbblore-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ohjoysextoy": {
        "jar": "tachiyomi-en.ohjoysextoy-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bakai": {
        "jar": "tachiyomi-pt.bakai-v1.6.5.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "docomo": {
        "jar": "tachiyomi-ja.docomo-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tinyview": {
        "jar": "tachiyomi-en.tinyview-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xiaoaitoon": {
        "jar": "tachiyomi-tr.xiaoaitoon-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "theinterpretationofshadows": {
        "jar": "tachiyomi-en.theinterpretationofshadows-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "woaimanhua": {
        "jar": "tachiyomi-zh.woaimanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "despairmanga": {
        "jar": "tachiyomi-ar.despairmanga-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sunsetmanga": {
        "jar": "tachiyomi-tr.sunsetmanga-v1.6.57.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicabc": {
        "jar": "tachiyomi-zh.comicabc-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dongmanga": {
        "jar": "tachiyomi-th.dongmanga-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangarawbest": {
        "skip_page_list": True,
        "jar": "tachiyomi-ja.mangarawbest-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xlecx": {
        "jar": "tachiyomi-en.xlecx-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "piecomics": {
        "jar": "tachiyomi-ja.piecomics-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaparkpublisher": {
        "chapter_index": -1,
        "jar": "tachiyomi-ja.mangaparkpublisher-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "extrafabulouscomics": {
        "jar": "tachiyomi-en.extrafabulouscomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "banglamanga": {
        "jar": "tachiyomi-bn.banglamanga-v1.6.2.jar",
        "langs": ["bn"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "duskoryvile": {
        "jar": "tachiyomi-ar.duskoryvile-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sugocomics": {
        "jar": "tachiyomi-ja.sugocomics-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kotokotek": {
        "jar": "tachiyomi-en.kotokotek-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mhscans": {
        "jar": "tachiyomi-es.mhscans-v1.6.72.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "blitztoons": {
        "jar": "tachiyomi-pt.blitztoons-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacloud": {
        "jar": "tachiyomi-ar.mangacloud-v1.6.3.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "firecross": {
        "jar": "tachiyomi-ja.firecross-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "iqiyi": {
        "jar": "tachiyomi-zh.iqiyi-v1.6.2.jar",
        "langs": ["zh-Hans"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pashup": {
        "jar": "tachiyomi-ja.pashup-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangafive": {
        "jar": "tachiyomi-ja.mangafive-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicfesta": {
        "jar": "tachiyomi-ja.comicfesta-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "argosscan": {
        "jar": "tachiyomi-pt.argosscan-v1.6.30.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "araznovel": {
        "skip_page_list": True,
        "jar": "tachiyomi-tr.araznovel-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onlythebesthentai": {
        "jar": "tachiyomi-en.onlythebesthentai-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aquellosquetraducen": {
        "jar": "tachiyomi-es.aquellosquetraducen-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "peachbl": {
        "jar": "tachiyomi-ar.peachbl-v1.6.2.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "instahentai": {
        "jar": "tachiyomi-pt.instahentai-v1.6.0.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadusleri": {
        "jar": "tachiyomi-tr.mangadusleri-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mirrorkomik": {
        "jar": "tachiyomi-id.mirrorkomik-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "blackoutcomics": {
        "jar": "tachiyomi-pt.blackoutcomics-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fliptru": {
        "jar": "tachiyomi-pt.fliptru-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaplaza": {
        "jar": "tachiyomi-en.mangaplaza-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yanmaga": {
        "jar": "tachiyomi-ja.yanmaga-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "thewanderinginn": {
        "jar": "tachiyomi-en.thewanderinginn-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "characterdesignreferences": {
        "jar": "tachiyomi-en.characterdesignreferences-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kuramanga": {
        "jar": "tachiyomi-en.kuramanga-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyenqqvn": {
        "jar": "tachiyomi-vi.truyenqqvn-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kawiimanga": {
        "jar": "tachiyomi-ar.kawiimanga-v1.6.6.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tencentcomics": {
        "jar": "tachiyomi-zh.tencentcomics-v1.6.1.jar",
        "langs": ["zh-Hans"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gorakuweb": {
        "jar": "tachiyomi-ja.gorakuweb-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwashot": {
        "jar": "tachiyomi-es.manhwashot-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "creativecomic": {
        "jar": "tachiyomi-zh.creativecomic-v1.6.4.jar",
        "langs": ["zh-Hant"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kairatoon": {
        "jar": "tachiyomi-tr.kairatoon-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hattorimanga": {
        "jar": "tachiyomi-tr.hattorimanga-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaship": {
        "jar": "tachiyomi-tr.mangaship-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cmoa": {
        "jar": "tachiyomi-ja.cmoa-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nudemoon": {
        "jar": "tachiyomi-ru.nudemoon-v1.6.34.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manganova": {
        "jar": "tachiyomi-fr.manganova-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "animebbg": {
        "jar": "tachiyomi-es.animebbg-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicaso": {
        "jar": "tachiyomi-id.comicaso-v1.6.8.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "flamecomics": {
        "jar": "tachiyomi-en.flamecomics-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "trmanga": {
        "jar": "tachiyomi-tr.trmanga-v1.6.5.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonbr": {
        "jar": "tachiyomi-pt.toonbr-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lazymonkiscans": {
        "jar": "tachiyomi-en.lazymonkiscans-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dreammanga": {
        "jar": "tachiyomi-en.dreammanga-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ninegrid": {
        "jar": "tachiyomi-ru.ninegrid-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "honto": {
        "jar": "tachiyomi-ja.honto-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "unicomics": {
        "jar": "tachiyomi-ru.unicomics-v1.6.14.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ocecomic": {
        "jar": "tachiyomi-en.ocecomic-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dmm": {
        "jar": "tachiyomi-ja.dmm-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiknesia": {
        "jar": "tachiyomi-id.komiknesia-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cycomi": {
        "jar": "tachiyomi-ja.cycomi-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lavibitwindroom": {
        "jar": "tachiyomi-vi.lavibitwindroom-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hikarinagi": {
        "jar": "tachiyomi-zh.hikarinagi-v1.6.5.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jnovel": {
        "jar": "tachiyomi-en.jnovel-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nuviatoon": {
        "jar": "tachiyomi-en.nuviatoon-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kumanga": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.kumanga-v1.6.8.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "acgn": {
        "jar": "tachiyomi-zh.acgn-v1.6.0.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "karikari": {
        "jar": "tachiyomi-pt.karikari-v1.6.2.jar",
        "manga_index": 2,
        "chapter_index": -2,
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yupmanga": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.yupmanga-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sleptmanga": {
        "jar": "tachiyomi-tr.sleptmanga-v1.6.4.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "riztranslation": {
        "jar": "tachiyomi-id.riztranslation-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "meosua": {
        "jar": "tachiyomi-vi.meosua-v1.6.6.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sunshinebutterflyscans": {
        "jar": "tachiyomi-en.sunshinebutterflyscans-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cgbum": {
        "jar": "tachiyomi-id.cgbum-v1.6.2.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "aethonwebcomics": {
        "jar": "tachiyomi-en.aethonwebcomics-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rfdragonscan": {
        "jar": "tachiyomi-pt.rfdragonscan-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luvaholic": {
        "jar": "tachiyomi-vi.luvaholic-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tenkaiscan": {
        "jar": "tachiyomi-es.tenkaiscan-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tongli": {
        "jar": "tachiyomi-zh.tongli-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "poseidonscans": {
        "jar": "tachiyomi-fr.poseidonscans-v1.6.5.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "roxinha": {
        "skip_page_list": True,
        "jar": "tachiyomi-pt.roxinha-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangapoisk": {
        "jar": "tachiyomi-ru.mangapoisk-v1.6.18.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ritto": {
        "jar": "tachiyomi-es.ritto-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "booklive": {
        "jar": "tachiyomi-ja.booklive-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangalivre": {
        "skip_page_list": True,
        "jar": "tachiyomi-pt.mangalivre-v1.6.93.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vizshonenjump": {
        "jar": "tachiyomi-en.vizshonenjump-v1.6.31.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mehgazone": {
        "jar": "tachiyomi-en.mehgazone-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "boylove": {
        "jar": "tachiyomi-zh.boylove-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentainexus": {
        "jar": "tachiyomi-en.hentainexus-v1.6.22.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "funktoon": {
        "jar": "tachiyomi-pt.funktoon-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "coolmic": {
        "jar": "tachiyomi-en.coolmic-v1.6.4.jar",
        "manga_index": 1,
        "chapter_index": -1,
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwazone": {
        "jar": "tachiyomi-en.manhwazone-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaboxme": {
        "jar": "tachiyomi-ja.mangaboxme-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaone": {
        "jar": "tachiyomi-ja.mangaone-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "corocoroonline": {
        "jar": "tachiyomi-ja.corocoroonline-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "alphamanga": {
        "jar": "tachiyomi-en.alphamanga-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kuaikanmanhua": {
        "jar": "tachiyomi-zh.kuaikanmanhua-v1.6.1.jar",
        "langs": ["zh-Hans"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readtoon": {
        "jar": "tachiyomi-th.readtoon-v1.6.1.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ebookrenta": {
        "jar": "tachiyomi-en.ebookrenta-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dilar": {
        "skip_page_list": True,
        "jar": "tachiyomi-ar.dilar-v1.6.25.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nicovideoseiga": {
        "jar": "tachiyomi-ja.nicovideoseiga-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onfmangas": {
        "jar": "tachiyomi-es.onfmangas-v1.6.12.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vitruyen": {
        "jar": "tachiyomi-vi.vitruyen-v1.6.2.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hakusensha": {
        "jar": "tachiyomi-ja.hakusensha-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "holyscans": {
        "jar": "tachiyomi-tr.holyscans-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "chikari": {
        "jar": "tachiyomi-en.chikari-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sbxh": {
        "skip_page_list": True,
        "jar": "tachiyomi-ko.sbxh-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cuutruyenmoe": {
        "jar": "tachiyomi-vi.cuutruyenmoe-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mechacomic": {
        "jar": "tachiyomi-ja.mechacomic-v1.6.6.jar",
        "manga_index": 1,
        "chapter_index": -1,
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "reizucomics": {
        "jar": "tachiyomi-es.reizucomics-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comixtopia": {
        "jar": "tachiyomi-uk.comixtopia-v1.6.3.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "siimanga": {
        "jar": "tachiyomi-id.siimanga-v1.6.62.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fanon": {
        "jar": "tachiyomi-en.fanon-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "argoscomics": {
        "jar": "tachiyomi-pt.argoscomics-v1.6.65.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiwa": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.komiwa-v1.6.9.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatube": {
        "jar": "tachiyomi-de.mangatube-v1.6.2.jar",
        "langs": ["de"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "westmanga": {
        "jar": "tachiyomi-id.westmanga-v1.6.6.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tapastic": {
        "jar": "tachiyomi-en.tapastic-v1.6.6.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamo": {
        "jar": "tachiyomi-en.mangamo-v1.6.10.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiita": {
        "jar": "tachiyomi-it.hentaiita-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doujinio": {
        "jar": "tachiyomi-en.doujinio-v1.6.6.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "noyacg": {
        "jar": "tachiyomi-zh.noyacg-v1.6.8.jar",
        "langs": ["zh-Hant"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "goctruyentranhvui": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.goctruyentranhvui-v1.6.22.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "skymangas": {
        "jar": "tachiyomi-es.skymangas-v1.6.4.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahere": {
        "jar": "tachiyomi-en.mangahere-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mediocretoons": {
        "jar": "tachiyomi-pt.mediocretoons-v1.6.5.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "seitoon": {
        "jar": "tachiyomi-tr.seitoon-v1.6.2.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tailspace": {
        "jar": "tachiyomi-en.tailspace-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakutuphanem": {
        "jar": "tachiyomi-tr.mangakutuphanem-v1.6.1.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hv2tcomics": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.hv2tcomics-v1.6.5.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vihentai": {
        "jar": "tachiyomi-vi.vihentai-v1.6.6.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "remangas": {
        "jar": "tachiyomi-pt.remangas-v1.6.57.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "narasininja": {
        "jar": "tachiyomi-id.narasininja-v1.6.4.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "holotoon": {
        "jar": "tachiyomi-id.holotoon-v1.6.4.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "alphapolis": {
        "jar": "tachiyomi-ja.alphapolis-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "schalescans": {
        "jar": "tachiyomi-en.schalescans-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "flowercomics": {
        "jar": "tachiyomi-ja.flowercomics-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fodfuji": {
        "jar": "tachiyomi-ja.fodfuji-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cosmicscansid": {
        "jar": "tachiyomi-id.cosmicscansid-v1.6.4.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webdexscans": {
        "jar": "tachiyomi-en.webdexscans-v1.6.57.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nekopost": {
        "jar": "tachiyomi-th.nekopost-v1.6.19.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "theblank": {
        "jar": "tachiyomi-en.theblank-v1.6.8.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "drecomics": {
        "jar": "tachiyomi-ja.drecomics-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gibiverso": {
        "jar": "tachiyomi-pt.gibiverso-v1.6.0.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mikoroku": {
        "jar": "tachiyomi-id.mikoroku-v1.6.24.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dorotoons": {
        "jar": "tachiyomi-en.dorotoons-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kirakira": {
        "jar": "tachiyomi-vi.kirakira-v1.6.6.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "linemanga": {
        "jar": "tachiyomi-ja.linemanga-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komiic": {
        "jar": "tachiyomi-zh.komiic-v1.6.11.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ikigaimangas": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.ikigaimangas-v1.6.47.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabay": {
        "jar": "tachiyomi-en.mangabay-v1.6.6.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "vomic": {
        "jar": "tachiyomi-zh.vomic-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "catmanhwas": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.catmanhwas-v1.6.2.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tulinhtruyen": {
        "jar": "tachiyomi-vi.tulinhtruyen-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bookwalkerjp": {
        "skip_page_list": True,
        "jar": "tachiyomi-ja.bookwalkerjp-v1.6.8.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shadowmanga": {
        "jar": "tachiyomi-es.shadowmanga-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bookwalkertw": {
        "jar": "tachiyomi-zh.bookwalkertw-v1.6.2.jar",
        "langs": ["zh-Hant"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ridibooks": {
        "jar": "tachiyomi-ko.ridibooks-v1.6.2.jar",
        "langs": ["ko"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webnovel": {
        "jar": "tachiyomi-en.webnovel-v1.6.15.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakingdom": {
        "jar": "tachiyomi-ja.mangakingdom-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ganma": {
        "jar": "tachiyomi-ja.ganma-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ariverse": {
        "jar": "tachiyomi-vi.ariverse-v1.6.55.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "infinityscans": {
        "jar": "tachiyomi-en.infinityscans-v1.6.19.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadash": {
        "skip_page_list": True,
        "jar": "tachiyomi-pt.mangadash-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "coronaex": {
        "jar": "tachiyomi-ja.coronaex-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ono": {
        "jar": "tachiyomi-fr.ono-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "minotruyen": {
        "jar": "tachiyomi-vi.minotruyen-v1.6.9.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pixivcomic": {
        "jar": "tachiyomi-ja.pixivcomic-v1.6.9.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dgmanga": {
        "jar": "tachiyomi-uk.dgmanga-v1.6.5.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaizone": {
        "jar": "tachiyomi-it.hentaizone-v1.6.1.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dcuniverseinfinite": {
        "jar": "tachiyomi-en.dcuniverseinfinite-v1.6.5.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabuff": {
        "jar": "tachiyomi-ru.mangabuff-v1.6.8.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasaison": {
        "jar": "tachiyomi-ja.mangasaison-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuagui": {
        "jar": "tachiyomi-zh.manhuagui-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "batcave": {
        "jar": "tachiyomi-en.batcave-v1.6.14.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bilimanga": {
        "skip_page_list": True,
        "jar": "tachiyomi-zh.bilimanga-v1.6.20.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "spyfakku": {
        "skip_sort": [5],
        "jar": "tachiyomi-en.spyfakku-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webtoonlib": {
        "skip_page_list": True,
        "skip_search_query": True,
        "jar": "tachiyomi-en.webtoonlib-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "picacomic": {
        "jar": "tachiyomi-zh.picacomic-v1.6.15.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "magazinepocket": {
        "jar": "tachiyomi-ja.magazinepocket-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webnex": {
        "jar": "tachiyomi-en.webnex-v1.6.13.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "spectralscan": {
        "jar": "tachiyomi-pt.spectralscan-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kmanga": {
        "jar": "tachiyomi-en.kmanga-v1.6.8.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatr": {
        "jar": "tachiyomi-tr.mangatr-v1.6.29.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "desu": {
        "jar": "tachiyomi-ru.desu-v1.6.38.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "madokami": {
        "jar": "tachiyomi-en.madokami-v1.6.21.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lxhentai": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.lxhentai-v1.6.49.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuaren": {
        "jar": "tachiyomi-zh.manhuaren-v1.6.2.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangago": {
        "jar": "tachiyomi-en.mangago-v1.6.46.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hanabook": {
        "jar": "tachiyomi-fr.hanabook-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangano": {
        "jar": "tachiyomi-ja.mangano-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kuromangas": {
        "jar": "tachiyomi-pt.kuromangas-v1.6.3.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jumptoon": {
        "jar": "tachiyomi-ja.jumptoon-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "amebamanga": {
        "jar": "tachiyomi-ja.amebamanga-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comx": {
        "jar": "tachiyomi-ru.comx-v1.6.46.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "soraraw": {
        "jar": "tachiyomi-ja.soraraw-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "unext": {
        "jar": "tachiyomi-ja.unext-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "codearc": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.codearc-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "akaya": {
        "jar": "tachiyomi-es.akaya-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "reimanga": {
        "skip_page_list": True,
        "wait_for_preferences_filters": True,
        "jar": "tachiyomi-en.reimanga-v1.6.11.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "philiascans": {
        "jar": "tachiyomi-en.philiascans-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "softkomik": {
        "jar": "tachiyomi-id.softkomik-v1.6.8.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sokuyomi": {
        "jar": "tachiyomi-ja.sokuyomi-v1.6.2.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yurineko": {
        "jar": "tachiyomi-vi.yurineko-v1.6.11.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "emaqi": {
        "jar": "tachiyomi-en.emaqi-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hanabimanga": {
        "jar": "tachiyomi-zh.hanabimanga-v1.6.8.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "asurascans": {
        "jar": "tachiyomi-en.asurascans-v1.6.72.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ebookjapan": {
        "jar": "tachiyomi-ja.ebookjapan-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zebrack": {
        "jar": "tachiyomi-ja.zebrack-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "faust": {
        "jar": "tachiyomi-uk.faust-v1.6.6.jar",
        "langs": ["uk"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yurigarden": {
        "jar": "tachiyomi-vi.yurigarden-v1.6.15.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonkotsu": {
        "jar": "tachiyomi-en.toonkotsu-v1.6.10.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jinmantiantang": {
        "jar": "tachiyomi-zh.jinmantiantang-v1.6.66.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "procomic": {
        "skip_page_list": True,
        "skip_select": True,
        "jar": "tachiyomi-ar.procomic-v1.6.15.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bilibilimanga": {
        "jar": "tachiyomi-zh.bilibilimanga-v1.6.0.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bookwalker": {
        "jar": "tachiyomi-en.bookwalker-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "zaimanhua": {
        "jar": "tachiyomi-zh.zaimanhua-v1.6.3.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "baozimanhua": {
        "jar": "tachiyomi-zh.baozimanhua-v1.6.34.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readerstore": {
        "jar": "tachiyomi-ja.readerstore-v1.6.3.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "inkr": {
        "jar": "tachiyomi-en.inkr-v1.6.5.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatek": {
        "jar": "tachiyomi-ar.mangatek-v1.6.16.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwaread": {
        "jar": "tachiyomi-en.manhwaread-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "commitstrip": {
        "jar": "tachiyomi-all.commitstrip-v1.6.1.jar",
        "langs": ["en", "fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kusowanka": {
        "jar": "tachiyomi-all.kusowanka-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jagodibuja": {
        "jar": "tachiyomi-all.jagodibuja-v1.6.1.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasincensura": {
        "jar": "tachiyomi-all.mangasincensura-v1.6.2.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toomics": {
        "jar": "tachiyomi-all.toomics-v1.6.2.jar",
        "langs": [
            "de",
            "en",
            "es",
            "es-419",
            "fr",
            "it",
            "pt-BR",
            "ja",
            "th",
            "zh-Hans",
            "zh-Hant",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mitaku": {
        "jar": "tachiyomi-all.mitaku-v1.6.6.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ahrigallery": {
        "jar": "tachiyomi-all.ahrigallery-v1.6.2.jar",
        "langs": [
            "all",
            "de",
            "en",
            "es",
            "fr",
            "hu",
            "it",
            "ja",
            "ko",
            "nl",
            "pl",
            "pt-BR",
            "ru",
            "th",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "v2ph": {
        "jar": "tachiyomi-all.v2ph-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "buondua": {
        "jar": "tachiyomi-all.buondua-v1.6.13.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sxypix": {
        "jar": "tachiyomi-all.sxypix-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mango": {
        "jar": "tachiyomi-all.mango-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "honeytoon": {
        "jar": "tachiyomi-all.honeytoon-v1.6.2.jar",
        "langs": ["de", "en", "es", "fr", "it", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lemoon": {
        "jar": "tachiyomi-all.lemoon-v1.6.3.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yellownote": {
        "jar": "tachiyomi-all.yellownote-v1.6.3.jar",
        "langs": ["en", "es", "ko", "zh-Hans", "zh-Hant"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "bookorbit": {
        "jar": "tachiyomi-all.bookorbit-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "naisho": {
        "jar": "tachiyomi-all.naisho-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tappytoon": {
        "jar": "tachiyomi-all.tappytoon-v1.6.4.jar",
        "langs": ["de", "en", "fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "webcomics": {
        "jar": "tachiyomi-all.webcomics-v1.6.14.jar",
        "langs": ["en", "es", "fr", "id", "pt"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamillion": {
        "jar": "tachiyomi-all.mangamillion-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicfury": {
        "jar": "tachiyomi-all.comicfury-v1.6.1.jar",
        "langs": [
            "all",
            "de",
            "en",
            "es",
            "fi",
            "fr",
            "it",
            "ja",
            "other",
            "pl",
            "pt-BR",
            "ru",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xkcd": {
        "jar": "tachiyomi-all.xkcd-v1.6.2.jar",
        "langs": ["en", "es", "fr", "ru", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "akuma": {
        "jar": "tachiyomi-all.akuma-v1.6.12.jar",
        "langs": [
            "all",
            "ar",
            "ca",
            "ceb",
            "cs",
            "da",
            "de",
            "en",
            "eo",
            "es",
            "et",
            "fr",
            "hi",
            "hu",
            "id",
            "it",
            "ja",
            "jv",
            "ko",
            "nl",
            "pl",
            "pt",
            "ru",
            "tr",
            "uk",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaup": {
        "jar": "tachiyomi-all.mangaup-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentai3": {
        "jar": "tachiyomi-all.hentai3-v1.6.10.jar",
        "langs": [
            "all",
            "ar",
            "bg",
            "ceb",
            "cs",
            "de",
            "en",
            "es",
            "fr",
            "hu",
            "id",
            "is",
            "it",
            "ja",
            "jv",
            "ko",
            "la",
            "my",
            "nl",
            "pl",
            "pt",
            "ru",
            "th",
            "tl",
            "tr",
            "uk",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manta": {
        "jar": "tachiyomi-all.manta-v1.6.13.jar",
        "langs": ["en", "es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lezhin": {
        "jar": "tachiyomi-all.lezhin-v1.6.0.jar",
        "langs": ["de", "es", "fr", "th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yabai": {
        "jar": "tachiyomi-all.yabai-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonsutra": {
        "jar": "tachiyomi-all.toonsutra-v1.6.0.jar",
        "langs": [
            "bn",
            "en",
            "es",
            "gu",
            "hi",
            "id",
            "kn",
            "ml",
            "mr",
            "pt",
            "ta",
            "te",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sankakucomplex": {
        "jar": "tachiyomi-all.sankakucomplex-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comikey": {
        "skip_page_list": True,
        "jar": "tachiyomi-all.comikey-v1.6.15.jar",
        "langs": ["en", "es", "id", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaplus": {
        "jar": "tachiyomi-all.mangaplus-v1.6.69.jar",
        "langs": ["de", "en", "es", "fr", "id", "pt-BR", "ru", "th", "vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentailoop": {
        "jar": "tachiyomi-all.hentailoop-v1.6.1.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comicomoe": {
        "jar": "tachiyomi-all.comicomoe-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lunaranime": {
        "jar": "tachiyomi-all.lunaranime-v1.6.18.jar",
        "langs": ["all", "en", "id", "ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "deviantart": {
        "jar": "tachiyomi-all.deviantart-v1.6.15.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pixiv": {
        "jar": "tachiyomi-all.pixiv-v1.6.1.jar",
        "langs": ["en", "ja", "ko", "zh", "zh-tw"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "e621": {
        "jar": "tachiyomi-all.e621-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "namicomi": {
        "jar": "tachiyomi-all.namicomi-v1.6.3.jar",
        "langs": [
            "ar",
            "bg",
            "ca",
            "cs",
            "da",
            "de",
            "en",
            "es",
            "es-419",
            "fil",
            "fr",
            "he",
            "hi",
            "hu",
            "id",
            "it",
            "ja",
            "ko",
            "ms",
            "pl",
            "pt",
            "pt-BR",
            "ru",
            "th",
            "tr",
            "uk",
            "zh-Hans",
            "zh-Hant",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dlsite": {
        "jar": "tachiyomi-all.dlsite-v1.6.0.jar",
        "langs": [
            "en",
            "es",
            "fr",
            "id",
            "ja",
            "ko",
            "pt-BR",
            "th",
            "vi",
            "zh-Hans",
            "zh-Hant",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "luscious": {
        "jar": "tachiyomi-all.luscious-v1.6.4.jar",
        "langs": [
            "all",
            "de",
            "en",
            "es",
            "fr",
            "it",
            "ja",
            "ko",
            "other",
            "pt-BR",
            "th",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadex": {
        "jar": "tachiyomi-all.mangadex-v1.6.7.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kagane": {
        "jar": "tachiyomi-all.kagane-v1.6.42.jar",
        "langs": [
            "ar",
            "de",
            "en",
            "es",
            "es-419",
            "fr",
            "hi",
            "id",
            "it",
            "ja",
            "ko",
            "pl",
            "pt",
            "pt-BR",
            "ru",
            "th",
            "vi",
            "zh",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xcomic": {
        "jar": "tachiyomi-all.xcomic-v1.6.11.jar",
        "langs": [
            "af",
            "all",
            "ar",
            "az",
            "be",
            "bg",
            "bn",
            "ca",
            "ceb",
            "cs",
            "cv",
            "da",
            "de",
            "el",
            "en",
            "eo",
            "es",
            "es-419",
            "et",
            "eu",
            "fa",
            "fi",
            "fil",
            "fr",
            "ga",
            "gl",
            "gu",
            "he",
            "hi",
            "hr",
            "hu",
            "id",
            "is",
            "it",
            "ja",
            "jv",
            "ka",
            "kk",
            "km",
            "ko",
            "la",
            "lt",
            "lv",
            "ml",
            "mn",
            "mo",
            "mr",
            "ms",
            "my",
            "ne",
            "nl",
            "no",
            "other",
            "pl",
            "pt",
            "pt-BR",
            "ro",
            "ru",
            "sh",
            "si",
            "sk",
            "sl",
            "sq",
            "sr",
            "ss",
            "sv",
            "ta",
            "te",
            "th",
            "tr",
            "uk",
            "ur",
            "uz",
            "vi",
            "zh",
            "zh-Hant",
            "zu",
        ],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dogemanga": {
        "jar": "tachiyomi-zh.dogemanga-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaione": {
        "jar": "tachiyomi-ja.hentaione-v1.6.1.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dualeotruyen": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.dualeotruyen-v1.6.44.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dashtoon": {
        "jar": "tachiyomi-en.dashtoon-v1.6.1.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "submanhwa": {
        "jar": "tachiyomi-es.submanhwa-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangawt": {
        "jar": "tachiyomi-tr.mangawt-v1.6.57.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaireadio": {
        "jar": "tachiyomi-en.hentaireadio-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "futapo": {
        "jar": "tachiyomi-en.futapo-v1.6.0.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toontaku": {
        "jar": "tachiyomi-tr.toontaku-v1.6.4.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "golgebahcesi": {
        "skip_page_list": True,
        "jar": "tachiyomi-tr.golgebahcesi-v1.6.5.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ichijou": {
        "jar": "tachiyomi-es.ichijou-v1.6.3.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "0", "title": "missing"},
    },
    "scanmanga": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.scanmanga-v1.6.6.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "templescan": {
        "skip_page_list": True,
        "jar": "tachiyomi-en.templescan-v1.6.74.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manwa": {
        "jar": "tachiyomi-zh.manwa-v1.6.4.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nexusmangas": {
        "jar": "tachiyomi-pt.nexusmangas-v1.6.5.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "baozinho": {
        "jar": "tachiyomi-pt.baozinho-v1.6.2.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "capibaratraductor": {
        "jar": "tachiyomi-es.capibaratraductor-v1.6.5.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "damconuong": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.damconuong-v1.6.24.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "xxxyaoi": {
        "skip_page_list": True,
        "jar": "tachiyomi-pt.xxxyaoi-v1.6.82.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "wnacg": {
        "jar": "tachiyomi-zh.wnacg-v1.6.9.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "allanime": {
        "skip_page_list": True,
        "jar": "tachiyomi-en.allanime-v1.6.34.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "japscan": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.japscan-v1.6.5.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yaoimangaonline": {
        "jar": "tachiyomi-all.yaoimangaonline-v1.6.3.jar",
        "langs": ["all", "en", "es", "ja", "ko", "zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cubari": {
        "jar": "tachiyomi-all.cubari-v1.6.3.jar",
        "langs": ["all", "en", "other"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "stashapp": {
        "jar": "tachiyomi-all.stashapp-v1.6.2.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lanraragi": {
        "jar": "tachiyomi-all.lanraragi-v1.6.3.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "jellyfin": {
        "jar": "tachiyomi-all.jellyfin-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangafire": {
        "jar": "tachiyomi-all.mangafire-v1.6.44.jar",
        "langs": ["en", "es", "es-419", "fr", "ja", "pt", "pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "networkshare": {
        "jar": "tachiyomi-all.networkshare-v1.6.0.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komga": {
        "jar": "tachiyomi-all.komga-v1.6.76.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "homocdrs": {
        "jar": "tachiyomi-es.homocdrs-v1.6.20.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mhkami": {
        "jar": "tachiyomi-zh.mhkami-v1.6.0.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shonensemanal": {
        "jar": "tachiyomi-es.shonensemanal-v1.6.0.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "randomscan": {
        "jar": "tachiyomi-pt.randomscan-v1.6.4.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hniscantrad": {
        "jar": "tachiyomi-all.hniscantrad-v1.6.11.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangacorporation": {
        "jar": "tachiyomi-fr.mangacorporation-v1.6.7.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gto": {
        "jar": "tachiyomi-it.gto-v1.6.9.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lupiteam": {
        "jar": "tachiyomi-it.lupiteam-v1.6.9.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "tuttoanimemanga": {
        "jar": "tachiyomi-it.tuttoanimemanga-v1.6.11.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawfree": {
        "jar": "tachiyomi-ja.rawfree-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawlazy": {
        "jar": "tachiyomi-ja.rawlazy-v1.6.0.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaihand": {
        "jar": "tachiyomi-all.hentaihand-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuarm": {
        "jar": "tachiyomi-all.manhuarm-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwadashraw": {
        "jar": "tachiyomi-all.manhwadashraw-v1.6.71.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nhentaicom": {
        "jar": "tachiyomi-all.nhentaicom-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "anyonemanga": {
        "jar": "tachiyomi-ar.anyonemanga-v1.6.63.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hijala": {
        "jar": "tachiyomi-ar.hijala-v1.6.6.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangamtl": {
        "jar": "tachiyomi-en.mangamtl-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "setsuscans": {
        "jar": "tachiyomi-en.setsuscans-v1.6.69.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "barmanga": {
        "jar": "tachiyomi-es.barmanga-v1.6.77.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dragontranslationorg": {
        "jar": "tachiyomi-es.dragontranslationorg-v1.6.73.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasin": {
        "jar": "tachiyomi-es.mangasin-v1.6.6.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasnosekai": {
        "jar": "tachiyomi-es.mangasnosekai-v1.6.86.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwalatino": {
        "jar": "tachiyomi-es.manhwalatino-v1.6.76.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "taurusfansub": {
        "jar": "tachiyomi-es.taurusfansub-v1.6.73.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lelscanvf": {
        "jar": "tachiyomi-fr.lelscanvf-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahubfr": {
        "jar": "tachiyomi-fr.mangahubfr-v1.6.65.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonfr": {
        "jar": "tachiyomi-fr.toonfr-v1.6.63.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "komikzoid": {
        "jar": "tachiyomi-id.komikzoid-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sektekomik": {
        "jar": "tachiyomi-id.sektekomik-v1.6.1.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ddtteam": {
        "jar": "tachiyomi-it.ddtteam-v1.6.7.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hastateam": {
        "jar": "tachiyomi-it.hastateam-v1.6.7.jar",
        "langs": ["it"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaitecanet": {
        "jar": "tachiyomi-pt.hentaitecanet-v1.6.65.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "leitordemangas": {
        "jar": "tachiyomi-pt.leitordemangas-v1.6.59.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "littletyrant": {
        "jar": "tachiyomi-pt.littletyrant-v1.6.79.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manganyx": {
        "jar": "tachiyomi-pt.manganyx-v1.6.7.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasbrasuka": {
        "jar": "tachiyomi-pt.mangasbrasuka-v1.6.62.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mugiwarasoficial": {
        "jar": "tachiyomi-pt.mugiwarasoficial-v1.6.62.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "portalyaoi": {
        "jar": "tachiyomi-pt.portalyaoi-v1.6.68.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doodmanga": {
        "jar": "tachiyomi-th.doodmanga-v1.6.65.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakimi": {
        "jar": "tachiyomi-th.mangakimi-v1.6.5.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuabug": {
        "jar": "tachiyomi-th.manhuabug-v1.6.65.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhuathai": {
        "jar": "tachiyomi-th.manhuathai-v1.6.65.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manhwabreakup": {
        "jar": "tachiyomi-th.manhwabreakup-v1.6.65.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "averisfansub": {
        "jar": "tachiyomi-tr.averisfansub-v1.6.65.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "doctruyen3q": {
        "jar": "tachiyomi-vi.doctruyen3q-v1.6.46.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "moetruyen": {
        "jar": "tachiyomi-vi.moetruyen-v1.6.24.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nettruyenco": {
        "jar": "tachiyomi-vi.nettruyenco-v1.6.21.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nettruyenviet": {
        "jar": "tachiyomi-vi.nettruyenviet-v1.6.12.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nettruyenx": {
        "jar": "tachiyomi-vi.nettruyenx-v1.6.14.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nhattruyen": {
        "jar": "tachiyomi-vi.nhattruyen-v1.6.34.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toptruyen": {
        "jar": "tachiyomi-vi.toptruyen-v1.6.55.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "ero18x": {
        "jar": "tachiyomi-en.ero18x-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hayalistic": {
        "jar": "tachiyomi-tr.hayalistic-v1.6.71.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "magusmanga": {
        "jar": "tachiyomi-en.magusmanga-v1.6.77.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "lagoonscans": {
        "jar": "tachiyomi-en.lagoonscans-v1.6.3.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "goonscans": {
        "jar": "tachiyomi-ar.goonscans-v1.6.4.jar",
        "langs": ["ar"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "comizy": {
        "jar": "tachiyomi-en.comizy-v1.6.14.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentai4free": {
        "jar": "tachiyomi-en.hentai4free-v1.6.65.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangabuddy": {
        "jar": "tachiyomi-en.mangabuddy-v1.6.45.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangafoxfun": {
        "jar": "tachiyomi-en.mangafoxfun-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahereonl": {
        "jar": "tachiyomi-en.mangahereonl-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangahubio": {
        "jar": "tachiyomi-en.mangahubio-v1.6.51.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangakakalotfun": {
        "jar": "tachiyomi-en.mangakakalotfun-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "manganel": {
        "jar": "tachiyomi-en.manganel-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaonlinefun": {
        "jar": "tachiyomi-en.mangaonlinefun-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangapandaonl": {
        "jar": "tachiyomi-en.mangapandaonl-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangareadersite": {
        "jar": "tachiyomi-en.mangareadersite-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangataro": {
        "jar": "tachiyomi-all.mangataro-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangatoday": {
        "jar": "tachiyomi-en.mangatoday-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onemangaco": {
        "jar": "tachiyomi-en.onemangaco-v1.6.41.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onemangainfo": {
        "jar": "tachiyomi-en.onemangainfo-v1.6.42.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rizzcomic": {
        "jar": "tachiyomi-en.rizzcomic-v1.6.19.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "roliascan": {
        "jar": "tachiyomi-en.roliascan-v1.6.2.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "toonilyme": {
        "jar": "tachiyomi-en.toonilyme-v1.6.16.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaiscanreader": {
        "jar": "tachiyomi-fr.hentaiscanreader-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "scanreader": {
        "jar": "tachiyomi-fr.scanreader-v1.6.4.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kiryuu": {
        "jar": "tachiyomi-id.kiryuu-v1.6.62.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "natsu": {
        "jar": "tachiyomi-id.natsu-v1.6.43.jar",
        "langs": ["id"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "miuraw": {
        "jar": "tachiyomi-ja.rawxz-v1.6.5.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "rawkuma": {
        "jar": "tachiyomi-ja.rawkuma-v1.6.44.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "apecomics": {
        "jar": "tachiyomi-pt.apecomics-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "pizzariascan": {
        "jar": "tachiyomi-pt.pizzariascan-v1.6.1.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yaoifanclub": {
        "jar": "tachiyomi-pt.yaoifanclub-v1.6.68.jar",
        "langs": ["pt-BR"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "henchan": {
        "jar": "tachiyomi-ru.henchan-v1.6.3.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangachan": {
        "jar": "tachiyomi-ru.mangachan-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "yaoichan": {
        "jar": "tachiyomi-ru.yaoichan-v1.6.2.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "cmanhua": {
        "jar": "tachiyomi-en.cmanhua-v1.6.1.jar",
        "langs": ["zh"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "koakuma": {
        "jar": "tachiyomi-all.koharu-v1.6.6.jar",
        "langs": ["all"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "allhentai": {
        "jar": "tachiyomi-ru.allhentai-v1.6.74.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "readmanga": {
        "jar": "tachiyomi-ru.readmanga-v1.6.97.jar",
        "langs": ["ru"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "medamtruyen": {
        "jar": "tachiyomi-vi.medamtruyen-v1.6.16.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "shonenjumpplus": {
        "jar": "tachiyomi-ja.shonenjumpplus-v1.6.4.jar",
        "langs": ["ja"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "noblescans": {
        "jar": "tachiyomi-fr.noblescans-v1.6.1.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "truyentranhdammy": {
        "jar": "tachiyomi-vi.truyentranhdammy-v1.6.69.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasoriginesfr": {
        "jar": "tachiyomi-fr.mangasoriginesfr-v1.6.63.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gafeland": {
        "jar": "tachiyomi-tr.gafeland-v1.6.3.jar",
        "langs": ["tr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "gedecomix": {
        "jar": "tachiyomi-en.gedecomix-v1.6.66.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "topcomicporno": {
        "jar": "tachiyomi-es.topcomicporno-v1.6.66.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasuper": {
        "jar": "tachiyomi-th.mangasuper-v1.6.65.jar",
        "langs": ["th"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "echomanga": {
        "jar": "tachiyomi-es.echomanga-v1.6.1.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "fapmanga": {
        "jar": "tachiyomi-vi.fapmanga-v1.6.1.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "dede": {
        "jar": "tachiyomi-vi.dede-v1.6.3.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "nebulascans": {
        "jar": "tachiyomi-fr.nebulascans-v1.6.0.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "japscanst": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.japscanst-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "kanakonohast": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.kanakonohast-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangadraftst": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.mangadraftst-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangasoriginesst": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.mangasoriginesst-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "sushiscanst": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.sushiscanst-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "universotakust": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.universotakust-v1.6.2.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "coffeemangaunoriginal": {
        "skip_page_list": True,
        "jar": "tachiyomi-en.coffeemangaunoriginal-v1.6.62.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "emperorscan": {
        "skip_page_list": True,
        "jar": "tachiyomi-es.emperorscan-v1.6.76.jar",
        "langs": ["es"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onlyyaoiscantrad": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.onlyyaoiscantrad-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "onlyyuriscantrad": {
        "skip_page_list": True,
        "jar": "tachiyomi-fr.onlyyuriscantrad-v1.6.3.jar",
        "langs": ["fr"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "hentaicube": {
        "skip_page_list": True,
        "jar": "tachiyomi-vi.hentaicube-v1.6.112.jar",
        "langs": ["vi"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
    "mangaclouden": {
        "skip_page_list": True,
        "jar": "tachiyomi-en.mangacloud-v1.6.4.jar",
        "langs": ["en"],
        "query": "love",
        "missing": {"url": "AUTO", "title": "missing"},
    },
}


LOCAL_REPLAY = HERE / ".local-replay"
COSMIC_JAR = "tachiyomi-id.cosmicscansid-v1.6.5.jar"
RPC_TIMEOUT = 180
SOLVER_TIMEOUT = 90


def solver_properties(mode: str) -> list[str]:
    prefix = "-Dsuwayomi.tachidesk.config.server.flareSolverr"
    url = os.environ.get("FLARESOLVERR_URL") or os.environ.get("BYPARR_URL")
    if mode != "record":
        return [f"{prefix}Enabled=false"]
    if url is None or url == "":
        return []
    try:
        parts = urlsplit(url)
        valid = (
            parts.scheme in {"http", "https"}
            and parts.hostname is not None
            and re.fullmatch(r"[a-zA-Z0-9._:-]+", parts.hostname) is not None
            and parts.username is None
            and parts.port != 0
            and not parts.netloc.endswith(":")
            and not re.search(r"[\\?#\s\x00-\x1f]", url)
            and not parts.path.rstrip("/").endswith("/v1")
        )
    except ValueError:
        valid = False
    if not valid:
        raise ValueError(
            "Invalid solver base URL (expected http(s)://host[:port], without /v1)"
        )
    return [
        f"{prefix}Enabled=true",
        f"{prefix}Url={url.rstrip('/')}",
        f"{prefix}Timeout={SOLVER_TIMEOUT}",
    ]


class Host:
    def __init__(self, tape: Path, mode: str, data_root: Path, log: TextIO) -> None:
        env = dict(os.environ, HOST_HTTP_TAPE=str(tape), HOST_HTTP_TAPE_MODE=mode)
        jvm_props = solver_properties(mode)
        entry = "suwayomi.tachidesk.host.MainKt"
        if (
            tape.is_relative_to(LOCAL_REPLAY)
            and tape.parent.parent.name == "cosmicscansid"
        ):
            if mode == "record":
                tape.mkdir(exist_ok=True)
            entry = str(HERE / "CosmicReplay.java")
        self.proc = subprocess.Popen(
            [
                "java",
                *jvm_props,
                "-cp",
                f"{HOST_JAR}{SEP}{SERVER_JAR}",
                entry,
                str(data_root),
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=log,
            text=True,
            encoding="utf-8",
            env=env,
        )
        if self.proc.stdin is None or self.proc.stdout is None:
            self.proc.kill()
            self.proc.wait()
            raise RuntimeError("host pipes missing")
        self.stdin = self.proc.stdin
        self.stdout = self.proc.stdout
        self.next_id = 0
        self.worker = ThreadPoolExecutor(max_workers=1)

    def call(self, method: str, params: JsonObject) -> JsonObject:
        pending = self.worker.submit(self._exchange, method, params)
        try:
            return pending.result(timeout=RPC_TIMEOUT)
        except TimeoutError as error:
            raise TimeoutError(
                f"host RPC {method} timed out after {RPC_TIMEOUT}s"
            ) from error

    def _exchange(self, method: str, params: JsonObject) -> JsonObject:
        self.next_id += 1
        line = json.dumps(
            {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        )
        self.stdin.write(line + "\n")
        self.stdin.flush()
        while True:
            text = self.stdout.readline()
            if not text:
                raise RuntimeError("host exited")
            message = cast(JsonValue, json.loads(text))
            if isinstance(message, dict) and message.get("id") == self.next_id:
                return message

    def __enter__(self) -> Self:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc_value: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        try:
            if exc_type is None:
                self.stdin.close()
                try:
                    status = self.proc.wait(timeout=2)
                    if status:
                        raise RuntimeError(f"host exited with status {status}")
                    return
                except subprocess.TimeoutExpired:
                    pass
        finally:
            if self.proc.poll() is None:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
            self.worker.shutdown()
            self.stdin.close()
            self.stdout.close()


def same(expected: JsonValue, actual: JsonValue, shift: int) -> bool:
    if isinstance(expected, dict) and isinstance(actual, dict):
        genres = actual.get("genres")
        if (
            "genres" not in expected
            and isinstance(expected.get("genre"), str)
            and actual.get("genre") is None
            and isinstance(genres, list)
            and all(isinstance(item, str) for item in genres)
        ):
            actual = actual.copy()
            actual["genre"] = ", ".join(
                item for item in genres if isinstance(item, str)
            )
            del actual["genres"]
        if expected.keys() != actual.keys():
            return False
        for key in expected:
            expected_val = expected[key]
            actual_val = actual[key]
            if (
                key == "date_upload"
                and isinstance(expected_val, int)
                and isinstance(actual_val, int)
            ):
                if (
                    expected_val != actual_val
                    and abs(actual_val - expected_val - shift) > 10000
                ):
                    return False
            elif not same(expected_val, actual_val, shift):
                return False
        return True
    if isinstance(expected, list) and isinstance(actual, list):
        return len(expected) == len(actual) and all(
            same(e, a, shift) for e, a in zip(expected, actual, strict=False)
        )
    return expected == actual


def run_case(
    host: Host,
    out: Path,
    mode: str,
    name: str,
    method: str,
    params: JsonObject,
    failures: list[str],
) -> JsonValue:
    started = int(time.time() * 1000)
    reply = host.call(method, params)
    case: JsonObject = {"method": method, "params": params}
    if "error" in reply:
        err = reply["error"]
        if not isinstance(err, dict) or not isinstance(err.get("code"), int):
            raise RuntimeError(f"invalid error response for {method}")
        message = err.get("message")
        if isinstance(message, str) and message.startswith("tape:"):
            raise RuntimeError(message)
        case["error"] = {k: err[k] for k in ("code", "message") if k in err}
    else:
        case["result"] = reply["result"]
    path = out / f"{name}.json"
    if mode == "record":
        case["recordedAt"] = started
        path.write_text(
            json.dumps(case, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        time.sleep(1)
    else:
        if not path.exists():
            failures.append(name)
            print(f"FAIL {path.parent.name}/{name} (missing)")
            return None
        expected = cast(JsonValue, json.loads(path.read_text(encoding="utf-8")))
        if not isinstance(expected, dict):
            raise RuntimeError(f"invalid case: {path}")
        recorded_at = expected.pop("recordedAt", started)
        shift = started - (recorded_at if isinstance(recorded_at, int) else started)
        if not same(expected, case, shift):
            failures.append(name)
            path.with_suffix(".actual").write_text(
                json.dumps(case, indent=1, ensure_ascii=False) + "\n", encoding="utf-8"
            )
            print(f"FAIL {path.parent.name}/{name}")
        else:
            print(f"PASS {path.parent.name}/{name}")
    return case.get("result")


def loaded_filters(host: Host, sid: JsonValue) -> list[JsonValue]:
    for _ in range(30):
        values = host.call("source.filters", {"sourceId": sid}).get("result")
        if not isinstance(values, list):
            raise RuntimeError("invalid source.filters result")
        if not any(
            isinstance(item, dict) and item.get("name") == "Tap 'Reset' to load filters"
            for item in values
        ):
            return values
        time.sleep(0.1)
    raise RuntimeError("filter data did not load")


def missing_url(url: str) -> str:
    parts = urlsplit(url)
    head = parts.path.rstrip("/").rpartition("/")[0]
    suffix = "/" if parts.path.endswith("/") else ""
    return parts._replace(
        path=f"{head}/zzzz-missing{suffix}", query="", fragment=""
    ).geturl()


def scenario(
    host: Host,
    out: Path,
    mode: str,
    sid: JsonValue,
    conf: ExtConf,
    supports_latest: bool,
    failures: list[str],
) -> None:
    visited: set[str] = set()

    def case(name: str, method: str, **params: JsonValue) -> JsonValue:
        visited.add(name)
        return run_case(
            host, out, mode, name, method, dict(params, sourceId=sid), failures
        )

    case("01-info", "source.info")
    filters = case("02-filters", "source.filters")
    if conf.get("wait_for_preferences_filters", False):
        filters = loaded_filters(host, sid)
    case("03-preferences", "source.preferences")
    popular = case("04-popular-1", "source.popular", page=1)
    mangas = popular.get("mangas") if isinstance(popular, dict) else None
    if mode == "record" and (not isinstance(mangas, list) or not mangas):
        raise RuntimeError("source.popular page 1 failed or returned no manga")
    case("05-popular-2", "source.popular", page=2)
    if supports_latest:
        case("06-latest-1", "source.latest", page=1)
    if conf.get("wait_for_filters", False):
        filters = loaded_filters(host, sid)
    if not conf.get("skip_search_query", False):
        case(
            "07-search-query",
            "source.search",
            page=1,
            query=conf["query"],
            filters=[],
        )
        case(
            "08-search-query-2",
            "source.search",
            page=2,
            query=conf["query"],
            filters=[],
        )
    if conf.get("refresh_filters", False):
        filters = loaded_filters(host, sid)
    if isinstance(filters, list):
        for position, item in enumerate(filters):
            if not isinstance(item, dict):
                continue
            values = item.get("values")
            if (
                not conf.get("skip_select", False)
                and item.get("type") == "Select"
                and isinstance(values, list)
                and len(values) > 1
            ):
                for index in range(1, len(values)):
                    case(
                        f"09-search-select-{position}-{index}",
                        "source.search",
                        page=1,
                        query="",
                        filters=[{"position": position, "selectState": index}],
                    )
                break
            if (
                item.get("type") == "Sort"
                and isinstance(values, list)
                and len(values) > 1
            ):
                skip_sort = set(conf.get("skip_sort", ()))
                for index in range(len(values)):
                    if index in skip_sort:
                        continue
                    case(
                        f"09-search-sort-{position}-{index}",
                        "source.search",
                        page=1,
                        query="",
                        filters=[
                            {
                                "position": position,
                                "sortState": {"index": index, "ascending": False},
                            }
                        ],
                    )
                break
    manga_index = conf.get("manga_index", 0)
    if isinstance(mangas, list) and 0 <= manga_index < len(mangas):
        manga = mangas[manga_index]
    elif (fallback := conf.get("fallback_manga")) is not None:
        manga = {
            "title": fallback["title"],
            "url": fallback["url"],
            "status": 0,
            "initialized": False,
            "update_strategy": "ALWAYS_UPDATE",
            "memo": dict[str, JsonValue](),
        }
    else:
        manga = None
    if not isinstance(manga, dict):
        if mode == "record" or any(
            path.stem not in visited for path in out.glob("*.json")
        ):
            raise RuntimeError("source.popular did not provide the selected manga")
        return
    update = case(
        "10-manga-update",
        "source.mangaUpdate",
        manga=manga,
        chapters=[],
        fetchDetails=True,
        fetchChapters=True,
    )
    raw_chapters = update.get("chapters") if isinstance(update, dict) else None
    if mode == "record" and (
        not isinstance(update, dict)
        or not isinstance(update.get("manga"), dict)
        or not isinstance(raw_chapters, list)
    ):
        raise RuntimeError("source.mangaUpdate failed for the selected manga")
    chapters = raw_chapters if isinstance(raw_chapters, list) else []
    case("11-urls", "source.urls", manga=manga, chapters=chapters[:3])
    chapter_index = conf.get("chapter_index", 0)
    if not conf.get("skip_page_list", False) and -len(chapters) <= chapter_index < len(
        chapters
    ):
        pages = case("12-page-list", "source.pageList", chapter=chapters[chapter_index])
        if (
            isinstance(pages, list)
            and pages
            and isinstance(pages[0], dict)
            and not bool(pages[0].get("imageUrl"))
        ):
            case("13-image-url", "source.imageUrl", page=pages[0])
    missing: JsonObject = {**manga, **conf["missing"]}
    url = manga.get("url")
    if missing.get("url") == "AUTO_PATH" and isinstance(url, str):
        missing["url"] = missing_url(url)
    elif missing.get("url") == "AUTO" and isinstance(url, str):
        head = url.rstrip("/").rpartition("/")[0]
        missing["url"] = head + "/zzzz-missing" + ("/" if url.endswith("/") else "")
    case(
        "14-details-missing",
        "source.mangaUpdate",
        manga=missing,
        chapters=[],
        fetchDetails=True,
        fetchChapters=False,
    )
    case(
        "15-chapters-missing",
        "source.mangaUpdate",
        manga=missing,
        chapters=[],
        fetchDetails=False,
        fetchChapters=True,
    )
    if mode == "replay":
        unvisited = {path.stem for path in out.glob("*.json")} - visited
        if unvisited:
            raise RuntimeError(f"cases skipped during replay: {sorted(unvisited)}")


def load(host: Host, conf: ExtConf) -> list[JsonObject]:
    loaded = host.call(
        "ext.load",
        {
            "jarPath": str(HERE / "ext" / conf["jar"]),
            "className": "keiyoushi.source.Generated",
        },
    )
    if "error" in loaded:
        raise RuntimeError(loaded["error"])
    result = loaded.get("result")
    if not isinstance(result, list):
        raise RuntimeError("invalid ext.load result")
    return [item for item in result if isinstance(item, dict)]


def publish(staged: Path, base: Path) -> None:
    if base.is_symlink() or (base.exists() and not base.is_dir()):
        raise ValueError(f"Expected recording directory: {base}")
    if not base.exists():
        staged.rename(base)
        return
    libc = ctypes.CDLL(None, use_errno=True)
    source, target = os.fsencode(staged), os.fsencode(base)
    if sys.platform == "linux" and hasattr(libc, "renameat2"):
        at_fdcwd, rename_exchange = -100, 2
        result = libc.renameat2(at_fdcwd, source, at_fdcwd, target, rename_exchange)
    elif sys.platform == "darwin":
        rename_swap = 2
        result = libc.renamex_np(source, target, rename_swap)
    else:
        raise OSError("This system cannot atomically exchange recording directories")
    if result != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), base)


def run_suite(name: str, conf: ExtConf, base: Path, mode: str) -> None:
    failures: list[str] = []
    if not conf["langs"]:
        raise ValueError("No languages configured")
    for lang in conf["langs"]:
        out = base / lang
        if mode == "record":
            out.mkdir(parents=True)
        elif not out.is_dir():
            raise FileNotFoundError(out)
        path = HERE / f"{name}-{lang}-{mode}.log"
        try:
            with (
                tempfile.TemporaryDirectory(prefix=f"ext-record-{name}-") as root,
                path.open("w", encoding="utf-8") as log,
                Host(out / "tape", mode, Path(root), log) as host,
            ):
                info = next(
                    (i for i in load(host, conf) if i.get("lang") == lang), None
                )
                if info is None:
                    raise RuntimeError(f"source did not load language {lang}")
                scenario(
                    host,
                    out,
                    mode,
                    info["id"],
                    conf,
                    bool(info.get("supportsLatest", True)),
                    failures,
                )
        except Exception as error:
            with path.open(encoding="utf-8", errors="replace") as lines:
                for line in lines:
                    if line.startswith("Solver failure:"):
                        raise RuntimeError(line.strip()) from error
            raise RuntimeError(f"{mode} {lang}: {error} (see {path.name})") from error
    if failures:
        raise RuntimeError(f"{len(failures)} cases failed")


def run_extension(name: str, mode: str) -> None:
    conf = EXTS[name]
    if mode == "langs":
        with (
            tempfile.TemporaryDirectory(prefix=f"ext-langs-{name}-") as root,
            open(os.devnull, "w", encoding="utf-8") as log,
            Host(Path(root) / "tape", "record", Path(root), log) as host,
        ):
            found = {str(i.get("lang")) for i in load(host, conf)}
            print(name, " ".join(sorted(found)), flush=True)
        return
    base = HERE / name
    if name == "cosmicscansid" and (mode == "record" or (LOCAL_REPLAY / name).is_dir()):
        LOCAL_REPLAY.mkdir(mode=0o700, exist_ok=True)
        if LOCAL_REPLAY.is_symlink() or LOCAL_REPLAY.stat().st_mode & 0o077:
            raise PermissionError("Local replay directory must be private")
        base = LOCAL_REPLAY / name
        conf = conf.copy()
        conf.update(jar=COSMIC_JAR, manga_index=1, chapter_index=-1)
        print(f"Using private local replay for {name}", flush=True)
    if not (HERE / "ext" / conf["jar"]).is_file():
        raise FileNotFoundError(conf["jar"])
    if mode == "replay":
        run_suite(name, conf, base, mode)
        return
    with tempfile.TemporaryDirectory(dir=base.parent, prefix=f".{name}-") as tmp:
        staged = Path(tmp) / name
        if base.parent == LOCAL_REPLAY:
            staged = Path(tmp) / LOCAL_REPLAY.name / name
        run_suite(name, conf, staged, "record")
        run_suite(name, conf, staged, "replay")
        publish(staged, base)


def main() -> None:
    if len(sys.argv) < 2:
        raise SystemExit("Usage: record.py {record,replay,langs} [extension ...]")
    mode = sys.argv[1]
    if mode not in {"record", "replay", "langs"}:
        raise ValueError(f"unknown mode: {mode}")
    for jar in (SERVER_JAR, HOST_JAR):
        if not jar.is_file():
            raise FileNotFoundError(f"Missing {jar}; build the extension host first")
    failures = 0
    for name in sys.argv[2:] or list(EXTS):
        try:
            run_extension(name, mode)
        except Exception as error:
            failures += 1
            print(f"FAIL {name}: {error}", file=sys.stderr, flush=True)
    if failures:
        raise SystemExit(f"{failures} extension(s) failed")


if __name__ == "__main__":
    main()
