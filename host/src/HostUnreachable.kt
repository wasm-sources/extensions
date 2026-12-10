package suwayomi.tachidesk.manga.impl.util.network

import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.UnknownHostException

fun Throwable.isHostUnreachable(): Boolean =
    generateSequence(this) { it.cause }
        .take(MAX_CAUSE_DEPTH)
        .any { it is UnknownHostException || it is ConnectException || it is NoRouteToHostException }

private const val MAX_CAUSE_DEPTH = 16
