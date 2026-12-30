package com.chorus.mobile.state

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import com.chorus.mobile.core.AskPrompt
import com.chorus.mobile.core.ChangedFile
import com.chorus.mobile.core.ChorusApiClient
import com.chorus.mobile.core.ChorusApiException
import com.chorus.mobile.core.PairedConfig
import com.chorus.mobile.core.PairingLinkParser
import com.chorus.mobile.core.PairingLinkResult
import com.chorus.mobile.core.SessionSummary
import com.chorus.mobile.core.SseClient
import com.chorus.mobile.core.SseEvent
import com.chorus.mobile.core.SseStreamSignal
import com.chorus.mobile.core.ThreadMessage
import com.chorus.mobile.core.ThreadOrganizer
import com.chorus.mobile.core.Knock
import com.chorus.mobile.data.NearbyMacs
import com.chorus.mobile.data.PairingStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.util.UUID

enum class ConnectionStatus {
    CONNECTING,
    CONNECTED,
    RECONNECTING,
    OFFLINE,
}

/** Asking a Mac found on the network, until both screens said yes. */
data class KnockUiState(
    val mac: String,
    val digits: String? = null,
    val same: Boolean = false,
)

data class PairUiState(
    val macs: List<String> = emptyList(),
    val knock: KnockUiState? = null,
    val linkInput: String = "",
    val deviceName: String = "Android",
    val isSubmitting: Boolean = false,
    val errorMessage: String? = null,
    val noticeMessage: String? = null,
)

data class SessionsUiState(
    val machineName: String = "",
    val sessions: List<SessionSummary> = emptyList(),
    val searchQuery: String = "",
    val isLoading: Boolean = false,
    val isRefreshing: Boolean = false,
    val errorBanner: String? = null,
)

data class ThreadUiState(
    val sessionId: String = "",
    val session: SessionSummary? = null,
    val messages: List<ThreadMessage> = emptyList(),
    val more: Boolean = false,
    val ask: AskPrompt? = null,
    val liveAgent: String = "",
    val liveText: String? = null,
    val isLoading: Boolean = false,
    val isLoadingOlder: Boolean = false,
    val isSending: Boolean = false,
    val isStopping: Boolean = false,
    val isAnsweringAsk: Boolean = false,
    val composerText: String = "",
    val isQueued: Boolean = false,
    val pendingClientId: String? = null,
    val pendingClientText: String? = null,
    val errorBanner: String? = null,
    val transientError: String? = null,
)

data class ChangesUiState(
    val sessionId: String = "",
    val files: List<ChangedFile> = emptyList(),
    val isLoading: Boolean = false,
    val errorBanner: String? = null,
    val selectedPath: String? = null,
    val diffText: String = "",
    val isLoadingDiff: Boolean = false,
    val diffError: String? = null,
)

data class ChorusUiState(
    val pairedConfig: PairedConfig? = null,
    val connectionStatus: ConnectionStatus = ConnectionStatus.CONNECTING,
    val connectionDetail: String? = null,
    val pair: PairUiState = PairUiState(),
    val sessions: SessionsUiState = SessionsUiState(),
    val thread: ThreadUiState = ThreadUiState(),
    val changes: ChangesUiState = ChangesUiState(),
) {
    val isPaired: Boolean get() = pairedConfig != null
}

class ChorusViewModel(
    private val pairingStore: PairingStore,
    private val apiClient: ChorusApiClient,
    private val sseClient: SseClient,
    defaultDeviceName: String,
    private val nearbyMacs: NearbyMacs? = null,
) : ViewModel() {

    private val _uiState = MutableStateFlow(
        ChorusUiState(
            pair = PairUiState(deviceName = defaultDeviceName.ifBlank { "Android" }),
        )
    )
    val uiState: StateFlow<ChorusUiState> = _uiState.asStateFlow()

    private var sseJob: Job? = null
    private var findJob: Job? = null
    private var knockJob: Job? = null
    private var allowed: PairedConfig? = null
    private var activeThreadSessionId: String? = null
    private var activeChangesSessionId: String? = null

    init {
        val existing = pairingStore.load()
        if (existing != null) {
            _uiState.update { state ->
                state.copy(
                    pairedConfig = existing,
                    sessions = state.sessions.copy(machineName = existing.machineName),
                )
            }
            startSse(existing)
            refreshSessions(isPullToRefresh = false)
        }
    }

    fun onIncomingPairLink(rawLink: String) {
        if (_uiState.value.isPaired) return
        _uiState.update { state ->
            state.copy(
                pair = state.pair.copy(
                    linkInput = rawLink.trim(),
                    errorMessage = null,
                )
            )
        }
    }

    fun onPairLinkChanged(value: String) {
        _uiState.update { state ->
            state.copy(
                pair = state.pair.copy(
                    linkInput = value,
                    errorMessage = null,
                )
            )
        }
    }

    fun onDeviceNameChanged(value: String) {
        _uiState.update { state ->
            state.copy(pair = state.pair.copy(deviceName = value))
        }
    }

    private fun keep(config: PairedConfig) {
        pairingStore.save(config)
        _uiState.update { state ->
            state.copy(
                pairedConfig = config,
                connectionStatus = ConnectionStatus.CONNECTING,
                connectionDetail = null,
                pair = state.pair.copy(
                    knock = null,
                    linkInput = "",
                    isSubmitting = false,
                    errorMessage = null,
                    noticeMessage = null,
                ),
            )
        }
        startSse(config)
        refreshSessions(isPullToRefresh = false)
    }

    fun findMacs() {
        val nearby = nearbyMacs ?: return
        if (findJob?.isActive == true) return
        findJob = viewModelScope.launch {
            nearby.names().collect { names -> _uiState.update { it.copy(pair = it.pair.copy(macs = names)) } }
        }
    }

    fun stopFindingMacs() {
        findJob?.cancel()
        findJob = null
    }

    fun knock(mac: String) {
        val nearby = nearbyMacs ?: return
        if (knockJob?.isActive == true) return
        allowed = null
        _uiState.update {
            it.copy(pair = it.pair.copy(knock = KnockUiState(mac), errorMessage = null, noticeMessage = null))
        }
        knockJob = viewModelScope.launch {
            try {
                val base = nearby.address(mac) ?: throw ChorusApiException.Unreachable()
                allowed = Knock(base).pair(_uiState.value.pair.deviceName.trim().ifBlank { "Android" }) { digits ->
                    _uiState.update { it.copy(pair = it.pair.copy(knock = it.pair.knock?.copy(digits = digits))) }
                }
                finishKnock()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                val why = (e as? ChorusApiException)?.message ?: "ติดต่อ Mac ไม่ได้"
                _uiState.update { it.copy(pair = it.pair.copy(knock = null, errorMessage = why)) }
            }
        }
    }

    fun digitsMatch() {
        _uiState.update { it.copy(pair = it.pair.copy(knock = it.pair.knock?.copy(same = true))) }
        finishKnock()
    }

    /** The Mac allowed it, and the person said the digits here are the same. */
    private fun finishKnock() {
        val config = allowed ?: return
        if (_uiState.value.pair.knock?.same != true) return
        allowed = null
        keep(config)
    }

    fun cancelKnock() {
        knockJob?.cancel()
        knockJob = null
        allowed = null
        _uiState.update { it.copy(pair = it.pair.copy(knock = null)) }
    }

    fun submitPairing(rawOverride: String? = null) {
        val currentPair = _uiState.value.pair
        val raw = (rawOverride ?: currentPair.linkInput).trim()
        if (rawOverride != null) {
            _uiState.update { it.copy(pair = it.pair.copy(linkInput = raw, errorMessage = null)) }
        }

        val parsed = when (val result = PairingLinkParser.parse(raw)) {
            is PairingLinkResult.Invalid -> {
                _uiState.update {
                    it.copy(pair = it.pair.copy(errorMessage = result.messageThai))
                }
                return
            }
            is PairingLinkResult.Valid -> result.params
        }

        val deviceName = currentPair.deviceName.trim().ifBlank { "Android" }

        viewModelScope.launch {
            _uiState.update {
                it.copy(
                    pair = it.pair.copy(
                        isSubmitting = true,
                        errorMessage = null,
                        noticeMessage = null,
                    )
                )
            }
            try {
                // Verify Mac reachability first so unreachable error is distinct from wrong/expired token.
                apiClient.getHealth(parsed.endpoint)
                val paired = apiClient.completePairing(
                    endpoint = parsed.endpoint,
                    pairingToken = parsed.token,
                    deviceName = deviceName,
                )
                val config = PairedConfig(
                    endpoint = parsed.endpoint,
                    authToken = paired.authToken,
                    deviceId = paired.deviceId,
                    deviceName = paired.deviceName.ifBlank { deviceName },
                    machineName = "",
                )
                keep(config)
            } catch (e: ChorusApiException) {
                val msg = when (e) {
                    is ChorusApiException.Unreachable -> "ติดต่อ Mac ไม่ได้ กรุณาตรวจสอบว่าเปิด Chorus และอยู่ในเครือข่ายเดียวกัน"
                    is ChorusApiException.ServerError -> e.message ?: "รหัสเชื่อมไม่ถูกต้องหรือหมดอายุ"
                    is ChorusApiException.Unauthorized -> e.message ?: "รหัสเชื่อมไม่ถูกต้องหรือหมดอายุ"
                    is ChorusApiException.Conflict -> e.message ?: "รหัสเชื่อมนี้ถูกใช้ไปแล้ว"
                }
                _uiState.update {
                    it.copy(pair = it.pair.copy(isSubmitting = false, errorMessage = msg))
                }
            } catch (_: Exception) {
                _uiState.update {
                    it.copy(
                        pair = it.pair.copy(
                            isSubmitting = false,
                            errorMessage = "เกิดข้อผิดพลาดในการเชื่อมต่อ กรุณาลองใหม่",
                        )
                    )
                }
            }
        }
    }

    fun onSearchQueryChanged(query: String) {
        _uiState.update { state ->
            state.copy(sessions = state.sessions.copy(searchQuery = query))
        }
    }

    fun refreshSessions(isPullToRefresh: Boolean = false) {
        val config = _uiState.value.pairedConfig ?: return
        viewModelScope.launch {
            _uiState.update { state ->
                state.copy(
                    sessions = state.sessions.copy(
                        isLoading = !isPullToRefresh && state.sessions.sessions.isEmpty(),
                        isRefreshing = isPullToRefresh,
                    )
                )
            }
            try {
                val response = apiClient.getSessions(config.endpoint, config.authToken)
                if (response.machine.isNotBlank() && response.machine != config.machineName) {
                    pairingStore.updateMachineName(response.machine)
                }
                _uiState.update { state ->
                    val updatedConfig = state.pairedConfig?.let { current ->
                        if (response.machine.isNotBlank()) current.copy(machineName = response.machine) else current
                    }
                    state.copy(
                        pairedConfig = updatedConfig,
                        sessions = state.sessions.copy(
                            machineName = response.machine.ifBlank { state.sessions.machineName },
                            sessions = response.sessions,
                            isLoading = false,
                            isRefreshing = false,
                            errorBanner = null,
                        ),
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (e: ChorusApiException) {
                _uiState.update { state ->
                    state.copy(
                        sessions = state.sessions.copy(
                            isLoading = false,
                            isRefreshing = false,
                            errorBanner = "ติดต่อ Mac ไม่ได้",
                        ),
                    )
                }
            }
        }
    }

    fun openThread(sessionId: String) {
        activeThreadSessionId = sessionId
        val cachedSession = _uiState.value.sessions.sessions.find { it.id == sessionId }
        val isSameSession = _uiState.value.thread.sessionId == sessionId

        _uiState.update { state ->
            state.copy(
                thread = if (isSameSession) {
                    state.thread.copy(
                        session = cachedSession ?: state.thread.session,
                        isLoading = state.thread.messages.isEmpty(),
                        errorBanner = null,
                        transientError = null,
                    )
                } else {
                    ThreadUiState(
                        sessionId = sessionId,
                        session = cachedSession,
                        isLoading = true,
                    )
                }
            )
        }
        fetchThread(sessionId = sessionId, before = null, silent = false)
    }

    fun closeThread() {
        activeThreadSessionId = null
    }

    fun retryThread() {
        val sessionId = activeThreadSessionId ?: _uiState.value.thread.sessionId
        if (sessionId.isNotBlank()) {
            fetchThread(sessionId = sessionId, before = null, silent = false)
        }
    }

    fun loadOlderMessages() {
        val thread = _uiState.value.thread
        if (thread.isLoadingOlder || !thread.more) return
        val oldestSeq = thread.messages.firstOrNull()?.seq ?: return
        val sessionId = thread.sessionId
        if (sessionId.isBlank()) return
        fetchThread(sessionId = sessionId, before = oldestSeq, silent = false)
    }

    private fun fetchThread(sessionId: String, before: Long?, silent: Boolean) {
        val config = _uiState.value.pairedConfig ?: return
        viewModelScope.launch {
            if (!silent) {
                _uiState.update { state ->
                    if (state.thread.sessionId != sessionId) state
                    else state.copy(
                        thread = state.thread.copy(
                            isLoading = before == null && state.thread.messages.isEmpty(),
                            isLoadingOlder = before != null,
                        )
                    )
                }
            }
            try {
                val response = apiClient.getThread(
                    endpoint = config.endpoint,
                    authToken = config.authToken,
                    sessionId = sessionId,
                    before = before,
                    limit = 60,
                )
                _uiState.update { state ->
                    if (state.thread.sessionId != sessionId) return@update state
                    val merged = if (before != null) {
                        ThreadOrganizer.mergeMessages(response.messages, state.thread.messages)
                    } else {
                        ThreadOrganizer.mergeMessages(state.thread.messages, response.messages)
                    }
                    val keepLive = response.session.isRunning && state.thread.liveText != null
                    val updatedMore = when {
                        before != null -> response.more
                        state.thread.messages.isEmpty() -> response.more
                        else -> state.thread.more
                    }
                    state.copy(
                        thread = state.thread.copy(
                            session = response.session,
                            messages = merged,
                            more = updatedMore,
                            ask = response.ask,
                            liveText = if (keepLive) state.thread.liveText else null,
                            liveAgent = if (keepLive) state.thread.liveAgent else "",
                            isLoading = false,
                            isLoadingOlder = false,
                            errorBanner = null,
                        )
                    )
                }
                upsertSessionInList(response.session)
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (_: ChorusApiException) {
                _uiState.update { state ->
                    if (state.thread.sessionId != sessionId) state
                    else state.copy(
                        thread = state.thread.copy(
                            isLoading = false,
                            isLoadingOlder = false,
                            errorBanner = "ติดต่อ Mac ไม่ได้",
                        )
                    )
                }
            }
        }
    }

    fun onComposerTextChanged(text: String) {
        _uiState.update { state ->
            val keepClientId = state.thread.pendingClientText == text
            state.copy(
                thread = state.thread.copy(
                    composerText = text,
                    pendingClientId = if (keepClientId) state.thread.pendingClientId else null,
                    pendingClientText = if (keepClientId) state.thread.pendingClientText else null,
                    transientError = null,
                )
            )
        }
    }

    fun sendCurrentMessage() {
        val config = _uiState.value.pairedConfig ?: return
        val thread = _uiState.value.thread
        val text = thread.composerText.trim()
        if (text.isEmpty() || thread.isSending || thread.sessionId.isBlank()) return

        // Reuse client_id if retrying the exact same message text for idempotency.
        val clientId = if (thread.pendingClientText == thread.composerText && thread.pendingClientId != null) {
            thread.pendingClientId
        } else {
            UUID.randomUUID().toString()
        }

        val sessionId = thread.sessionId
        viewModelScope.launch {
            _uiState.update { state ->
                state.copy(
                    thread = state.thread.copy(
                        isSending = true,
                        pendingClientId = clientId,
                        pendingClientText = state.thread.composerText,
                        transientError = null,
                    )
                )
            }
            try {
                val receipt = apiClient.sendMessage(
                    endpoint = config.endpoint,
                    authToken = config.authToken,
                    sessionId = sessionId,
                    text = text,
                    clientId = clientId,
                )
                _uiState.update { state ->
                    if (state.thread.sessionId != sessionId) state
                    else state.copy(
                        thread = state.thread.copy(
                            composerText = "",
                            isSending = false,
                            isQueued = receipt.queued,
                            pendingClientId = null,
                            pendingClientText = null,
                            errorBanner = null,
                        )
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (e: ChorusApiException) {
                _uiState.update { state ->
                    state.copy(
                        thread = state.thread.copy(
                            isSending = false,
                            transientError = e.message ?: "ส่งข้อความไม่สำเร็จ ลองกดส่งอีกครั้งได้",
                        )
                    )
                }
            }
        }
    }

    fun stopActiveSession() {
        val config = _uiState.value.pairedConfig ?: return
        val sessionId = _uiState.value.thread.sessionId
        if (sessionId.isBlank() || _uiState.value.thread.isStopping) return

        viewModelScope.launch {
            _uiState.update { state ->
                state.copy(thread = state.thread.copy(isStopping = true, transientError = null))
            }
            try {
                val stopped = apiClient.stopSession(config.endpoint, config.authToken, sessionId)
                _uiState.update { state ->
                    if (state.thread.sessionId != sessionId) state
                    else state.copy(
                        thread = state.thread.copy(
                            isStopping = false,
                            isQueued = false,
                            composerText = listOf(state.thread.composerText, stopped.text)
                                .filter { it.isNotBlank() }.joinToString("\n\n"),
                            liveText = null,
                            liveAgent = "",
                        )
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (e: ChorusApiException) {
                _uiState.update { state ->
                    state.copy(
                        thread = state.thread.copy(
                            isStopping = false,
                            transientError = e.message ?: "หยุดการทำงานไม่สำเร็จ",
                        )
                    )
                }
            }
        }
    }

    fun answerAsk(answer: String) {
        val config = _uiState.value.pairedConfig ?: return
        val ask = _uiState.value.thread.ask ?: return
        val trimmed = answer.trim()
        if (trimmed.isEmpty() || _uiState.value.thread.isAnsweringAsk) return

        viewModelScope.launch {
            _uiState.update { state ->
                state.copy(thread = state.thread.copy(isAnsweringAsk = true, transientError = null))
            }
            try {
                apiClient.answerAsk(
                    endpoint = config.endpoint,
                    authToken = config.authToken,
                    askId = ask.id,
                    answer = trimmed,
                )
                _uiState.update { state ->
                    state.copy(
                        thread = state.thread.copy(
                            ask = if (state.thread.ask?.id == ask.id) null else state.thread.ask,
                            isAnsweringAsk = false,
                        )
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (_: ChorusApiException.Conflict) {
                // 409 means it was already answered (e.g. on Mac): drop the card, no error shown.
                _uiState.update { state ->
                    state.copy(
                        thread = state.thread.copy(
                            ask = if (state.thread.ask?.id == ask.id) null else state.thread.ask,
                            isAnsweringAsk = false,
                            transientError = null,
                        )
                    )
                }
            } catch (e: ChorusApiException) {
                _uiState.update { state ->
                    state.copy(
                        thread = state.thread.copy(
                            isAnsweringAsk = false,
                            transientError = e.message ?: "ส่งคำตอบไม่สำเร็จ",
                        )
                    )
                }
            }
        }
    }

    fun openChanges(sessionId: String) {
        activeChangesSessionId = sessionId
        _uiState.update { state ->
            state.copy(
                changes = ChangesUiState(
                    sessionId = sessionId,
                    isLoading = true,
                )
            )
        }
        refreshChanges(sessionId)
    }

    fun closeChanges() {
        activeChangesSessionId = null
    }

    fun refreshChanges(sessionId: String = _uiState.value.changes.sessionId) {
        val config = _uiState.value.pairedConfig ?: return
        if (sessionId.isBlank()) return
        viewModelScope.launch {
            _uiState.update { state ->
                state.copy(changes = state.changes.copy(isLoading = true, errorBanner = null))
            }
            try {
                val response = apiClient.getChanges(config.endpoint, config.authToken, sessionId)
                _uiState.update { state ->
                    if (state.changes.sessionId != sessionId) state
                    else state.copy(
                        changes = state.changes.copy(
                            files = response.files,
                            isLoading = false,
                            errorBanner = null,
                        )
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (_: ChorusApiException) {
                _uiState.update { state ->
                    if (state.changes.sessionId != sessionId) state
                    else state.copy(
                        changes = state.changes.copy(
                            isLoading = false,
                            errorBanner = "ติดต่อ Mac ไม่ได้",
                        )
                    )
                }
            }
        }
    }

    fun openFileDiff(sessionId: String, path: String) {
        val config = _uiState.value.pairedConfig ?: return
        _uiState.update { state ->
            state.copy(
                changes = state.changes.copy(
                    sessionId = sessionId,
                    selectedPath = path,
                    diffText = "",
                    isLoadingDiff = true,
                    diffError = null,
                )
            )
        }
        viewModelScope.launch {
            try {
                val response = apiClient.getFileDiff(config.endpoint, config.authToken, sessionId, path)
                _uiState.update { state ->
                    state.copy(
                        changes = state.changes.copy(
                            selectedPath = response.path.ifBlank { path },
                            diffText = response.diff,
                            isLoadingDiff = false,
                            diffError = null,
                        )
                    )
                }
            } catch (e: ChorusApiException.Unauthorized) {
                handleUnauthorized()
            } catch (e: ChorusApiException) {
                _uiState.update { state ->
                    state.copy(
                        changes = state.changes.copy(
                            isLoadingDiff = false,
                            diffError = e.message ?: "โหลด diff ไม่สำเร็จ",
                        )
                    )
                }
            }
        }
    }

    fun reconnectNow() {
        val config = _uiState.value.pairedConfig ?: return
        startSse(config)
        refreshSessions(isPullToRefresh = false)
        activeThreadSessionId?.let { fetchThread(it, before = null, silent = true) }
        activeChangesSessionId?.let { refreshChanges(it) }
    }

    fun unpair() {
        sseJob?.cancel()
        sseJob = null
        activeThreadSessionId = null
        activeChangesSessionId = null
        pairingStore.clear()
        val currentDeviceName = _uiState.value.pair.deviceName
        _uiState.value = ChorusUiState(
            pair = PairUiState(deviceName = currentDeviceName),
        )
    }

    private fun handleUnauthorized() {
        sseJob?.cancel()
        sseJob = null
        activeThreadSessionId = null
        activeChangesSessionId = null
        pairingStore.clear()
        val currentDeviceName = _uiState.value.pair.deviceName
        _uiState.value = ChorusUiState(
            pair = PairUiState(
                deviceName = currentDeviceName,
                noticeMessage = "การเชื่อมต่อกับ Mac ถูกยกเลิกแล้ว กรุณาเชื่อมใหม่อีกครั้ง",
            ),
        )
    }

    private fun startSse(config: PairedConfig) {
        sseJob?.cancel()
        sseJob = viewModelScope.launch {
            _uiState.update {
                it.copy(
                    connectionStatus = ConnectionStatus.CONNECTING,
                    connectionDetail = null,
                )
            }
            sseClient.observeEvents(config.endpoint, config.authToken).collect { signal ->
                when (signal) {
                    is SseStreamSignal.Connected -> {
                        _uiState.update { state ->
                            state.copy(
                                connectionStatus = ConnectionStatus.CONNECTED,
                                connectionDetail = null,
                                sessions = state.sessions.copy(errorBanner = null),
                                thread = state.thread.copy(errorBanner = null),
                            )
                        }
                        if (signal.isReconnect) {
                            // Stream does not replay: refetch whatever is currently on screen.
                            refreshSessions(isPullToRefresh = false)
                            activeThreadSessionId?.let { fetchThread(it, before = null, silent = true) }
                            activeChangesSessionId?.let { refreshChanges(it) }
                        }
                    }
                    is SseStreamSignal.Event -> applySseEvent(signal.event)
                    is SseStreamSignal.Disconnected -> {
                        _uiState.update { state ->
                            state.copy(
                                connectionStatus = if (state.connectionStatus == ConnectionStatus.CONNECTED) {
                                    ConnectionStatus.RECONNECTING
                                } else {
                                    ConnectionStatus.OFFLINE
                                },
                                connectionDetail = signal.message,
                                sessions = state.sessions.copy(errorBanner = "ติดต่อ Mac ไม่ได้"),
                                thread = if (state.thread.sessionId.isNotBlank()) {
                                    state.thread.copy(errorBanner = "ติดต่อ Mac ไม่ได้")
                                } else {
                                    state.thread
                                },
                            )
                        }
                    }
                    SseStreamSignal.Unauthorized -> handleUnauthorized()
                }
            }
        }
    }

    private fun applySseEvent(event: SseEvent) {
        when (event) {
            is SseEvent.SessionUpdated -> {
                upsertSessionInList(event.session)
                _uiState.update { state ->
                    if (state.thread.sessionId != event.session.id) return@update state
                    val shouldClearLive = !event.session.isRunning
                    state.copy(
                        thread = state.thread.copy(
                            session = event.session,
                            liveText = if (shouldClearLive) null else state.thread.liveText,
                            liveAgent = if (shouldClearLive) "" else state.thread.liveAgent,
                        )
                    )
                }
            }
            is SseEvent.MessageAdded -> {
                _uiState.update { state ->
                    if (state.thread.sessionId != event.sessionId) return@update state
                    val merged = ThreadOrganizer.mergeMessages(
                        state.thread.messages,
                        listOf(event.message),
                    )
                    val clearLive = event.message.kind == "agent" || event.message.kind == "note"
                    state.copy(
                        thread = state.thread.copy(
                            messages = merged,
                            isQueued = state.thread.isQueued && event.message.kind != "user",
                            liveText = if (clearLive) null else state.thread.liveText,
                            liveAgent = if (clearLive) "" else state.thread.liveAgent,
                        )
                    )
                }
            }
            is SseEvent.LiveReply -> {
                _uiState.update { state ->
                    if (state.thread.sessionId != event.sessionId) return@update state
                    state.copy(
                        thread = state.thread.copy(
                            liveAgent = event.agent.ifBlank { state.thread.session?.agent.orEmpty() },
                            liveText = event.text,
                        )
                    )
                }
            }
            is SseEvent.AskUpdated -> {
                _uiState.update { state ->
                    if (state.thread.sessionId != event.sessionId) return@update state
                    state.copy(
                        thread = state.thread.copy(ask = event.ask)
                    )
                }
            }
        }
    }

    private fun upsertSessionInList(session: SessionSummary) {
        _uiState.update { state ->
            val current = state.sessions.sessions.toMutableList()
            val index = current.indexOfFirst { it.id == session.id }
            if (index >= 0) {
                current[index] = session
            } else {
                current.add(0, session)
            }
            state.copy(sessions = state.sessions.copy(sessions = current))
        }
    }

    class Factory(
        private val pairingStore: PairingStore,
        private val apiClient: ChorusApiClient,
        private val sseClient: SseClient,
        private val defaultDeviceName: String,
        private val nearbyMacs: NearbyMacs,
    ) : ViewModelProvider.Factory {
        @Suppress("UNCHECKED_CAST")
        override fun <T : ViewModel> create(modelClass: Class<T>): T {
            return ChorusViewModel(
                pairingStore = pairingStore,
                apiClient = apiClient,
                sseClient = sseClient,
                defaultDeviceName = defaultDeviceName,
                nearbyMacs = nearbyMacs,
            ) as T
        }
    }
}
