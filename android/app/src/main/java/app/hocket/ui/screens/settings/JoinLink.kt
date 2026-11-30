package app.hocket.ui.screens.settings

import app.hocket.core.api.Command
import app.hocket.core.api.CommandSetCoordinatorJoinInner
import java.net.URLDecoder

/**
 * A coordinator join link, as `hocket-coordinator pair --url wss://…` prints it (as text and a QR
 * code): `hocket://coordinator?url=<urlencoded ws(s) address>&key=<64 hex characters>`. The key
 * admits this device to its own account's room on that coordinator; Navidrome accounts can reach
 * it without one (the coordinator checks their login with the server), YouTube Music needs one.
 */
data class JoinLink(val url: String, val key: String) {
    /** What applying the link sends: this coordinator and its key. */
    fun command(): Command = Command.SetCoordinatorJoin(CommandSetCoordinatorJoinInner(url, key))

    companion object {
        private val KEY = Regex("[0-9a-fA-F]{64}")
        private val URL = Regex("""wss?://[^\s/?#]+\S*""", RegexOption.IGNORE_CASE)
        private const val PREFIX = "hocket://coordinator?"

        /**
         * The join link [text] is (scanned, pasted or opened; surrounding whitespace ignored), or null.
         * Its `url` and `key` may come in any order and other parameters are ignored; both are
         * required, the address must be ws:// or wss:// and the key 64 hex characters (returned in
         * lower case).
         */
        fun parse(text: String?): JoinLink? {
            val t = text?.trim() ?: return null
            if (!t.startsWith(PREFIX, ignoreCase = true)) return null
            val params = HashMap<String, String>()
            for (part in t.substring(PREFIX.length).substringBefore('#').split('&')) {
                val i = part.indexOf('=')
                if (i <= 0) continue
                val name = part.substring(0, i)
                // A literal '+' stays a '+' (URLDecoder would make it a space).
                val value = runCatching { URLDecoder.decode(part.substring(i + 1).replace("+", "%2B"), "UTF-8") }.getOrNull() ?: return null
                params.putIfAbsent(name, value)
            }
            val url = params["url"]?.trim()?.takeIf { URL.matches(it) } ?: return null
            val key = params["key"]?.trim()?.takeIf { KEY.matches(it) } ?: return null
            return JoinLink(url, key.lowercase())
        }
    }
}
