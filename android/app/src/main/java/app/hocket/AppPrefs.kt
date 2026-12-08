package app.hocket

import android.content.Context
import android.content.SharedPreferences
import app.hocket.core.Commands
import app.hocket.core.HocketJson
import app.hocket.core.SettingKeys
import app.hocket.core.client.CoreClient
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.builtins.serializer

/** The app preferences' DataStore name; [BackupSet] backs up its file. */
internal const val APP_PREFS_DATASTORE = "hocket-app"

private val Context.dataStore: DataStore<Preferences> by preferencesDataStore(name = APP_PREFS_DATASTORE)

/** Where the bottom bar's items are kept: ordered ids, empty = the default bar. */
interface NavBarPrefs {
    val navItems: Flow<List<String>>
    suspend fun setNavItems(ids: List<String>)
}

/**
 * The bar as the synced core setting `nav.mobileBar`, so every phone on the account shares it. It
 * is the phone's own list: the desktop sidebar keeps its order in `actions.order.sidebar`.
 * Nothing is emitted until the core's settings snapshot has the key.
 */
class SyncedNavBarPrefs(private val client: CoreClient) : NavBarPrefs {
    private val ids = ListSerializer(String.serializer())

    override val navItems: Flow<List<String>> = client.settings
        .mapNotNull { it[SettingKeys.NAV_MOBILE_BAR]?.value }
        .map { raw -> runCatching { HocketJson.json.decodeFromString(ids, raw) }.getOrDefault(emptyList()) }
        .distinctUntilChanged()

    override suspend fun setNavItems(ids: List<String>) {
        client.dispatch(Commands.setSetting(SettingKeys.NAV_MOBILE_BAR, HocketJson.json.encodeToString(this.ids, ids)))
    }

    /**
     * One-time move of a bar saved before it synced ([AppPrefs]' device-local copy): taken only
     * when the account has none yet, and the local copy is cleared either way.
     */
    suspend fun adoptLocal(local: AppPrefs) {
        val old = local.navItems.first()
        if (old.isEmpty()) return
        if (navItems.first().isEmpty()) setNavItems(old)
        local.setNavItems(emptyList())
    }
}

/**
 * App-only preferences (DataStore). Anything that is not a core registry key lives here: the core
 * refuses unknown settings keys, and these are presentation choices of this app alone.
 */
class AppPrefs(private val store: DataStore<Preferences>) : NavBarPrefs {
    constructor(context: Context) : this(context.dataStore)

    private val navItemsKey = stringPreferencesKey("navItems")

    /** Ordered navigation item ids, comma-separated; empty = default. Superseded by [SyncedNavBarPrefs], which adopts it once. */
    override val navItems: Flow<List<String>> = store.data.map { p -> p[navItemsKey]?.split(',')?.filter { it.isNotBlank() } ?: emptyList() }

    override suspend fun setNavItems(ids: List<String>) {
        store.edit { it[navItemsKey] = ids.joinToString(",") }
    }

    private val shortcutsKey = stringPreferencesKey("shortcuts")

    /** The launcher shortcuts, in order ([AppShortcuts.fromIds]; never chosen = the default set). */
    val shortcuts: Flow<List<AppShortcut>> = store.data.map { p -> AppShortcuts.fromIds(p[shortcutsKey]?.split(',')?.filter { it.isNotBlank() }) }

    suspend fun setShortcuts(shortcuts: List<AppShortcut>) {
        store.edit { it[shortcutsKey] = shortcuts.joinToString(",") { s -> s.id } }
    }
}

/** For hosts without the app's DataStore (previews, tests on a bare Application): lives as long as the composition. */
class InMemoryNavBarPrefs(initial: List<String> = emptyList()) : NavBarPrefs {
    private val state = MutableStateFlow(initial)
    override val navItems: Flow<List<String>> = state
    override suspend fun setNavItems(ids: List<String>) { state.value = ids }
}

/**
 * Each library list's last sort (order and direction), one entry per list: a view preference of this
 * phone, so device-local rather than a synced core setting. SharedPreferences rather than
 * [AppPrefs]' DataStore because it reads synchronously: a list opens with its sort on the first
 * frame instead of querying the default first. Works on any Context (tests run on a bare Application).
 */
class ListSortPrefs(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("hocket-list-sort", Context.MODE_PRIVATE)

    /** The stored sort of [list] (as the list encodes it), or null when never chosen. */
    fun get(list: String): String? = prefs.getString(list, null)

    fun set(list: String, sort: String) = prefs.edit().putString(list, sort).apply()
}

/**
 * Recent searches: kept on this phone only (never synced to the server or other devices). Newest
 * first, once each ignoring case, at most [MAX]. SharedPreferences, like [ListSortPrefs], so the
 * list is there on the search tab's first frame.
 */
class RecentSearchPrefs(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("hocket-recent-searches", Context.MODE_PRIVATE)

    fun list(): List<String> = prefs.getString(KEY, null)?.split('\n')?.filter { it.isNotBlank() }?.take(MAX) ?: emptyList()

    /** Emits the current recent search list and every update written to preferences. */
    fun observe(): Flow<List<String>> = callbackFlow {
        trySend(list())
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            if (key == null || key == KEY) trySend(list())
        }
        prefs.registerOnSharedPreferenceChangeListener(listener)
        awaitClose { prefs.unregisterOnSharedPreferenceChangeListener(listener) }
    }

    fun remember(query: String): List<String> {
        val q = query.trim()
        if (q.isEmpty()) return list()
        return save(listOf(q) + list().filterNot { it.equals(q, ignoreCase = true) })
    }

    fun forget(query: String): List<String> = save(list() - query)

    fun clear(): List<String> = save(emptyList())

    private fun save(items: List<String>): List<String> {
        val kept = items.take(MAX)
        prefs.edit().putString(KEY, kept.joinToString("\n")).apply()
        return kept
    }

    private companion object {
        const val KEY = "recent"
        const val MAX = 6
    }
}
