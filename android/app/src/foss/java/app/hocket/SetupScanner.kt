package app.hocket

import android.content.Context

/** A FOSS build has no in-app scanner: the system camera opens a join link's hocket://coordinator link. */
internal object SetupScanner {
    const val available = false

    fun scan(context: Context, onResult: (String) -> Unit, onError: () -> Unit) = Unit
}
