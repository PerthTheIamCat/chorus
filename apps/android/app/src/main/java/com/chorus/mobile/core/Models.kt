package com.chorus.mobile.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

val ChorusJson: Json = Json {
    ignoreUnknownKeys = true
    isLenient = true
    coerceInputValues = true
    encodeDefaults = true
}

@Serializable
data class HealthResponse(
    val status: String = "",
    val version: String = "",
)

@Serializable
data class PairingCompleteRequest(
    @SerialName("pairing_token") val pairingToken: String,
    @SerialName("device_name") val deviceName: String,
)

@Serializable
data class PairingCompleteResponse(
    @SerialName("device_id") val deviceId: String,
    @SerialName("device_name") val deviceName: String = "",
    @SerialName("auth_token") val authToken: String,
    @SerialName("paired_at") val pairedAt: Long = 0L,
    @SerialName("last_seen_at") val lastSeenAt: Long = 0L,
)

@Serializable
data class SessionSummary(
    val id: String,
    val project: String = "",
    val title: String = "",
    val agent: String = "",
    val model: String = "",
    val status: String = "",
    @SerialName("updated_at") val updatedAt: Long = 0L,
    val preview: String = "",
) {
    val isWaiting: Boolean get() = status == "waiting"
    val isRunning: Boolean get() = status == "running"
    val isIdle: Boolean get() = status == "idle"
}

@Serializable
data class SessionsResponse(
    val machine: String = "",
    val sessions: List<SessionSummary> = emptyList(),
)

@Serializable
data class ThreadMessage(
    val seq: Long,
    val kind: String = "",
    val text: String = "",
    val agent: String? = null,
    val status: String? = null,
    val at: Long = 0L,
)

@Serializable
data class AskPrompt(
    val id: String,
    val kind: String = "",
    val agent: String = "",
    val title: String = "",
    val detail: String = "",
    val options: List<String> = emptyList(),
    @SerialName("allow_other") val allowOther: Boolean = false,
)

@Serializable
data class ThreadResponse(
    val session: SessionSummary,
    val messages: List<ThreadMessage> = emptyList(),
    val more: Boolean = false,
    val ask: AskPrompt? = null,
)

@Serializable
data class SendMessageRequest(
    val text: String,
    @SerialName("client_id") val clientId: String,
)

@Serializable
data class SendMessageResponse(
    val accepted: Boolean = false,
    val queued: Boolean = false,
)

@Serializable
data class OkResponse(
    val ok: Boolean = false,
    /** After a stop: messages queued from a phone that will not be sent now. */
    val text: String = "",
)

@Serializable
data class AnswerAskRequest(
    val answer: String,
)

@Serializable
data class ChangedFile(
    val path: String,
    val added: Int = 0,
    val removed: Int = 0,
    val status: String = "",
)

@Serializable
data class ChangesResponse(
    val files: List<ChangedFile> = emptyList(),
)

@Serializable
data class FileDiffResponse(
    val path: String = "",
    val diff: String = "",
)

@Serializable
data class ApiErrorBody(
    val error: String = "",
)

@Serializable
data class SseMessagePayload(
    val session: String,
    val message: ThreadMessage,
)

@Serializable
data class SseLivePayload(
    val session: String,
    val agent: String = "",
    val text: String = "",
)

@Serializable
data class SseAskPayload(
    val session: String,
    val ask: AskPrompt? = null,
)

sealed interface SseEvent {
    data class SessionUpdated(val session: SessionSummary) : SseEvent
    data class MessageAdded(val sessionId: String, val message: ThreadMessage) : SseEvent
    data class LiveReply(val sessionId: String, val agent: String, val text: String) : SseEvent
    data class AskUpdated(val sessionId: String, val ask: AskPrompt?) : SseEvent
}

data class PairedConfig(
    val endpoint: String,
    val authToken: String,
    val deviceId: String,
    val deviceName: String,
    val machineName: String = "",
)
