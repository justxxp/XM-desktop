package com.lxmusic.mobile.nativeui

import android.app.Application
import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.FileProvider
import java.io.File
import com.lxmusic.mobile.BuildConfig
import com.lxmusic.mobile.update.AndroidUpdateChecker
import com.lxmusic.mobile.update.AndroidUpdateResult
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.media3.common.util.UnstableApi
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import com.lxmusic.mobile.core.CoreManager
import com.lxmusic.mobile.core.MobileLoginOwner
import com.lxmusic.mobile.core.MobileLoginPolicy
import com.lxmusic.mobile.R
import com.lxmusic.mobile.AndroidDiagnosticUploader
import com.lxmusic.mobile.DIAGNOSTIC_DESCRIPTION_MAX_BYTES
import com.lxmusic.mobile.DiagnosticUploadHttpError
import com.lxmusic.mobile.androidSupportDetails
import com.lxmusic.mobile.androidSupportText

internal data class NativeRoute(val kind: String = "home", val id: String = "", val query: String = "", val searchKind: String = "song", val playlist: String = "", val tab: String = "top", val providerId: String = "lx", val profileId: String = "default", val pluginId: String = "")
private val NativeRoute.usesQqHome: Boolean
    get() = false // LXAM：不使用 QQ 专属首页
private data class NativeRootState(val route: NativeRoute, val backStack: List<NativeRoute>)
internal data class PageState(val page: CatalogPage = CatalogPage(titleFor("home")), val loading: Boolean = false, val error: NativeText? = null, val loadingMore: Boolean = false, val moreError: NativeText? = null, val loaded: Boolean = false, val awaitingAccount: Boolean = false)

private val AccountUi.restoreNeedsRetry: Boolean
    get() = state == "secure-store-unavailable" || (state == "network-error" && attempt.isBlank())

@UnstableApi
/** 当前播放歌曲的来源信息（平台 / 脚本 / 音质 / 异常） */
internal data class SourceStatus(
    val platform: String = "",
    val script: String = "",
    val quality: String = "",
    val error: String? = null,
    val busy: Boolean = false,
)

internal class NativeViewModel(application: Application, val core: NativeCoreApi,
    private val checkUpdate: () -> AndroidUpdateResult = {
        AndroidUpdateChecker(BuildConfig.VERSION_NAME.substringBefore("-native-")).check()
    },
    private val uploadDiagnostics: suspend (File, String, (Int) -> Unit) -> String = AndroidDiagnosticUploader()::submit,
) : AndroidViewModel(application), CoreManager.Callback {
    constructor(application: Application) : this(application, NativeCore(application))
    val plugins = NativePlugins(application, core, viewModelScope)
    private val _route = MutableStateFlow(NativeRoute())
    val route = _route.asStateFlow()
    private val _selectedRoot = MutableStateFlow("home")
    val rootDestination = _selectedRoot.asStateFlow()
    private val rootStates = mutableMapOf<String, NativeRootState>()
    private val _page = MutableStateFlow(PageState())
    val page = _page.asStateFlow()
    private val _player = MutableStateFlow(PlayerState())
    val player = _player.asStateFlow()
    private val _lyrics = MutableStateFlow(Lyrics())
    val lyrics = _lyrics.asStateFlow()
    private val _account = MutableStateFlow(AccountUi())
    val account = _account.asStateFlow()
    private val _message = MutableStateFlow<NativeText?>(null)
    val message = _message.asStateFlow()
    private val _quality = MutableStateFlow("automatic")
    private var preferredQualityRevision = 0L
    val quality = _quality.asStateFlow()
    private val _qualityBusy = MutableStateFlow(false)
    val qualityBusy = _qualityBusy.asStateFlow()
    private val _preparingCard = MutableStateFlow<String?>(null)
    val preparingCard = _preparingCard.asStateFlow()
    private val _failedCard = MutableStateFlow<Pair<String, NativeText>?>(null)
    val failedCard = _failedCard.asStateFlow()
    private var preparingCardJob: Job? = null
    private var preparationSerial = 0L
    private val _preparingPage = MutableStateFlow(false)
    val preparingPage = _preparingPage.asStateFlow()
    private val _failedPagePlayback = MutableStateFlow<Pair<Boolean, NativeText>?>(null)
    val failedPagePlayback = _failedPagePlayback.asStateFlow()
    private val _queueBusy = MutableStateFlow(false)
    val queueBusy = _queueBusy.asStateFlow()
    private var continuationNotificationRevision = 0L
    private val _statistics = MutableStateFlow(NativeStatisticsState())
    val statistics = _statistics.asStateFlow()
    private val _diagnostics = MutableStateFlow(NativeDiagnosticsState())
    val diagnostics = _diagnostics.asStateFlow()
    private val _diagnosticUpload = MutableStateFlow(NativeDiagnosticUploadState())
    val diagnosticUpload = _diagnosticUpload.asStateFlow()
    private var diagnosticUploadAttempt: DiagnosticUploadAttempt? = null
    private val _updateState = MutableStateFlow(NativeUpdateState())
    val updateState = _updateState.asStateFlow()
    private val _issueState = MutableStateFlow(NativeIssueState())
    val issueState = _issueState.asStateFlow()
    private var statisticsJob: Job? = null
    private var statisticsRefreshJob: Job? = null
    private var lastStatisticsRevision = 0L
    private val _cache = MutableStateFlow<NativeCacheStats?>(null)
    val cache = _cache.asStateFlow()
    private val _cacheBusy = MutableStateFlow(false)
    val cacheBusy = _cacheBusy.asStateFlow()
    private val _cacheError = MutableStateFlow(false)
    val cacheError = _cacheError.asStateFlow()
    private val preferenceStore = NativePreferenceStore(application.getSharedPreferences("native-ui", 0))
    val preferences = preferenceStore.state
    private val backStack = mutableListOf<NativeRoute>()
    private var pageJob: Job? = null
    private var homeAccountJob: Job? = null
    private var pageNumber = 1
    private val pageCache = linkedMapOf<NativeRoute, Pair<CatalogPage, Int>>()
    private val catalog = NativeCatalogRepository { method, params -> core.objectResult(method, params) }
    private val _discoverTab = MutableStateFlow("featured")
    val discoverTab = _discoverTab.asStateFlow()
    private val _favorites = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    val favorites = _favorites.asStateFlow()
    private val _pendingFavorites = MutableStateFlow<Set<String>>(emptySet())
    val pendingFavorites = _pendingFavorites.asStateFlow()
    private val _playlistSummaries = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val playlistSummaries = _playlistSummaries.asStateFlow()
    private val _pendingPlaylists = MutableStateFlow<Set<String>>(emptySet())
    val pendingPlaylists = _pendingPlaylists.asStateFlow()
    private val _playlistErrors = MutableStateFlow<Map<String, NativeText>>(emptyMap())
    val playlistErrors = _playlistErrors.asStateFlow()
    private val _picker = MutableStateFlow<PlaylistPickerState?>(null)
    val picker = _picker.asStateFlow()
    private var pickerJob: Job? = null
    private val _accountBusy = MutableStateFlow(false)
    val accountBusy = _accountBusy.asStateFlow()
    private val snapshots = Channel<String>(Channel.CONFLATED)
    private var observing = false
    private var foregroundSync: Job? = null
    private var oauthAttempt: String? = null
    private var oauthScope: Pair<String, String>? = null
    private val _loginMethods = MutableStateFlow<List<JSONObject>>(emptyList())
    val loginMethods = _loginMethods.asStateFlow()
    private var accountJob: Job? = null
    private var revalidationJob: Job? = null
    private var favoriteAuthorityJob: Job? = null
    private var favoriteAuthorityRevision: Long? = null
    private var favoriteMutationSerial = 0L
    private val favoriteMutationVersions = mutableMapOf<String, Long>()
    private var lastAccountRefreshAt = -60_000L
    private var lastQueueJson = ""
    private var lastQueue = emptyList<Track>()
    private var accountScope = "lx" to "default"

    private fun provider(id: String = route.value.providerId, profileId: String = if (id == route.value.providerId) route.value.profileId else "default") =
        JSONObject().put("providerId", id).put("profileId", profileId)
    private fun scopedRoute(kind: String, id: String = "") = NativeRoute(kind, id, providerId = route.value.providerId, profileId = route.value.profileId)
    private fun rootKey(kind: String) = if (route.value.providerId == "qqmusic" && route.value.profileId == "default") kind else "${route.value.providerId}:${route.value.profileId}:$kind"
    fun selectProvider(id: String) { navigate(NativeRoute("home", providerId = id), root = true) }
    fun openLibrary(kind: String) = navigate(scopedRoute(kind))
    fun openTrack(track: Track) = navigate(NativeRoute("song", track.id, providerId = track.providerId, profileId = track.profileId))
    fun openPlayer() = navigate(NativeRoute("player", providerId = player.value.current?.providerId ?: route.value.providerId, profileId = player.value.current?.profileId ?: route.value.profileId))
    fun openQueue() = navigate(NativeRoute("queue", providerId = player.value.current?.providerId ?: route.value.providerId, profileId = player.value.current?.profileId ?: route.value.profileId))

    init {
        viewModelScope.launch { com.lxmusic.mobile.mediasource.LxSourceEngine.autoLoad(getApplication()) }
        viewModelScope.launch {
            route.map { it.providerId to it.profileId }.distinctUntilChanged().drop(1).collectLatest { (providerId, profileId) ->
                _account.value = AccountUi(providerId = providerId, profileId = profileId)
                _favorites.value = emptyMap(); _playlistSummaries.value = emptyMap(); closePicker()
                runCatching { refreshAccount() }
            }
        }
        viewModelScope.launch(Dispatchers.Default) {
            for (json in snapshots) runCatching { acceptPlayer(JSONObject(json)) }
        }
        viewModelScope.launch {
            player.map { it.current?.let { track -> Triple(track.providerId, track.profileId, track.id) } }.distinctUntilChanged().collectLatest { key ->
                _lyrics.value = Lyrics()
                plugins.present(null)
                try {
                    if (key != null) {
                    val document = core.invoke("provider_lyrics", provider(key.first, key.second).put("id", key.third)) as? JSONObject
                    if (document != null) {
                        _lyrics.value = withContext(Dispatchers.Default) { NativeModels.lyrics(document) }
                        plugins.present(document)
                    }
                    }
                } catch (error: CancellationException) { throw error }
                catch (_: Exception) { /* Lyrics are optional; keep playback usable on a lyrics failure. */ }
            }
        }
        load()
    }

    fun observe() {
        if (observing) return
        observing = true
        CoreManager.addCallback(this)
        plugins.refresh()
        // Events can be missed or their pending refresh cancelled while stopped.
        if (route.value.kind == "statistics") loadStatistics(quiet = true)
        foregroundSync = viewModelScope.launch {
            launch { syncInBackground("player_snapshot") { snapshots.trySend(core.objectResult("player_snapshot").toString()) } }
            launch {
                syncInBackground("provider_account_snapshot") {
                    val before = account.value
                    refreshAccount()
                    refreshHomeForAccountChange(before)
                }
                startAccountRevalidation()
                if (route.value.kind in setOf("favorites", "recent", "account-playlists", "account-playlist")) load(refresh = true)
            }
            launch { syncInBackground("continuation_snapshot") { acceptContinuation(core.objectResult("continuation_snapshot")) } }
        }
    }

    fun stopObserving() {
        observing = false
        CoreManager.removeCallback(this)
        foregroundSync?.cancel()
        accountJob?.cancel()
        revalidationJob?.cancel()
        statisticsRefreshJob?.cancel()
    }

    override fun onCleared() {
        stopObserving()
        discardDiagnosticUpload()
        plugins.close()
        snapshots.close()
        super.onCleared()
    }

    override fun onCoreResponse(id: Long, json: String) = Unit
    override fun onCoreEvent(sequence: Long, channel: String, json: String) {
        when (channel) {
            "plugin://changed", "plugin://update-progress" -> plugins.refresh()
            "player://snapshot" -> snapshots.trySend(json)
            "api://event" -> viewModelScope.launch {
                runCatching { JSONObject(json) }.getOrNull()?.let { event ->
                    when (event.text("type")) {
                        "continuation.changed" -> event.optJSONObject("data")?.let(::acceptContinuation)
                        "statistics.changed" -> onStatisticsChanged(event.optJSONObject("data")?.optLong("revision") ?: 0L)
                    }
                }
            }
            "account://changed" -> viewModelScope.launch {
                accountJob?.cancel()
                accountJob = launch {
                    syncInBackground("provider_account_snapshot") {
                        val before = account.value
                        refreshAccount()
                        if (before.revision != account.value.revision || before.state != account.value.state) {
                            pageCache.clear()
                            if (route.value.kind in setOf("favorites", "recent", "account-playlists", "account-playlist")) load(refresh = true)
                        }
                        refreshHomeForAccountChange(before)
                        if (observing && !before.restoreNeedsRetry && account.value.restoreNeedsRetry) {
                            lastAccountRefreshAt = android.os.SystemClock.elapsedRealtime()
                            startAccountRevalidation()
                        }
                    }
                }
            }
        }
    }

    private fun onStatisticsChanged(revision: Long) {
        if (revision <= lastStatisticsRevision) return
        lastStatisticsRevision = revision
        if (_route.value.kind != "statistics" || _statistics.value.clearing) return
        statisticsRefreshJob?.cancel()
        statisticsRefreshJob = viewModelScope.launch {
            // Repeated playback checkpoints should not trigger a Core query per event.
            delay(250)
            if (_route.value.kind == "statistics" && !_statistics.value.clearing) loadStatistics(quiet = true)
        }
    }

    private fun acceptPlayer(value: JSONObject) {
        val revision = value.optLong("snapshotRevision", -1)
        val previous = _player.value
        if (revision >= 0 && previous.revision > revision) return
        if (revision == previous.revision && value.optLong("sampledAtMs") > 0 && value.optLong("sampledAtMs") < previous.sampledAt) return
        val rawQueue = value.optJSONArray("queue")?.toString().orEmpty()
        if (rawQueue != lastQueueJson) {
            lastQueue = NativeModels.tracks(value.optJSONArray("queue"))
            lastQueueJson = rawQueue
        }
        _player.value = NativePlayback.decode(value, lastQueue)
        // 记录真实播放，供「最近播放」使用
        _player.value.current?.let { recordPlay(it) }
    }

    private fun acceptContinuation(value: JSONObject) {
        val revision = value.optLong("notificationRevision")
        if (revision <= continuationNotificationRevision) return
        continuationNotificationRevision = revision
        if (value.text("terminalReason") == "provider-error") notify(R.string.native_continuation_stopped)
    }

    fun navigate(next: NativeRoute, root: Boolean = false) {
        if (next == _route.value && !root) return
        cancelPlaybackPreparation()
        val nextRoot = selectedRoot(next.kind).takeIf { it in nativeRootDestinations }
        if (nextRoot != null && nextRoot != _selectedRoot.value) {
            rootStates[rootKey(_selectedRoot.value)] = NativeRootState(_route.value, backStack.toList())
        }
        if (nextRoot != null) _selectedRoot.value = nextRoot
        if (root) backStack.clear() else backStack += _route.value
        _route.value = next
        if (next.kind != "statistics") statisticsRefreshJob?.cancel()
        pageNumber = 1
        load()
    }

    fun selectRoot(kind: String) {
        if (kind !in nativeRootDestinations) return
        if (kind == _selectedRoot.value) {
            if (_route.value.kind != kind) navigate(backStack.firstOrNull { it.kind == kind } ?: scopedRoute(kind), root = true)
            return
        }
        cancelPlaybackPreparation()
        rootStates[rootKey(_selectedRoot.value)] = NativeRootState(_route.value, backStack.toList())
        val saved = rootStates[rootKey(kind)]
        _selectedRoot.value = kind
        backStack.clear()
        if (saved != null) backStack += saved.backStack
        _route.value = saved?.route ?: scopedRoute(kind)
        if (_route.value.kind != "statistics") statisticsRefreshJob?.cancel()
        pageNumber = 1
        load()
    }

    fun back(): Boolean {
        val parentKind = when (_route.value.kind) {
            "plugins" -> "settings"
            "plugin-store" -> "plugins"
            "plugin-page" -> "library"
            else -> null
        }
        val previous = if (parentKind == null) {
            backStack.removeLastOrNull() ?: return false
        } else {
            val parentIndex = backStack.indexOfLast { it.kind == parentKind }
            if (parentIndex >= 0) {
                backStack[parentIndex].also { backStack.subList(parentIndex, backStack.size).clear() }
            } else {
                if (parentKind == "library") backStack.clear()
                else backStack.removeAll { it.kind in setOf("plugins", "plugin-store", "plugin-page") }
                scopedRoute(parentKind)
            }
        }
        cancelPlaybackPreparation()
        _route.value = previous
        selectedRoot(previous.kind).takeIf { it in nativeRootDestinations }?.let { _selectedRoot.value = it }
        pageNumber = 1
        load()
        return true
    }

    fun open(item: CatalogItem) = navigate(NativeRoute(item.kind, item.id,
        playlist = if (item.kind == "account-playlist" ||
            (item.kind == "playlist" && item.json.optJSONArray("tracks").objects().isNotEmpty())) item.json.toString() else "",
        providerId = item.providerId.ifBlank { route.value.providerId }, profileId = item.profileId))

    fun search(query: String, kind: String = _route.value.searchKind) {
        val next = NativeRoute("search", query = query.trim(), searchKind = kind, providerId = route.value.providerId, profileId = route.value.profileId)
        if (next != _route.value) navigate(next, root = true)
    }

    fun artistTab(tab: String) {
        if (_route.value.kind != "artist" || tab !in setOf("top", "song", "album") || tab == _route.value.tab) return
        cancelPlaybackPreparation()
        _route.value = _route.value.copy(tab = tab)
        load()
    }

    fun selectDiscoverTab(tab: String) { _discoverTab.value = tab }

    private fun refreshHomeForAccountChange(before: AccountUi) {
        if (route.value.kind != "home" && !route.value.usesQqHome) return
        if (homeAccountJob?.isActive == true &&
            (before.revision == 0L || before.state == "restoring-session" || before.restoreNeedsRetry)) return
        val after = account.value
        if (_page.value.awaitingAccount && after.revision != 0L && after.state != "restoring-session") {
            pageCache.remove(route.value)
            load()
            return
        }
        val resolvedRestoreFailure = before.restoreNeedsRetry && !after.restoreNeedsRetry && after.state != "restoring-session"
        if (resolvedRestoreFailure || before.authenticated != after.authenticated || (after.authenticated && (before.revision != after.revision || before.identity != after.identity))) {
            pageCache.remove(route.value)
            load(keepContent = !before.authenticated)
        }
    }

    fun load(refresh: Boolean = false, more: Boolean = false, keepContent: Boolean = false) {
        if (more && (_page.value.loading || _page.value.loadingMore || !_page.value.page.hasMore)) return
        if (refresh && _preparingPage.value) cancelPlaybackPreparation()
        pageJob?.cancel()
        val target = _route.value
        if (target.kind in nativeUtilityDestinations || target.kind in setOf("library", "player", "queue")) return
        if (target.usesQqHome && accountScope != (target.providerId to target.profileId)) pageCache.remove(target)
        if (!refresh && !more) pageCache[target]?.let { cached ->
            pageNumber = cached.second
            _page.value = PageState(page = cached.first, loaded = true)
            return
        }
        val old = _page.value
        val oldPage = old.page
        if (!more) pageNumber = 1
        _page.value = when {
            more -> old.copy(loadingMore = true, moreError = null)
            (refresh || keepContent) && old.loaded -> old.copy(loading = true, error = null, loadingMore = false, moreError = null)
            else -> PageState(CatalogPage(titleFor(target.kind)), loading = true)
        }
        pageJob = viewModelScope.launch {
            val currentJob = currentCoroutineContext()[Job]
            var showingCachedHome = false
            try {
                val accountPage = target.kind in setOf("favorites", "recent", "account-playlists", "account-playlist")
                val localPage = localPage(target.kind)
                if (accountPage && !localPage) {
                    val beforeRevision = account.value.revision
                    refreshAccount()
                    if (more && beforeRevision != account.value.revision) { load(refresh = true); return@launch }
                    if (!account.value.authenticated) {
                        _page.value = PageState(CatalogPage(titleFor(target.kind)), loaded = true)
                        return@launch
                    }
                    if (!account.value.canRead(target.kind)) throw CoreFailure("unsupported-operation", "")
                }
                val revision = account.value.revision
                val favoriteVersion = favoriteMutationSerial
                val number = if (more) pageNumber + 1 else 1
                var homeCache = if (target.usesQqHome && !more) {
                    syncInBackground("provider_home_cached") { catalog.cachedHome(target) }
                } else null
                currentCoroutineContext().ensureActive()
                if (_route.value != target) return@launch
                val preview = homeCache?.awaitingAccount == true
                if (preview || homeCache?.refreshRequired == true) homeAccountJob = currentJob
                if (preview) {
                    val snapshot = homeCache?.snapshot?.page?.takeIf { it.sections.isNotEmpty() }
                    _page.value = PageState(snapshot ?: CatalogPage(titleFor(target.kind)), loading = refresh || snapshot == null,
                        loaded = snapshot != null, awaitingAccount = true)
                    homeCache = catalog.cachedHome(target, waitForAccount = true)
                    currentCoroutineContext().ensureActive()
                    if (_route.value != target) return@launch
                    // Replace the unverified preview with the cache of the final account, if any.
                    val ready = homeCache.snapshot?.page?.takeIf { it.sections.isNotEmpty() }
                    _page.value = PageState(ready ?: CatalogPage(titleFor(target.kind)), loading = refresh || ready == null, loaded = ready != null)
                    showingCachedHome = ready != null
                }
                if (refresh && target.usesQqHome) {
                    refreshAccount()
                    if (account.value.restoreNeedsRetry) {
                        lastAccountRefreshAt = android.os.SystemClock.elapsedRealtime()
                        val refreshError = try {
                            core.invoke("provider_account_refresh", provider(target.providerId, target.profileId))
                            null
                        } catch (error: CoreFailure) {
                            error
                        }
                        refreshAccount()
                        if (refreshError != null && account.value.restoreNeedsRetry) throw refreshError
                        val ready = catalog.cachedHome(target, waitForAccount = true).snapshot?.page
                        _page.value = PageState(ready ?: CatalogPage(titleFor(target.kind)), loading = true, loaded = ready != null)
                    }
                }
                val cachedHome = homeCache?.snapshot
                val refreshRequired = homeCache?.refreshRequired == true
                if (!refresh && (cachedHome?.stale == true || refreshRequired) && cachedHome?.page?.sections?.isNotEmpty() == true) {
                    _page.value = PageState(cachedHome.page, loaded = true)
                    showingCachedHome = true
                }
                val result = cachedHome?.takeUnless { refresh || it.stale || refreshRequired }?.page ?: try {
                    catalog.load(target, refresh, number, if (more) oldPage.cursor else null)
                } catch (error: CoreFailure) {
                    if (target.kind != "home" || refresh || more || !error.retryable) throw error
                    logBackgroundFailure("provider_home", error)
                    delay(400)
                    catalog.load(target, refresh = false, number = 1, cursor = null)
                }
                currentCoroutineContext().ensureActive()
                if (_route.value != target) return@launch
                if (accountPage && !localPage(target.kind) && revision != account.value.revision) {
                    load(refresh = true)
                    return@launch
                }
                val accountEnvelope = if (target.kind == "account-playlist") result.raw.optJSONObject("tracks") else result.raw
                if (accountPage && !localPage(target.kind) && accountEnvelope != null && accountEnvelope.has("authRevision") && accountEnvelope.optLong("authRevision") != revision) {
                    throw CoreFailure("authentication-expired", "")
                }
                // Stale account cursors cannot be safely continued.
                val safe = if (result.stale) result.copy(hasMore = false, cursor = null) else result
                val merged = if (more) NativeModels.merge(oldPage, safe) else safe
                _page.value = PageState(merged, loaded = true)
                pageNumber = number
                pageCache[target] = merged to number
                if (pageCache.size > 12) pageCache.remove(pageCache.keys.first())
                if (target.kind == "favorites") {
                    val seen = merged.tracks.map { it.key }.toSet()
                    fun preserveFavorite(key: String) = key in _pendingFavorites.value || (favoriteMutationVersions[key] ?: 0) > favoriteVersion
                    _favorites.value = (if (merged.hasMore) _favorites.value else _favorites.value.mapValues { (key, value) -> if (preserveFavorite(key)) value else key in seen }) +
                        result.tracks.filter { !preserveFavorite(it.key) }.associate { it.key to true }
                }
                if (target.kind == "account-playlists") projectPlaylists(result.sections.flatMap { it.cards })
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                currentCoroutineContext().ensureActive()
                if (target.kind == "home") logBackgroundFailure("provider_home", error)
                if (_route.value == target) _page.value = when {
                    more -> _page.value.copy(loadingMore = false, moreError = errorText(error, R.string.native_load_failed))
                    _page.value.awaitingAccount && _page.value.loaded && (error as? CoreFailure)?.code == "timeout" ->
                        _page.value.copy(loading = false)
                    _page.value.awaitingAccount -> PageState(CatalogPage(titleFor(target.kind)), error = errorText(error, R.string.native_load_failed))
                    !refresh && (target.kind == "home" || target.usesQqHome) && (keepContent || showingCachedHome) && _page.value.loaded -> _page.value.copy(loading = false)
                    else -> _page.value.copy(loading = false, error = errorText(error, R.string.native_load_failed))
                }
            } finally {
                if (homeAccountJob === currentJob) homeAccountJob = null
            }
        }
    }

    fun command(method: String, params: JSONObject = JSONObject()): Job {
        if (com.lxmusic.mobile.media.PlaybackService.isPlaybackStartMethod(method) || method in setOf("player_pause", "player_stop")) cancelPlaybackPreparation()
        return action { executeCommand(method, params) }
    }

    private suspend fun executeCommand(method: String, params: JSONObject) {
        val result = core.invoke(method, params)
        if (result is JSONObject && result.has("queue")) snapshots.trySend(result.toString())
        if (method == "continuation_start") {
            if (result is JSONObject) acceptContinuation(result)
            snapshots.trySend(core.objectResult("player_snapshot").toString())
        }
    }

    private val _sourceStatus = MutableStateFlow(SourceStatus())
    val sourceStatus: StateFlow<SourceStatus> = _sourceStatus

    init {
        // 标签写入走 Rust lofty（底层命令 media_write_tags）
        com.lxmusic.mobile.mediasource.DownloadCenter.tagWriter = { path, title, artist, album, cover, mime, lyric ->
            runCatching { com.lxmusic.mobile.mediasource.LxSourceBridge.writeTags(core, path, title, artist, album, cover, mime, lyric) }
        }
        // 实际生效的来源（跨源同曲/换脚本后也会更新）
        viewModelScope.launch {
            com.lxmusic.mobile.mediasource.LxSourceBridge.resolution.collect { resolution ->
                if (resolution.trackId.isBlank()) return@collect
                _sourceStatus.value = _sourceStatus.value.copy(
                    platform = resolution.platform,
                    script = resolution.script,
                    quality = resolution.quality,
                )
            }
        }
    }

    /** 下载任务列表 */
    val downloads: StateFlow<List<com.lxmusic.mobile.mediasource.DownloadCenter.Task>> =
        com.lxmusic.mobile.mediasource.DownloadCenter.tasks

    /** 批量下载（歌单整单）：直接入队，由下载中心按目标音质逐首取链 */
    fun download(tracks: List<Track>) {
        com.lxmusic.mobile.mediasource.DownloadCenter.attach(getApplication())
        val status = sourceStatus.value
        tracks.forEach { track ->
            val platform = status.platform.ifBlank { track.id.substringBefore('_') }
            com.lxmusic.mobile.mediasource.DownloadCenter.start(
                com.lxmusic.mobile.mediasource.DownloadCenter.Task(
                    id = track.id,
                    title = track.title,
                    artist = track.artists,
                    album = track.album,
                    quality = status.quality,
                    platform = platform,
                    script = status.script,
                    songInfo = com.lxmusic.mobile.mediasource.LxSourceBridge.musicInfoFor(track),
                    coverUrl = track.artwork.takeIf { it.startsWith("http") },
                ),
            )
        }
        notify(R.string.native_download_started)
    }

    /** 下载当前歌曲（先取地址，再落盘） */
    fun download(track: Track) {
        viewModelScope.launch {
            com.lxmusic.mobile.mediasource.DownloadCenter.attach(getApplication())
            val identity = JSONObject().put("providerId", "lx").put("profileId", "default")
            var info = runCatching {
                core.objectResult("provider_extension", identity.put("action", "get_url")
                    .put("params", JSONObject().put("trackId", track.id)))
            }.getOrNull()
            var url = info?.optString("url").orEmpty()
            var mime = info?.optString("mimeType").orEmpty()
            if (url.isBlank()) {
                // 还没有播放地址：先取流再下载
                val ok = runCatching {
                    com.lxmusic.mobile.mediasource.LxSourceEngine.awaitReady(getApplication())
                    com.lxmusic.mobile.mediasource.LxSourceBridge.prefetch(core, track, getApplication(), player.value.selection.requested)
                }.getOrDefault(false)
                if (!ok) {
                    notify(R.string.native_download_no_url)
                    return@launch
                }
                info = runCatching {
                    core.objectResult("provider_extension", identity.put("action", "get_url")
                        .put("params", JSONObject().put("trackId", track.id)))
                }.getOrNull()
                url = info?.optString("url").orEmpty()
                mime = info?.optString("mimeType").orEmpty()
            }
            if (url.isBlank()) {
                notify(R.string.native_download_no_url)
                return@launch
            }
            val status = sourceStatus.value
            val platform = status.platform.ifBlank { track.id.substringBefore('_') }
            val songInfo = com.lxmusic.mobile.mediasource.LxSourceBridge.musicInfoFor(track)
            com.lxmusic.mobile.mediasource.DownloadCenter.start(
                com.lxmusic.mobile.mediasource.DownloadCenter.Task(
                    id = track.id,
                    title = track.title,
                    artist = track.artists,
                    album = track.album,
                    quality = status.quality,
                    platform = platform,
                    script = status.script,
                    songInfo = songInfo,
                    coverUrl = track.artwork.takeIf { it.startsWith("http") },
                ),
            )
            notify(R.string.native_download_started)
        }
    }

    /** 打开下载列表 */
    fun openDownloads() {
        navigate(NativeRoute("downloads"))
    }
    /** 已安装的脚本源列表 */
    fun installedScripts(): List<com.lxmusic.mobile.mediasource.LxSourceEngine.ScriptEntry> =
        com.lxmusic.mobile.mediasource.LxSourceEngine.scripts(getApplication())

    /** 当前生效的脚本名 */
    fun currentScriptName(): String =
        com.lxmusic.mobile.mediasource.LxSourceEngine.currentScriptName(getApplication())

    /** 手动切换音源平台：不走兜底，失败直接给出原因 */
    fun switchPlatform(platform: String) {
        val track = player.value.current ?: return
        _sourceStatus.value = _sourceStatus.value.copy(platform = platform, busy = true, error = null)
        viewModelScope.launch {
            val result = com.lxmusic.mobile.mediasource.LxSourceBridge.resolveManual(
                core, track, getApplication(), platform = platform,
                scriptFile = com.lxmusic.mobile.mediasource.LxSourceEngine.selectedFile(getApplication()),
                quality = player.value.quality.ifBlank { "320k" },
            )
            result.onSuccess {
                _sourceStatus.value = _sourceStatus.value.copy(
                    platform = platform,
                    script = currentScriptName(),
                    busy = false,
                    error = null,
                )
                command("player_play")
            }.onFailure {
                _sourceStatus.value = _sourceStatus.value.copy(busy = false, error = it.message ?: "切换失败")
            }
        }
    }

    /** 手动切换脚本源：只换脚本，不启用兜底，失败给出原因 */
    fun switchScript(file: String) {
        val track = player.value.current ?: return
        _sourceStatus.value = _sourceStatus.value.copy(busy = true, error = null)
        viewModelScope.launch {
            val platform = track.id.substringBefore('_')
            val result = com.lxmusic.mobile.mediasource.LxSourceBridge.resolveManual(
                core, track, getApplication(), platform = platform, scriptFile = file,
                quality = player.value.quality.ifBlank { "320k" },
            )
            result.onSuccess {
                _sourceStatus.value = _sourceStatus.value.copy(
                    platform = platform,
                    script = currentScriptName(),
                    busy = false,
                    error = null,
                )
                command("player_play")
            }.onFailure {
                _sourceStatus.value = _sourceStatus.value.copy(busy = false, error = it.message ?: "切换失败")
            }
        }
    }

    fun playQueueEntry(id: String) {
        val entry = player.value.entries.find { it.id == id } ?: return
        viewModelScope.launch { runCatching { com.lxmusic.mobile.mediasource.LxSourceEngine.awaitReady(getApplication()); com.lxmusic.mobile.mediasource.LxSourceBridge.prefetch(core, entry.track, getApplication(), player.value.selection.requested) } }
        if (player.value.authoritative) command("player_play_queue_entry", JSONObject().put("entryId", id))
        else command("player_play_from_queue", JSONObject().put("index", entry.index))
    }

    fun playNextQueueEntry(id: String) = editQueue("player_play_next_queue_entry", id)
    fun removeQueueEntry(id: String) = editQueue("player_remove_queue_entry", id)
    fun moveQueueEntry(id: String, targetId: String) {
        if (id != targetId) editQueue("player_reorder_queue_entry", id, targetId)
    }

    private fun editQueue(method: String, id: String, targetId: String? = null) {
        val state = player.value
        if (_queueBusy.value || !state.authoritative || id !in state.entryIds) return
        val params = JSONObject().put("entryId", id)
        if (targetId != null) {
            val target = state.entryIds.indexOf(targetId)
            if (target < 0) return
            params.put("targetIndex", target)
        }
        if (method == "player_play_next_queue_entry" && (state.currentEntry?.id == id || state.current == null)) return
        _queueBusy.value = true
        action {
            try { snapshots.trySend(core.objectResult(method, params).toString()) }
            finally { _queueBusy.value = false }
        }
    }

    fun play(tracks: List<Track>, start: Track? = tracks.firstOrNull(), shuffle: Boolean? = null, continuation: String? = null): Job? {
        if (tracks.isEmpty()) return null
        cancelPlaybackPreparation()
        return action { startTracks(tracks, start, shuffle, continuation) }
    }

    fun cancelPlaybackPreparation() {
        ++preparationSerial
        preparingCardJob?.cancel()
        preparingCardJob = null
        _preparingCard.value = null
        _failedCard.value = null
        _preparingPage.value = false
        _failedPagePlayback.value = null
    }

    fun playPage(tracks: List<Track>, shuffle: Boolean) {
        val target = route.value
        if (target.kind !in setOf("favorites", "account-playlist", "playlist")) { play(tracks, shuffle = shuffle); return }
        if (_preparingPage.value) return
        cancelPlaybackPreparation()
        val serial = preparationSerial
        _preparingPage.value = true
        preparingCardJob = action {
            try {
                val all = completePlaybackTracks(target)
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                if (all.isEmpty()) notify(R.string.native_empty)
                else startTracks(all, shuffle = shuffle)
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                if (serial == preparationSerial) _failedPagePlayback.value = shuffle to errorText(error, R.string.native_playlist_play_failed)
            } finally {
                if (serial == preparationSerial) _preparingPage.value = false
            }
        }
    }

    private suspend fun completePlaybackTracks(target: NativeRoute): List<Track> {
        val accountPage = target.kind in setOf("favorites", "account-playlist")
        if (accountPage && !localPage(target.kind)) {
            if (!account.value.authenticated) throw CoreFailure("authentication-expired", "")
            if (!account.value.canRead(target.kind)) throw CoreFailure("unsupported-operation", "")
        }
        val revision = account.value.revision
        val tracks = catalog.playbackTracks(target, if (accountPage) revision else null)
        if (accountPage && !localPage(target.kind)) {
            refreshAccount()
            if (revision != account.value.revision || !account.value.authenticated) throw CoreFailure("authentication-expired", "")
        }
        return tracks
    }

    private suspend fun startTracks(tracks: List<Track>, start: Track? = tracks.firstOrNull(), shuffle: Boolean? = null, continuation: String? = null) {
        // lx 音源：先用自定义源算好播放地址，注入 Rust provider 缓存；拿不到就不播
        if (start != null && start.providerId == "lx") {
            val ok = runCatching {
                com.lxmusic.mobile.mediasource.LxSourceEngine.awaitReady(getApplication())
                com.lxmusic.mobile.mediasource.LxSourceBridge.prefetch(core, start, getApplication(), player.value.selection.requested)
            }.getOrDefault(false)
            if (!ok) {
                notify(R.string.native_lx_no_playable_url)
                return
            }
        }
        // 顺带预取下一首，封面/自动切歌时直接可用
        val startIndex = start?.let { s -> tracks.indexOfFirst { it.id == s.id } } ?: 0
        tracks.getOrNull(startIndex + 1)?.let { next ->
            runCatching { com.lxmusic.mobile.mediasource.LxSourceBridge.prefetch(core, next, getApplication(), player.value.selection.requested) }
        }
        val request = JSONObject().put("tracks", JSONArray(tracks.map { it.json })).put("startAtId", start?.id)
        if (continuation != null) {
            request.put("providerId", start?.providerId ?: route.value.providerId).put("kind", continuation)
            if (continuation == "radar" && start != null) request.put("seedTrackIds", JSONArray(listOf(start.id)))
            executeCommand("continuation_start", JSONObject().put("request", request))
        } else {
            shuffle?.let { request.put("shuffle", it) }
            executeCommand("player_play_tracks", JSONObject().put("request", request))
        }
    }

    fun playCard(item: CatalogItem) {
        if (_preparingCard.value == item.playbackKey) return
        cancelPlaybackPreparation()
        val serial = preparationSerial
        val source = NativeRoute(item.kind, item.id, providerId = item.providerId.ifBlank { route.value.providerId }, profileId = item.profileId)
        _preparingCard.value = item.playbackKey
        preparingCardJob = action {
            try {
                val tracks = when {
                    item.kind == "account-playlist" -> completePlaybackTracks(source.copy(playlist = item.json.toString()))
                    item.json.optJSONArray("tracks") != null -> NativeModels.detail(item.kind, item.json)
                        .tracks
                    else -> completePlaybackTracks(source)
                }
                kotlinx.coroutines.currentCoroutineContext().ensureActive()
                if (tracks.isEmpty()) notify(R.string.native_empty)
                else startTracks(tracks, continuation = item.continuation)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                if (serial == preparationSerial) _failedCard.value = item.playbackKey to errorText(error, R.string.native_action_failed)
            } finally {
                if (serial == preparationSerial) _preparingCard.value = null
            }
        }
    }

    fun playTrack(tracks: List<Track>, track: Track, continuation: String? = null) {
        val current = player.value.current
        if (current?.key == track.key) command("player_toggle")
        else play(if (continuation != null) tracks.drop(tracks.indexOf(track).coerceAtLeast(0)) else tracks, track, continuation = continuation)
    }

    fun addTracks(tracks: List<Track>) {
        if (tracks.isNotEmpty()) command("player_add_tracks_to_queue", JSONObject().put("tracks", JSONArray(tracks.map { it.json })))
    }

    /** 记录一次真实播放（最近播放） */
    private var lastRecordedPlayId: String? = null
    private fun recordPlay(track: Track) {
        if (track.id.isBlank() || track.id == lastRecordedPlayId) return
        lastRecordedPlayId = track.id
        viewModelScope.launch {
            runCatching {
                core.invoke("app_recent_play", JSONObject().put("trackId", track.id).put("song", track.json))
            }
        }
    }

    /** 收藏/最近播放/我的歌单已改为本地库，不再依赖账号 */
    private fun localPage(kind: String): Boolean = kind in setOf("favorites", "recent", "account-playlists", "account-playlist")

    fun favorite(track: Track) {
        // 账号功能废弃：收藏只写本地库
        if (track.key in _pendingFavorites.value) return
        val desired = !(_favorites.value[track.key] ?: track.favorite)
        favoriteMutationVersions[track.key] = ++favoriteMutationSerial
        _pendingFavorites.value += track.key
        action {
            try {
                val result = core.objectResult("provider_set_favorite", provider(track.providerId, track.profileId).put("request", JSONObject()
                    .put("trackId", track.id).put("favorite", desired).put("clientOperationId", UUID.randomUUID().toString())
                    .put("song", track.json)))
                if (result.text("status") !in setOf("applied", "reconciled")) {
                    pageCache.clear()
                    if (route.value.kind == "favorites") load(refresh = true)
                    throw CoreFailure(if (result.text("status") == "outcome-unknown") "native.mutation.unknown" else "native.mutation.rejected", "")
                }
                _favorites.value = _favorites.value + (track.key to result.optBoolean("favorite"))
                pageCache.clear()
                _message.value = NativeText(if (result.optBoolean("favorite")) R.string.native_favorited else R.string.native_unfavorited)
                if (route.value.kind == "favorites") load(refresh = true)
            } finally { _pendingFavorites.value -= track.key }
        }
    }

    private fun projectPlaylists(items: List<CatalogItem>) {
        _playlistSummaries.value = _playlistSummaries.value + items.associate { it.id to it.json }
    }

    fun openPicker(track: Track) {
        if (!account.value.authenticated) { navigate(NativeRoute("account", providerId = track.providerId, profileId = track.profileId)); return }
        if (!account.value.canWrite(track)) return
        pickerJob?.cancel()
        _playlistErrors.value = emptyMap()
        _picker.value = PlaylistPickerState(track)
        loadPicker(reset = true)
    }

    fun closePicker() { pickerJob?.cancel(); _picker.value = null }

    fun loadPicker(reset: Boolean = false) {
        val before = _picker.value ?: return
        if (!reset && (before.loading || before.cursor == null)) return
        pickerJob?.cancel()
        _picker.value = before.copy(loading = true, error = null)
        val revision = account.value.revision
        pickerJob = viewModelScope.launch {
            try {
                val result = catalog.load(NativeRoute("account-playlists", providerId = before.track.providerId, profileId = before.track.profileId), reset, 1, if (reset) null else before.cursor)
                if (_picker.value?.track?.key != before.track.key || revision != account.value.revision) return@launch
                if (result.raw.has("authRevision") && result.raw.optLong("authRevision") != revision) throw CoreFailure("authentication-expired", "")
                val cards = result.sections.flatMap { it.cards }
                projectPlaylists(cards)
                _picker.value = before.copy(playlists = ((if (reset) emptyList() else before.playlists) + cards).distinctBy { it.id }
                    .filter { it.json.text("ownership") == "owned" && it.json.canEdit("canAddTracks") },
                    cursor = if (result.stale) null else result.cursor, loaded = true, loading = false, stale = result.stale)
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) { _picker.value = before.copy(loading = false, error = errorText(error, R.string.native_load_failed)) }
        }
    }

    /** 新建本地歌单 */
    fun createPlaylist(title: String) {
        if (title.isBlank()) return
        viewModelScope.launch {
            runCatching {
                core.objectResult("provider_create_playlist",
                    JSONObject().put("providerId", "lx").put("profileId", "default")
                        .put("request", JSONObject().put("title", title.trim())
                            .put("clientOperationId", java.util.UUID.randomUUID().toString())))
            }.onSuccess {
                pageCache.clear()
                if (route.value.kind == "account-playlists") load(refresh = true)
                notify(R.string.native_playlist_created)
            }.onFailure { notify(R.string.native_load_failed) }
        }
    }

    fun mutatePlaylist(operation: String, summary: JSONObject, track: Track? = null, title: String? = null, collected: Boolean? = null) {
        val scope = account.value.providerId to account.value.profileId
        if (scope != (route.value.providerId to route.value.profileId)) return
        val id = summary.text("id")
        val projected = _playlistSummaries.value[id] ?: summary
        val capability = when (operation) { "rename" -> "canRename"; "delete" -> "canDelete"; "add" -> "canAddTracks"; "remove" -> "canRemoveTracks"; else -> null }
        if (id.isBlank() || id in _pendingPlaylists.value) return
        if (capability != null && !projected.canEdit(capability)) return
        if (operation == "rename" && (title == null || !validPlaylistTitle(title))) return
        if (operation in setOf("add", "remove") && track == null) return
        if (operation == "collect" && projected.text("ownership") == "owned") return
        val method = when (operation) {
            "rename" -> "provider_rename_playlist"; "delete" -> "provider_delete_playlist"
            "add" -> "provider_add_playlist_track"; "remove" -> "provider_remove_playlist_track"
            "collect" -> "provider_set_playlist_collected"; else -> return
        }
        val revision = account.value.revision
        _pendingPlaylists.value += id
        _playlistErrors.value -= id
        action {
            try {
                val request = JSONObject().put("playlistId", id).put("clientOperationId", UUID.randomUUID().toString())
                title?.let { request.put("title", it.trim()) }
                track?.let { request.put("trackId", it.id).put("song", it.json) }
                collected?.let { request.put("collected", it) }
                val result = core.objectResult(method, provider(scope.first, scope.second).put("request", request))
                if (result.optLong("authRevision", 0L) != 0L) return@action
                pageCache.clear()
                if (result.text("status") !in setOf("applied", "reconciled")) {
                    if (route.value.id == id) load(refresh = true)
                    throw CoreFailure(if (result.text("status") == "outcome-unknown") "native.mutation.unknown" else "native.mutation.rejected", "")
                }
                result.optJSONObject("playlist")?.let { _playlistSummaries.value = _playlistSummaries.value + (id to it) }
                if (operation == "collect") {
                    val updated = JSONObject((_playlistSummaries.value[id] ?: projected).toString())
                    updated.put("ownership", if (collected == true) "collected" else "")
                    _playlistSummaries.value = _playlistSummaries.value + (id to updated)
                }
                _message.value = NativeText(R.string.native_mutation_applied)
                if (operation == "add" && _picker.value?.track?.key == track?.key) closePicker()
                if (operation == "delete") {
                    _playlistSummaries.value -= id
                    if (route.value.id == id && !back()) navigate(scopedRoute("account-playlists"))
                } else if (route.value.id == id) {
                    result.optJSONObject("playlist")?.let { updated ->
                        if (route.value.kind == "account-playlist") _route.value = route.value.copy(playlist = updated.toString())
                    }
                    load(refresh = true)
                }
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                if (scope != (account.value.providerId to account.value.profileId)) return@action
                if (revision == account.value.revision) _playlistErrors.value += id to errorText(error, R.string.native_action_failed)
                throw error
            } finally { _pendingPlaylists.value -= id }
        }
    }

    suspend fun loadSettingsQuality() {
        val revision = preferredQualityRevision
        syncInBackground("provider_status") {
            val status = core.objectResult("provider_status", provider())
            if (revision == preferredQualityRevision) _quality.value = status.text("preferredQuality", "automatic")
        }
    }

    fun changeQuality(value: String, current: Boolean = false) {
        if (_qualityBusy.value || value !in NativePlayback.qualities) return
        val state = player.value
        val currentTrack = state.current
        if (current && (currentTrack == null || state.selection.capabilities.any { it.quality == value && it.unavailable })) return
        _qualityBusy.value = true
        action {
            try {
                val identity = if (current) provider(currentTrack!!.providerId, currentTrack.profileId) else provider()
                val result = core.objectResult(if (current) "provider_set_current_quality" else "provider_set_preferred_quality", identity.put("quality", value))
                if (current) snapshots.trySend(result.toString()) else {
                    preferredQualityRevision++
                    _quality.value = result.text("preferredQuality", value)
                }
            } finally { _qualityBusy.value = false }
        }
    }

    fun setTheme(value: String) = preferenceStore.setTheme(value)
    fun setLanguage(value: String) = preferenceStore.setLanguage(value)
    fun setAllowConcurrentPlayback(value: Boolean) = preferenceStore.setAllowConcurrentPlayback(value)
    fun setLyrics(value: NativeLyricPreferences) = preferenceStore.setLyrics(value)
    fun setAppearance(value: NativeAppearancePreferences) = preferenceStore.setAppearance(value)
    fun setLyricPresets(value: NativeLyricPresetPreferences) = preferenceStore.setLyricPresets(value)
    fun localizedString(resource: Int): String = getApplication<Application>().withNativeLanguage(preferences.value).getString(resource)
    fun dismissMessage() { _message.value = null }
    fun notify(resource: Int) { _message.value = NativeText(resource) }

    suspend fun refreshAccount() {
        val scope = route.value.providerId to route.value.profileId
        val capabilities = plugins.state.value.providers.firstOrNull { it.text("providerId") == scope.first }?.optJSONObject("capabilities")
        val value = if (capabilities?.has("account") == true && !capabilities.optBoolean("account")) {
            JSONObject().put("state", "guest").put("providerId", scope.first).put("profileId", scope.second).put("capabilities", JSONObject())
        } else core.objectResult("provider_account_snapshot", provider(scope.first, scope.second))
        if (scope != (route.value.providerId to route.value.profileId)) return
        val next = AccountUi.parse(value)
        val previous = _account.value
        if (accountScope != scope || next.revision != previous.revision || next.authenticated != previous.authenticated || next.identity != previous.identity) {
            cancelPlaybackPreparation()
            favoriteAuthorityJob?.cancel()
            favoriteAuthorityRevision = null
            favoriteMutationVersions.clear()
            pageCache.clear()
            _favorites.value = emptyMap()
            _playlistSummaries.value = emptyMap()
            _playlistErrors.value = emptyMap()
            closePicker()
            if (route.value.kind in setOf("favorites", "recent", "account-playlists", "account-playlist")) {
                _page.value = PageState(CatalogPage(titleFor(route.value.kind)), loading = true)
            }
        }
        _account.value = next
        accountScope = scope
        if (scope.first == "qqmusic") MobileLoginOwner.adopt(value, "qqmusic")
        hydrateFavorites()
    }

    private fun hydrateFavorites() {
        val snapshot = account.value
        if (!snapshot.authenticated || !snapshot.canRead("favorites") || favoriteAuthorityRevision == snapshot.revision || favoriteAuthorityJob?.isActive == true) return
        favoriteAuthorityJob = viewModelScope.launch {
            try {
                val version = favoriteMutationSerial
                val source = NativeRoute("favorites", providerId = snapshot.providerId, profileId = snapshot.profileId)
                val page = catalog.load(source, false, 1, null)
                if (account.value.revision != snapshot.revision || !account.value.authenticated || page.raw.optLong("authRevision", -1) != snapshot.revision) return@launch
                _favorites.value += page.tracks.filter { it.key !in _pendingFavorites.value && (favoriteMutationVersions[it.key] ?: 0) <= version }.associate { it.key to true }
                favoriteAuthorityRevision = snapshot.revision
                if (route.value.kind != "favorites" && favoriteMutationSerial == version) pageCache.putIfAbsent(source, page.copy(hasMore = page.hasMore && !page.stale) to 1)
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) { /* Keep catalog playback available; the library still exposes retry. */ }
        }
    }

    private fun startAccountRevalidation() {
        revalidationJob?.cancel()
        revalidationJob = viewModelScope.launch {
            var restoreRetry = 0
            while (observing) {
                val snapshot = account.value
                val retry = snapshot.restoreNeedsRetry
                val now = android.os.SystemClock.elapsedRealtime()
                if (!_accountBusy.value && (snapshot.authenticated || retry) && now - lastAccountRefreshAt >= if (retry) 5_000 else 60_000) {
                    accountAction { syncInBackground("provider_account_refresh") { revalidateAccount(background = true) } }?.join()
                }
                val stillRetry = account.value.restoreNeedsRetry
                if (stillRetry) delay(listOf(5_000L, 15_000L, 30_000L, 60_000L)[restoreRetry.coerceAtMost(3)].also { restoreRetry++ })
                else { restoreRetry = 0; delay(5 * 60_000L) }
            }
        }
    }

    fun startLogin(method: String, smallestWidth: Int, oauth: (JSONObject) -> Unit, mobile: (String) -> Unit) = accountAction {
        val scope = route.value.providerId to route.value.profileId
        if (_loginMethods.value.firstOrNull { it.text("id") == method }?.text("flow") == "qr" && route.value.providerId != "qqmusic") {
            val snapshot = core.objectResult("provider_auth_start", provider(scope.first, scope.second).put("mobile", false), host = true)
            MobileLoginOwner.adopt(snapshot, scope.first)
            refreshAccount()
            return@accountAction
        }
        if (route.value.providerId == "qqmusic" && MobileLoginPolicy.shouldUseQqMusicApp(smallestWidth, "qqmusic", method)) {
            var snapshot = core.objectResult("provider_account_snapshot", provider())
            if (snapshot.text("state") !in MobileLoginLeaseRegistryStates) snapshot = core.objectResult("provider_auth_start", provider().put("mobile", true), host = true)
            MobileLoginOwner.adopt(snapshot, "qqmusic")
            refreshAccount()
            MobileLoginPolicy.validateLaunchUrl(snapshot.text("launchUrl"))?.let { mobile(it.authorizationUrl) }
        } else {
            val prepared = core.objectResult("provider_auth_oauth_prepare", provider(scope.first, scope.second).put("methodId", method), host = true)
            oauthAttempt = prepared.text("attemptId").takeIf(String::isNotBlank)
            oauthScope = scope
            if (oauthAttempt == null) throw CoreFailure("native.login.invalid", "")
            refreshAccount()
            try { oauth(prepared) } catch (error: Exception) { finishOAuth(null); throw error }
        }
    }

    fun finishOAuth(callback: String?, cookies: String? = null) = action {
        val attempt = oauthAttempt ?: return@action
        oauthAttempt = null
        val scope = oauthScope ?: (route.value.providerId to route.value.profileId)
        oauthScope = null
        val params = provider(scope.first, scope.second).put("attemptId", attempt)
        if (cookies != null) params.put("browserSessionCookies", JSONArray(cookies))
        if (callback == null) core.invoke("provider_auth_oauth_cancel", params, host = true)
        else core.invoke("provider_auth_oauth_complete", params.put("callbackUrl", callback), host = true)
        refreshAccount()
        pageCache.clear()
        load(refresh = true)
    }

    fun loadLoginMethods() = action {
        val scope = route.value.providerId to route.value.profileId
        _loginMethods.value = emptyList()
        val methods = (core.invoke("provider_account_login_methods", provider(scope.first, scope.second)) as? JSONArray).objects()
        if (scope == (route.value.providerId to route.value.profileId)) _loginMethods.value = methods
    }

    fun cancelLogin() = accountAction {
        val attempt = _account.value.attempt
        if (attempt.isNotBlank()) core.invoke("provider_auth_cancel", provider().put("attemptId", attempt), host = true)
        refreshAccount()
    }

    fun refreshQr() = accountAction {
        val attempt = account.value.attempt
        if (attempt.isNotBlank()) {
            val scope = route.value.providerId to route.value.profileId
            val snapshot = core.objectResult("provider_auth_refresh", provider(scope.first, scope.second).put("attemptId", attempt), host = true)
            MobileLoginOwner.adopt(snapshot, scope.first)
        }
        refreshAccount()
    }

    fun signOut() = accountAction {
        core.invoke("provider_sign_out", provider())
        refreshAccount()
        pageCache.clear()
        load(refresh = route.value.kind != "home")
    }

    fun previewIssue(category: String, summary: String, description: String) {
        if (category !in setOf("bug", "playback", "provider", "lyrics", "ui", "other") ||
            summary.isBlank() || _issueState.value.busy) return
        val draftKey = listOf(category, summary, description).joinToString("\u0000")
        _issueState.value = NativeIssueState(draftKey = draftKey, busy = true)
        action {
            try {
                val details = withContext(Dispatchers.IO) { androidSupportDetails(getApplication<Application>()) }
                val result = core.objectResult("issue_reporter_preview", JSONObject()
                    .put("draft", JSONObject().put("category", category)
                        .put("summary", summary).put("description", description))
                    .put("request", JSONObject())
                    .put("hostDetails", androidSupportText(details)))
                _issueState.value = NativeIssueState(draftKey = draftKey, preview = NativeIssuePreview(
                    result.text("title"), result.text("body"), result.text("url"), result.optBoolean("tooLongForBrowser")))
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) { _issueState.value = NativeIssueState(draftKey = draftKey, error = true) }
        }
    }

    fun copyIssueReport(context: Context, openWebsite: Boolean = false) {
        val preview = _issueState.value.preview ?: return
        if (_issueState.value.busy) return
        notify(copyFeedbackReport(context, preview.text, openWebsite))
    }

    fun openIssuePreview(context: Context) {
        val preview = _issueState.value.preview ?: return
        if (_issueState.value.busy) return
        val url = if (preview.tooLong) GITHUB_ISSUES else preview.url
        _issueState.value = _issueState.value.copy(busy = true)
        action {
            try {
                core.invoke("issue_reporter_validate_url", JSONObject().put("url", url))
                if (preview.tooLong) {
                    val copyResult = copyFeedbackReport(context, preview.text, openWebsite = false)
                    notify(copyResult)
                    if (copyResult == R.string.native_issue_copy_failed) return@action
                }
                openProjectUrl(context, url)
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) { _message.value = errorText(error, R.string.native_issue_failed) }
            finally { _issueState.value = _issueState.value.copy(busy = false) }
        }
    }

    fun loadDiagnostics() {
        if (_diagnostics.value.busy || _diagnostics.value.loading) return
        _diagnostics.value = _diagnostics.value.copy(loading = true, error = false)
        action {
            try {
                val details = withContext(Dispatchers.IO) { androidSupportDetails(getApplication<Application>()) }
                val systemExit = details.optJSONObject("lastAbnormalExit")?.let {
                    NativeAbnormalExit(it.getString("reason"), it.getLong("time"))
                }
                val managedExit = details.optJSONObject("lastManagedCrash")?.optLong("time")?.takeIf { it > 0 }?.let {
                    NativeAbnormalExit("java-crash", it)
                }
                val lastExit = listOfNotNull(systemExit, managedExit).maxByOrNull { it.timeMs }
                _diagnostics.value = _diagnostics.value.copy(lastExit = lastExit)
                val result = core.objectResult("diagnostics_snapshot", JSONObject().put("request", JSONObject()))
                val errors = result.optJSONArray("recentErrors").objects().takeLast(20).map {
                    listOf(it.text("domain"), it.text("code"), it.text("message")).filter(String::isNotBlank).joinToString(" · ")
                }
                _diagnostics.value = NativeDiagnosticsState(
                    logLevel = result.text("logLevel", "info"), recentErrors = errors, lastExit = lastExit,
                )
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) { _diagnostics.value = _diagnostics.value.copy(loading = false, error = true) }
        }
    }

    fun setDiagnosticsLevel(level: String) {
        if (NativeLogDetail.entries.none { it.key == level } || _diagnostics.value.busy || _diagnostics.value.loading) return
        if (_diagnostics.value.logLevel == level && !_diagnostics.value.error) return
        _diagnostics.value = _diagnostics.value.copy(busy = true)
        action {
            try {
                val applied = core.invoke("diagnostics_set_log_level", JSONObject().put("level", level))
                if (applied != level) throw CoreFailure("core.protocol", "")
                _diagnostics.value = _diagnostics.value.copy(logLevel = level)
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                _message.value = errorText(error, R.string.native_action_failed)
            }
            finally { _diagnostics.value = _diagnostics.value.copy(busy = false) }
        }
    }

    fun clearDiagnosticLogs() {
        if (_diagnostics.value.busy || _diagnostics.value.loading) return
        _diagnostics.value = _diagnostics.value.copy(busy = true)
        action {
            try {
                val result = core.invoke("diagnostics_clear_logs")
                val deleted = (result as? Number)?.toLong()
                _message.value = if (deleted == null) NativeText(R.string.native_diag_logs_cleared)
                    else NativeText(R.string.native_diag_logs_cleared_count, deleted)
                _diagnostics.value = _diagnostics.value.copy(busy = false)
                loadDiagnostics()
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                _diagnostics.value = _diagnostics.value.copy(busy = false)
                _message.value = errorText(error, R.string.native_action_failed)
            }
        }
    }

    fun shareDiagnosticBundle(context: Context) {
        if (_diagnostics.value.busy || _diagnostics.value.loading) return
        _diagnostics.value = _diagnostics.value.copy(busy = true)
        action {
            try {
                val directory = File(getApplication<Application>().cacheDir, "diagnostics")
                val file = File(directory, "YAQMC-diagnostics-" + System.currentTimeMillis() + ".zip")
                val target = exportDiagnosticBundle(file)
                val uri = FileProvider.getUriForFile(context, context.packageName + ".diagnostics", target)
                val send = Intent(Intent.ACTION_SEND).apply {
                    type = "application/zip"
                    putExtra(Intent.EXTRA_STREAM, uri)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                context.startActivity(Intent.createChooser(send, localizedString(R.string.native_diag_export))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) { _message.value = NativeText(R.string.native_diag_export_failed) }
            finally { _diagnostics.value = _diagnostics.value.copy(busy = false) }
        }
    }

    private data class DiagnosticUploadAttempt(
        val id: String, val description: String, val file: File, val exported: Boolean = false,
    )

    private suspend fun exportDiagnosticBundle(file: File, description: String = ""): File {
        val details = withContext(Dispatchers.IO) {
            file.parentFile?.mkdirs()
            androidSupportDetails(getApplication<Application>())
        }
        val request = JSONObject().put("includeLogs", true).put("overrideUnresolved", false)
            .put("hostPayload", details)
        if (description.isNotEmpty()) request.put("description", description)
        val result = core.objectResult("diagnostics_export_bundle_to", JSONObject()
            .put("path", file.absolutePath).put("request", request))
        return withContext(Dispatchers.IO) {
            val target = File(result.text("path")).canonicalFile
            if (target != file.canonicalFile || !target.isFile || target.length() == 0L) {
                throw CoreFailure("core.protocol", "")
            }
            target
        }
    }

    fun submitDiagnosticBundle(description: String) {
        if (_diagnosticUpload.value.busy || _diagnostics.value.busy || _diagnostics.value.loading) return
        val normalized = description.trim()
        if (normalized.toByteArray(Charsets.UTF_8).size > DIAGNOSTIC_DESCRIPTION_MAX_BYTES) return
        discardDiagnosticUpload()
        val id = UUID.randomUUID().toString()
        val directory = File(getApplication<Application>().cacheDir, "diagnostic-uploads")
        val attempt = DiagnosticUploadAttempt(id, normalized, File(directory, "$id.zip"))
        diagnosticUploadAttempt = attempt
        runDiagnosticUpload(attempt)
    }

    fun retryDiagnosticBundle() {
        if (_diagnosticUpload.value.busy || !_diagnosticUpload.value.canRetry || _diagnostics.value.busy || _diagnostics.value.loading) return
        diagnosticUploadAttempt?.let(::runDiagnosticUpload)
    }

    private fun discardDiagnosticUpload() {
        diagnosticUploadAttempt?.file?.delete()
        diagnosticUploadAttempt = null
    }

    private fun runDiagnosticUpload(attempt: DiagnosticUploadAttempt) {
        _diagnosticUpload.value = NativeDiagnosticUploadState(preparing = true)
        action {
            try {
                if (attempt.exported) {
                    if (!withContext(Dispatchers.IO) { attempt.file.isFile }) {
                        discardDiagnosticUpload()
                        _diagnosticUpload.value = NativeDiagnosticUploadState(error = R.string.native_diag_upload_missing)
                        return@action
                    }
                } else {
                    withContext(Dispatchers.IO) {
                        // Files from a terminated upload process are private cache entries.
                        attempt.file.parentFile?.listFiles()?.forEach {
                            if (it != attempt.file && it.isFile && it.extension == "zip") it.delete()
                        }
                    }
                    exportDiagnosticBundle(attempt.file, attempt.description)
                    diagnosticUploadAttempt = attempt.copy(exported = true)
                }
                _diagnosticUpload.value = NativeDiagnosticUploadState(progress = 0)
                val receipt = withContext(Dispatchers.IO) {
                    uploadDiagnostics(attempt.file, attempt.id) { progress ->
                        _diagnosticUpload.update { current ->
                            if (current.progress != null) current.copy(progress = progress) else current
                        }
                    }
                }
                discardDiagnosticUpload()
                _diagnosticUpload.value = NativeDiagnosticUploadState(receipt = receipt)
            } catch (error: CancellationException) {
                discardDiagnosticUpload()
                _diagnosticUpload.value = NativeDiagnosticUploadState()
                throw error
            } catch (error: Exception) {
                val exported = diagnosticUploadAttempt?.exported == true
                val status = (error as? DiagnosticUploadHttpError)?.status
                val serverUnavailable = status != null && status in 500..599
                val canRetry = status == null || status == 408 || status == 429 || serverUnavailable
                if (!canRetry) discardDiagnosticUpload()
                val message = when {
                    !exported -> R.string.native_diag_export_failed
                    status == 413 || status == 414 -> R.string.native_diag_upload_too_large
                    status == 429 -> R.string.native_diag_upload_rate_limit
                    serverUnavailable -> R.string.native_diag_upload_server_unavailable
                    status == null || status == 408 -> R.string.native_diag_upload_failed
                    else -> R.string.native_diag_upload_rejected
                }
                _diagnosticUpload.value = NativeDiagnosticUploadState(error = message, canRetry = canRetry)
            }
        }
    }

    fun checkForUpdates() {
        if (_updateState.value.loading) return
        _updateState.value = NativeUpdateState(loading = true)
        action {
            val result = withContext(Dispatchers.IO) { checkUpdate() }
            _updateState.value = when (result) {
                is AndroidUpdateResult.Available -> NativeUpdateState(
                    checked = true, availableVersion = result.release.versionName,
                    releaseUrl = result.release.releaseUrl, notes = result.release.notes)
                AndroidUpdateResult.NotAvailable -> NativeUpdateState(checked = true)
                is AndroidUpdateResult.Error -> NativeUpdateState(checked = true, error = true)
            }
        }
    }

    fun openProjectLink(context: Context, url: String) = action {
        try { openProjectUrl(context, url) }
        catch (_: Exception) { _message.value = NativeText(R.string.native_action_failed) }
    }

    fun loadStatistics(range: String = _statistics.value.range, quiet: Boolean = false) {
        if (range !in setOf("7-days", "30-days", "365-days", "all-time") || _statistics.value.clearing) return
        statisticsJob?.cancel()
        // Different ranges must not display stale numbers under the newly selected label.
        val previous = _statistics.value
        val snapshot = previous.snapshot.takeIf { previous.range == range }
        _statistics.value = NativeStatisticsState(range, snapshot, loading = !quiet || snapshot == null)
        statisticsJob = viewModelScope.launch {
            try {
                val result = core.objectResult("statistics_snapshot", JSONObject().put("range", range))
                _statistics.value = NativeStatisticsState(range, NativeStatisticsSnapshot.parse(result))
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) {
                _statistics.value = _statistics.value.copy(loading = false, error = true)
            }
        }
    }

    fun clearStatistics() {
        if (_statistics.value.clearing) return
        statisticsRefreshJob?.cancel()
        statisticsJob?.cancel()
        _statistics.value = _statistics.value.copy(clearing = true, loading = false)
        viewModelScope.launch {
            try {
                val result = core.objectResult("statistics_clear")
                lastStatisticsRevision = maxOf(lastStatisticsRevision, result.optLong("revision"))
                _statistics.value = _statistics.value.copy(clearing = false, snapshot = null)
                _message.value = NativeText(R.string.native_stats_cleared_count, result.optLong("deletedSessions"))
                loadStatistics()
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                _statistics.value = _statistics.value.copy(clearing = false, error = true)
                _message.value = errorText(error, R.string.native_action_failed)
            }
        }
    }

    fun cacheStats(clear: Boolean = false) {
        if (_cacheBusy.value) return
        _cacheBusy.value = true
        _cacheError.value = false
        viewModelScope.launch {
            try {
                _cache.value = NativeCacheStats.parse(core.objectResult(if (clear) "app_clear_cache" else "app_cache_stats"))
                if (clear) _message.value = NativeText(R.string.native_cache_cleared)
            } catch (error: CancellationException) { throw error }
            catch (error: Exception) {
                _cacheError.value = true
                _message.value = errorText(error, R.string.native_action_failed)
            }
            finally { _cacheBusy.value = false }
        }
    }

    fun refreshAccountSession() = accountAction { revalidateAccount(background = false) }

    private suspend fun revalidateAccount(background: Boolean) {
        lastAccountRefreshAt = android.os.SystemClock.elapsedRealtime()
        val before = account.value
        val scope = route.value.providerId to route.value.profileId
        if (background) {
            syncInBackground("provider_account_refresh") { core.invoke("provider_account_refresh", provider(scope.first, scope.second)) }
        } else {
            core.invoke("provider_account_refresh", provider(scope.first, scope.second))
        }
        if (scope != (route.value.providerId to route.value.profileId)) return
        refreshAccount()
        val home = route.value.kind == "home" || route.value.usesQqHome
        if (home) {
            if (before.authenticated != account.value.authenticated || before.identity != account.value.identity ||
                (before.restoreNeedsRetry && !account.value.restoreNeedsRetry)) {
                refreshHomeForAccountChange(before)
                return
            }
            if (background || (before.authenticated && pageJob?.isActive == true && page.value.loaded)) return
        }
        pageCache.clear()
        if (route.value.kind !in setOf("account", "settings", "library")) {
            load(refresh = !home, keepContent = home)
        }
    }

    private fun accountAction(block: suspend () -> Unit): Job? {
        if (_accountBusy.value) return null
        _accountBusy.value = true
        return action { try { block() } finally { _accountBusy.value = false } }
    }

    fun action(block: suspend () -> Unit): Job = viewModelScope.launch {
        try { block() }
        catch (error: CancellationException) { throw error }
        catch (error: Exception) { _message.value = errorText(error, R.string.native_action_failed) }
    }

    private suspend fun <T> syncInBackground(request: String, block: suspend () -> T): T? {
        return try { block() }
        catch (error: CancellationException) { throw error }
        catch (error: Exception) { logBackgroundFailure(request, error); null }
    }

    private fun logBackgroundFailure(request: String, error: Exception) {
        val code = when (val code = (error as? CoreFailure)?.code) {
            "core.protocol", "core.command_error", "core.unavailable", "core.timeout", "host.denied", "timeout" -> code
            null -> "unexpected"
            else -> "request-failed"
        }
        val message = "$request · $code"
        Log.w("YaqmcSync", message)
        viewModelScope.launch {
            try {
                core.invoke("diagnostics_log_frontend", JSONObject().put("entries", JSONArray().put(JSONObject()
                    .put("level", "warn").put("target", "android.sync").put("message", message))))
            } catch (error: CancellationException) { throw error }
            catch (_: Exception) { /* Logcat already contains the failure. */ }
        }
    }

    private fun errorText(error: Exception, fallback: Int): NativeText {
        val resource = when ((error as? CoreFailure)?.code) {
            "favorite.failed" -> R.string.native_favorite_unconfirmed
            "timeout" -> R.string.native_timeout
            "unsupported-operation" -> R.string.native_not_supported
            "authentication-expired" -> R.string.native_session_expired
            "native.mutation.unknown" -> R.string.native_mutation_unknown
            "native.mutation.rejected" -> R.string.native_mutation_rejected
            "native.login.invalid" -> R.string.native_login_invalid
            "native.login.config" -> R.string.native_login_config_invalid
            "native.create.unconfirmed" -> R.string.native_create_unconfirmed
            "core.protocol" -> R.string.native_request_failed
            "audio.focus" -> R.string.native_audio_focus
            "native.share.invalid" -> R.string.native_share_unavailable
            "native.share.public" -> R.string.native_share_public_unavailable
            "native.playlist.incomplete" -> R.string.native_playlist_play_failed
            else -> null
        }
        return NativeText(resource ?: fallback)
    }

    companion object {
        private val MobileLoginLeaseRegistryStates = setOf("starting-login", "waiting-for-scan", "waiting-for-confirmation")
        fun provider(id: String = "lx") = JSONObject().put("providerId", id)
    }
}
