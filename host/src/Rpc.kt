package suwayomi.tachidesk.host

import kotlinx.serialization.json.JsonElement

class RpcException(
    val code: Int,
    message: String,
    val data: JsonElement?,
) : Exception(message)