package app.hocket.ui.screens.setup

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.em
import app.hocket.ui.brand.AppTile
import app.hocket.ui.brand.Brand
import app.hocket.ui.brand.brandInk
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.hocket.R
import app.hocket.core.api.AccountInfo
import app.hocket.playback.CoreHost
import app.hocket.playback.ServerCredential
import app.hocket.ui.LocalCoreClient
import app.hocket.ui.icons.HocketIcons

/**
 * Where setup is: "Where's your music?" (one source per install: a Navidrome server or YouTube
 * Music), the sign-in form, YouTube Music's sign-in, or the summary of the account just connected.
 */
private enum class SetupStep { Welcome, Form, Summary, Ytm }

/**
 * Server setup is the entire first screen (design: empty states, the Setup board): a welcome (the
 * tile and word mark, what Hocket needs, Connect to Navidrome); then the sign-in form on a sheet
 * under the shrunken mark (URL, username and password, connect), with a prominent warning for
 * `http://` addresses (the app allows cleartext, see the manifest); then the summary of the server
 * (its version, who is signed in where, its capabilities as chips, the first sync's progress) with
 * Continue ([onContinue]), or the clear error for servers below 0.63.0. [needsRelogin]: a login is
 * stored but unreadable right now; the form says so instead of looking like a sign-out.
 * [summary]: show the summary for [existing] (signed in, or too old) rather than the form. [onConnecting] runs when the form signs in, so the app holds setup open for the summary.
 * The account stays until the user logs out; setup never adds a second one. With [existing] but no
 * summary (its login is missing or unreadable), setup signs in to that account again (its server
 * form, or YouTube Music's Google sign-in) and offers Log out. Every log out from setup asks first
 * ([LogOutDialog]), as Settings does.
 */
@Composable
fun ServerSetupScreen(existing: AccountInfo?, needsRelogin: Boolean = false, summary: Boolean = existing != null && !needsRelogin, credentialError: String? = null, onConnecting: () -> Unit = {}, onContinue: () -> Unit = {}) {
    val client = LocalCoreClient.current
    var url by rememberSaveable { mutableStateOf(existing?.url ?: "") }
    var username by rememberSaveable { mutableStateOf(existing?.username ?: "") }
    // Never rememberSaveable: the saved-instance Bundle goes to system_server and outlives the process.
    var password by remember { mutableStateOf("") }
    var showPassword by rememberSaveable { mutableStateOf(false) }
    var connecting by rememberSaveable { mutableStateOf(false) }
    var urlError by rememberSaveable { mutableStateOf(false) }
    var error by rememberSaveable { mutableStateOf<String?>(null) }
    var started by rememberSaveable { mutableStateOf(needsRelogin) }
    // YouTube Music's card: sign in, or carry on without an account.
    var ytm by rememberSaveable { mutableStateOf(false) }
    var ytmError by rememberSaveable { mutableStateOf(false) }
    // YouTube Music asked for: its step held (busy) until the account arrives or the core says why not.
    var ytmBusy by rememberSaveable { mutableStateOf(false) }
    // Without an account: send plays to YouTube Music under this install's visitor id (opt-in).
    var ytmPersonalise by rememberSaveable { mutableStateOf(false) }
    // The account to log out of once the user confirms, and where setup goes after it.
    var loggingOut by remember { mutableStateOf<AccountInfo?>(null) }
    var afterLogOut by remember { mutableStateOf<() -> Unit>({}) }
    fun logOut(account: AccountInfo, then: () -> Unit) { afterLogOut = then; loggingOut = account }
    val sync by client.syncProgress.collectAsStateWithLifecycle()
    // An account whose login is missing or unreadable: setup signs in to it again (or logs out).
    val reauthAccount = existing?.takeIf { !summary }
    val reauth = reauthAccount != null
    val ytmStep = ytm || reauthAccount?.kind == app.hocket.core.api.AccountKind.YoutubeMusic

    val loginContext = androidx.compose.ui.platform.LocalContext.current
    val formAccount by androidx.compose.runtime.rememberUpdatedState(existing?.id)
    val onYtmStep by androidx.compose.runtime.rememberUpdatedState(ytmStep)
    LaunchedEffect(client) {
        client.errors.collect { e ->
            // Another account's background trouble (a server of its gone unreachable) isn't this form's.
            if (!isSetupError(e.account_id, attempting = connecting || ytmBusy, formAccount)) return@collect
            connecting = false; ytmBusy = false
            // The server form says what went wrong in words; YouTube Music's step, and the core
            // refusing another account ("log out first"), keep the core's text.
            error = setupErrorText(setupFriendlyError(e.kind, e.account_id, formAccount, onYtmStep)?.let(loginContext::getString), e.message, e.detail)
        }
    }
    // A YouTube Music sign-in is done once the core names a YouTube Music account, even the same one
    // as before (signing in again): `account` skips an unchanged value, these updates don't.
    // Re-authenticating a server emits `reachable = false` first while the probe runs: stay busy
    // until the account becomes reachable, logs out, or an error / credential-store failure arrives.
    LaunchedEffect(client) {
        client.accountUpdates.collect { a ->
            if (ytmBusy && a?.kind == app.hocket.core.api.AccountKind.YoutubeMusic) { ytmBusy = false; ytm = false }
            if (connecting && (a == null || a.reachable)) connecting = false
        }
    }
    // ...or didn't go through (Google refused it, YouTube Music unreachable, another account signed
    // in): the core's words. They take the place of an error already shown for the same attempt.
    LaunchedEffect(client) {
        client.ytmSignInFailed.collect { message ->
            if (ytmBusy || onYtmStep) { ytmBusy = false; ytmError = false; error = message }
        }
    }
    LaunchedEffect(summary, credentialError) {
        if (summary || credentialError != null) { connecting = false; ytmBusy = false }
    }
    // Signing in again: the form is that account's, as it is.
    LaunchedEffect(reauthAccount?.id) {
        reauthAccount?.takeIf { it.kind == app.hocket.core.api.AccountKind.Navidrome }?.let { url = it.url; username = it.username }
    }

    val step = when {
        ytmStep -> SetupStep.Ytm
        existing != null && summary -> SetupStep.Summary
        reauth || started -> SetupStep.Form
        else -> SetupStep.Welcome
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    fun connect() {
        val cleanUrl = normaliseServerUrl(url)
        urlError = cleanUrl == null
        if (cleanUrl == null || username.isBlank()) return
        if (reauth && client.network.value?.kind == app.hocket.core.api.NetworkKind.Offline) {
            error = context.getString(R.string.setup_error_unreachable)
            return
        }
        error = null
        connecting = true
        onConnecting()
        // The core never keeps the password: it lives in the platform keystore and is replayed on
        // every start. CoreHost stores it only once the core reports the server reachable with it.
        CoreHost.login(client::dispatch, ServerCredential(cleanUrl, username.trim(), password, null))
    }
    fun ytmAdd(cookies: String?, personalise: Boolean? = null) {
        error = null
        // This step stays until the account arrives (see ytmBusy).
        ytmBusy = true
        onConnecting()
        CoreHost.ytmLogin(client::dispatch, cookies, personalise)
    }
    val ytmSignIn = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.StartActivityForResult()) { result ->
        val cookies = result.data?.getStringExtra(app.hocket.YtmSignInActivity.EXTRA_COOKIES)
        if (result.resultCode == android.app.Activity.RESULT_OK && cookies != null) ytmAdd(cookies)
        else ytmError = true
    }
    fun ytmAnonymous() = ytmAdd(null, ytmPersonalise)
    // Back on YouTube Music's step goes back to the choice of source, as its Cancel does.
    // Not while signing in again: there is no choice to go back to.
    androidx.activity.compose.BackHandler(enabled = step == SetupStep.Ytm && !reauth) { ytm = false; ytmBusy = false; ytmPersonalise = false }
    val cleartext = url.trim().startsWith("http://", ignoreCase = true)
    val ground = Brush.verticalGradient(listOf(MaterialTheme.colorScheme.surface, MaterialTheme.colorScheme.surfaceContainer))

    BoxWithConstraints(Modifier.fillMaxSize().background(ground)) {
        val tooOld = existing != null && !CoreHost.meetsFloor(existing)
        // Room for the username and password side by side (each with room for its label and icon).
        val wideForm = maxWidth >= 520.dp
        // The mark: centred and large on the welcome, small over the form, mid-size over the summary.
        val tile by animateDpAsState(when (step) { SetupStep.Welcome -> 104.dp; SetupStep.Form -> 72.dp; SetupStep.Summary, SetupStep.Ytm -> 104.dp }, label = "setupTile")
        val mark by animateDpAsState(when (step) { SetupStep.Welcome -> 40.dp; SetupStep.Form -> 26.dp; SetupStep.Summary, SetupStep.Ytm -> 30.dp }, label = "setupMark")
        val top by animateDpAsState(when (step) { SetupStep.Welcome -> maxHeight * 0.14f; SetupStep.Form -> 40.dp; SetupStep.Summary, SetupStep.Ytm -> 72.dp }, label = "setupTop")
        Column(Modifier.fillMaxWidth().systemBarsPadding().padding(top = top).alpha(if (tooOld) 0.45f else 1f), horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(if (step == SetupStep.Welcome) 28.dp else 14.dp)) {
            AppTile(tile)
            Wordmark(mark)
        }
        when (step) {
            // "Where's your music?": a card per kind of source.
            SetupStep.Welcome -> Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().widthIn(max = 480.dp).systemBarsPadding().padding(start = 24.dp, end = 24.dp, bottom = 40.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.setup_sources_title), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp).semantics { heading() })
                SourceCard(HocketIcons.Filled.LibraryMusic, stringResource(R.string.setup_source_navidrome), stringResource(R.string.setup_source_navidrome_body), "setup.start") { started = true }
                SourceCard(HocketIcons.Filled.PlayCircle, stringResource(R.string.setup_source_ytm), stringResource(R.string.setup_source_ytm_body), "setup.ytm") { ytmError = false; error = null; ytm = true }
            }
            SetupStep.Form -> Surface(
                color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
                modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth().heightIn(max = maxHeight - 170.dp),
            ) {
                Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, top = 28.dp, bottom = 24.dp)) {
                    Text(stringResource(R.string.setup_title), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.semantics { heading() })
                    Text(stringResource(R.string.setup_subtitle), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp, bottom = 20.dp))
                    reauthAccount?.let { ReauthNotice(if (needsRelogin) stringResource(R.string.setup_relogin_notice) else stringResource(R.string.setup_reauth_notice, it.name)) }
                    val field = RoundedCornerShape(16.dp)
                    OutlinedTextField(
                        value = url, onValueChange = { url = it; urlError = false }, label = { Text(stringResource(R.string.setup_url)) },
                        placeholder = { Text(stringResource(R.string.setup_url_hint)) }, singleLine = true, isError = urlError, shape = field,
                        supportingText = if (urlError) ({ Text(stringResource(R.string.setup_error_url)) }) else null,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next),
                        // No standard autofill hint names a server address; "url" is the HTML token for one.
                        modifier = Modifier.fillMaxWidth().semantics { contentType = ContentType("url") }.testTag("setup.url"), enabled = !connecting,
                        // Signing in again: the same account (the core refuses another one until logged out).
                        readOnly = reauth,
                    )
                    if (cleartext) {
                        Surface(color = MaterialTheme.colorScheme.errorContainer, shape = RoundedCornerShape(18.dp), modifier = Modifier.fillMaxWidth().padding(top = 8.dp).testTag("setup.cleartextWarning")) {
                            Text(stringResource(R.string.setup_cleartext_warning), color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp), style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                    val user = @Composable { m: Modifier ->
                        OutlinedTextField(value = username, onValueChange = { username = it }, label = { Text(stringResource(R.string.setup_username)) }, singleLine = true, shape = field,
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next), modifier = m.semantics { contentType = ContentType.Username }.testTag("setup.username"), enabled = !connecting, readOnly = reauth)
                    }
                    val pass = @Composable { m: Modifier ->
                        OutlinedTextField(
                            value = password, onValueChange = { password = it }, label = { Text(stringResource(R.string.setup_password)) }, singleLine = true, shape = field,
                            visualTransformation = if (showPassword) VisualTransformation.None else PasswordVisualTransformation(),
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                            keyboardActions = KeyboardActions(onGo = { connect() }),
                            trailingIcon = {
                                IconButton(onClick = { showPassword = !showPassword }) {
                                    Icon(if (showPassword) HocketIcons.Filled.VisibilityOff else HocketIcons.Filled.Visibility, stringResource(if (showPassword) R.string.setup_hide_password else R.string.setup_show_password))
                                }
                            },
                            modifier = m.semantics { contentType = ContentType.Password }.testTag("setup.password"), enabled = !connecting,
                        )
                    }
                    // Side by side as on the board when there's room; stacked on phones and when the text is large.
                    if (LocalDensity.current.fontScale < 1.3f && wideForm) Row(Modifier.padding(top = 14.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) { user(Modifier.weight(1f)); pass(Modifier.weight(1f)) }
                    else Column(Modifier.padding(top = 14.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) { user(Modifier.fillMaxWidth()); pass(Modifier.fillMaxWidth()) }
                    val formError = error ?: credentialError?.let { stringResource(R.string.setup_error_credential_store, it) }
                    formError?.let {
                        Surface(color = MaterialTheme.colorScheme.errorContainer, shape = RoundedCornerShape(18.dp), modifier = Modifier.fillMaxWidth().padding(top = 16.dp).testTag("setup.error")) {
                            Text(it, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp), style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                    Spacer(Modifier.height(28.dp))
                    Button(onClick = ::connect, enabled = !connecting && url.isNotBlank() && username.isNotBlank(), shapes = ButtonDefaults.shapes(),
                        modifier = Modifier.fillMaxWidth().heightIn(min = ButtonDefaults.LargeContainerHeight).testTag("setup.connect"), contentPadding = ButtonDefaults.contentPaddingFor(ButtonDefaults.LargeContainerHeight)) {
                        if (connecting) {
                            LoadingIndicator(modifier = Modifier.size(24.dp), color = MaterialTheme.colorScheme.onPrimary)
                            Spacer(Modifier.size(12.dp))
                            Text(stringResource(R.string.setup_connecting), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight))
                        } else Text(stringResource(R.string.setup_connect), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight))
                    }
                    reauthAccount?.let { a -> TextButton(onClick = { logOut(a) { started = false } }, modifier = Modifier.fillMaxWidth().padding(top = 8.dp).heightIn(min = 48.dp).testTag("setup.logOut")) {
                        Text(stringResource(R.string.settings_log_out), color = MaterialTheme.colorScheme.error)
                    } }
                }
            }
            // Scrolls on short screens (or large text) rather than losing its last buttons under the bottom edge.
            SetupStep.Ytm -> Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().widthIn(max = 480.dp).heightIn(max = maxHeight - 170.dp).verticalScroll(rememberScrollState()).systemBarsPadding().padding(start = 24.dp, end = 24.dp, bottom = 40.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.setup_ytm_title), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().semantics { heading() })
                if (reauthAccount != null) ReauthNotice(if (needsRelogin) stringResource(R.string.setup_ytm_relogin_notice) else stringResource(R.string.setup_reauth_notice, reauthAccount.name))
                else Text(stringResource(R.string.setup_ytm_body), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp))
                val ytmMessage = if (ytmError) stringResource(R.string.setup_ytm_cancelled) else error ?: credentialError?.let { stringResource(R.string.setup_error_credential_store, it) }
                if (ytmMessage != null) Surface(color = MaterialTheme.colorScheme.errorContainer, shape = RoundedCornerShape(18.dp), modifier = Modifier.fillMaxWidth().testTag("setup.error")) {
                    Text(ytmMessage, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp), style = MaterialTheme.typography.bodyMedium)
                }
                Button(onClick = { ytmError = false; ytmSignIn.launch(android.content.Intent(context, app.hocket.YtmSignInActivity::class.java)) }, enabled = !ytmBusy, shapes = ButtonDefaults.shapes(),
                    modifier = Modifier.fillMaxWidth().heightIn(min = ButtonDefaults.LargeContainerHeight).testTag("setup.ytm.signIn"), contentPadding = ButtonDefaults.contentPaddingFor(ButtonDefaults.LargeContainerHeight)) {
                    if (ytmBusy) {
                        LoadingIndicator(modifier = Modifier.size(24.dp))
                        Spacer(Modifier.size(12.dp))
                        Text(stringResource(R.string.setup_connecting), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight))
                    } else Text(stringResource(R.string.setup_ytm_sign_in), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight))
                }
                if (reauthAccount != null) {
                    // Signing in again to a Google account: without one would be another account (refused
                    // until logged out), and there is no choice of source to go back to. Log out stays
                    // available while a sign-in is out, so one that never answers isn't a dead end.
                    TextButton(onClick = { logOut(reauthAccount) { ytm = false; ytmBusy = false } }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("setup.logOut")) {
                        Text(stringResource(R.string.settings_log_out), color = MaterialTheme.colorScheme.error)
                    }
                } else {
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(value = ytmPersonalise, enabled = !ytmBusy, role = Role.Checkbox, onValueChange = { ytmPersonalise = it }).testTag("setup.ytm.personalise"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Checkbox(checked = ytmPersonalise, onCheckedChange = null, enabled = !ytmBusy)
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.setup_ytm_personalise), style = MaterialTheme.typography.bodyLarge)
                            Text(stringResource(R.string.setup_ytm_personalise_body), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    TextButton(onClick = ::ytmAnonymous, enabled = !ytmBusy, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("setup.ytm.anonymous")) { Text(stringResource(R.string.setup_ytm_anonymous)) }
                    TextButton(onClick = { ytm = false; ytmBusy = false; ytmPersonalise = false }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("setup.ytm.back")) { Text(stringResource(R.string.setup_cancel)) }
                }
            }
            SetupStep.Summary -> existing?.let { server ->
                Column(
                    Modifier.fillMaxSize().systemBarsPadding().verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, top = 72.dp + 104.dp + 14.dp + 48.dp, bottom = 32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    // A different account is a log out: confirmed, since the account may have data
                    // (signed in again, or an established server now below the floor).
                    if (server.kind == app.hocket.core.api.AccountKind.YoutubeMusic) YtmSummary(server, sync, onContinue = onContinue, onRemove = { logOut(server) { ytm = true; ytmPersonalise = false } })
                    else ServerSummary(server, sync, onContinue = onContinue, onDifferentServer = { logOut(server) { started = true } })
                }
            }
        }
    }
    loggingOut?.let { a -> app.hocket.ui.screens.settings.LogOutDialog(a, onDismiss = { loggingOut = null }, onLoggedOut = { afterLogOut() }) }
}

/** Why setup is signing in to the account again (its login missing or unreadable), over the form. */
@Composable
private fun ReauthNotice(text: String) {
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, shape = RoundedCornerShape(18.dp), modifier = Modifier.fillMaxWidth().padding(bottom = 16.dp).testTag("setup.relogin")) {
        Text(text, color = MaterialTheme.colorScheme.onSecondaryContainer, modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

/**
 * The typed server address as the core should get it: trimmed, without trailing slashes, and with
 * the scheme lower-cased (keyboards and people capitalise it, as in "Https://"). Null when it does
 * not start with http:// or https://, in any case, followed by a host.
 */
internal fun normaliseServerUrl(raw: String): String? {
    val trimmed = raw.trim().trimEnd('/')
    val scheme = listOf("https://", "http://").firstOrNull { trimmed.startsWith(it, ignoreCase = true) } ?: return null
    val rest = trimmed.substring(scheme.length)
    return if (rest.isEmpty()) null else scheme + rest
}

/** "hocket" in the word mark's face at [size], the brand's ink. */
@Composable
private fun Wordmark(size: androidx.compose.ui.unit.Dp) {
    val sp = with(LocalDensity.current) { size.toSp() }
    Text("hocket", color = brandInk(), style = androidx.compose.ui.text.TextStyle(fontFamily = Brand.unbounded, fontWeight = FontWeight.Medium, fontSize = sp, letterSpacing = (-0.03).em),
        modifier = Modifier.semantics { heading() })
}

/**
 * The server just connected: its version (in the error colour when too old), who is signed in
 * where, the capabilities as chips, the first sync as a split progress bar, and Continue; a server
 * below the floor says why and offers only Use a different server.
 */
@Composable
private fun ServerSummary(server: AccountInfo, sync: app.hocket.core.api.SyncProgress?, onContinue: () -> Unit, onDifferentServer: () -> Unit) {
    val caps = server.capabilities
    val host = server.url.removePrefix("https://").removePrefix("http://").trimEnd('/')
    Column(Modifier.fillMaxWidth().widthIn(max = 480.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        // The headline keeps to the release ("0.64.0"); a build hash ("(1072e9f7)") only wrapped it onto a second line.
        Text(stringResource(R.string.setup_caps_version, caps.serverVersion?.substringBefore(" (") ?: "?"), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold,
            color = if (caps.meetsFloor) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
        Text(stringResource(R.string.setup_who, server.username, host), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp))
        if (!caps.meetsFloor) {
            Surface(color = MaterialTheme.colorScheme.errorContainer, shape = RoundedCornerShape(20.dp), modifier = Modifier.fillMaxWidth().padding(top = 20.dp).testTag("setup.tooOld")) {
                Text(stringResource(R.string.setup_too_old, caps.serverVersion ?: "?"), color = MaterialTheme.colorScheme.onErrorContainer, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp))
            }
        }
        FlowRow(Modifier.padding(top = 24.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            CapChip(stringResource(R.string.setup_caps_lyrics), caps.songLyrics)
            CapChip(stringResource(R.string.setup_caps_sonic), caps.sonicSimilarity)
            CapChip(stringResource(R.string.setup_caps_native), caps.nativeApi)
        }
        if (caps.meetsFloor) {
            // This server's sync only: after "Use a different server" the old one's finished run doesn't count.
            val s = sync?.takeIf { it.serverId == server.id }
            Text(when { s == null -> stringResource(R.string.setup_sync_starting); s.finished -> stringResource(R.string.setup_synced); else -> stringResource(R.string.setup_syncing, s.phase) }, style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 28.dp).semantics { liveRegion = LiveRegionMode.Polite })
            val total = s?.total?.toFloat()?.takeIf { it > 0f }
            val progress = when { s == null -> null; s.finished -> 1f; total != null -> s.done.toFloat() / total; else -> null }
            if (progress != null) LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth().padding(top = 10.dp).height(6.dp))
            else LinearProgressIndicator(modifier = Modifier.fillMaxWidth().padding(top = 10.dp).height(6.dp))
            Spacer(Modifier.height(40.dp))
            Button(onClick = onContinue, shapes = ButtonDefaults.shapes(), modifier = Modifier.fillMaxWidth().heightIn(min = ButtonDefaults.LargeContainerHeight).testTag("setup.continue"),
                contentPadding = ButtonDefaults.contentPaddingFor(ButtonDefaults.LargeContainerHeight)) { Text(stringResource(R.string.setup_continue), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight)) }
            TextButton(onClick = onDifferentServer, modifier = Modifier.padding(top = 8.dp).heightIn(min = 48.dp).testTag("setup.differentServer")) { Text(stringResource(R.string.setup_remove_server)) }
        } else {
            Spacer(Modifier.height(40.dp))
            Button(onClick = onDifferentServer, shapes = ButtonDefaults.shapes(), modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("setup.differentServer")) { Text(stringResource(R.string.setup_remove_server)) }
        }
    }
}

/**
 * A YouTube Music account just added: who is signed in (or nobody), what it offers, its first sync
 * when signed in, and Continue.
 */
@Composable
private fun YtmSummary(account: AccountInfo, sync: app.hocket.core.api.SyncProgress?, onContinue: () -> Unit, onRemove: () -> Unit) {
    val signedIn = account.features.librarySync
    Column(Modifier.fillMaxWidth().widthIn(max = 480.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(stringResource(R.string.setup_ytm_title), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(if (signedIn) stringResource(R.string.setup_ytm_who, account.username.ifEmpty { account.name }) else stringResource(R.string.setup_ytm_anon),
            style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp).testTag("setup.ytm.who"))
        FlowRow(Modifier.padding(top = 24.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            CapChip(stringResource(R.string.setup_ytm_cap_search), true)
            CapChip(stringResource(R.string.setup_caps_lyrics), true)
            CapChip(stringResource(R.string.setup_ytm_cap_library), signedIn)
            CapChip(stringResource(R.string.setup_ytm_cap_premium), account.capabilities.serverVersion == "premium")
            // Anonymous, plays go to YouTube Music only when personalised (a Google account's history is its own).
            if (!signedIn) CapChip(stringResource(R.string.setup_ytm_cap_personalised), account.features.reportPlay)
        }
        if (signedIn) {
            val s = sync?.takeIf { it.serverId == account.id }
            Text(when { s == null -> stringResource(R.string.setup_sync_starting); s.finished -> stringResource(R.string.setup_synced); else -> stringResource(R.string.setup_syncing, s.phase) }, style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 28.dp).semantics { liveRegion = LiveRegionMode.Polite })
        }
        Spacer(Modifier.height(40.dp))
        Button(onClick = onContinue, shapes = ButtonDefaults.shapes(), modifier = Modifier.fillMaxWidth().heightIn(min = ButtonDefaults.LargeContainerHeight).testTag("setup.continue"),
            contentPadding = ButtonDefaults.contentPaddingFor(ButtonDefaults.LargeContainerHeight)) { Text(stringResource(R.string.setup_continue), style = ButtonDefaults.textStyleFor(ButtonDefaults.MediumContainerHeight)) }
        TextButton(onClick = onRemove, modifier = Modifier.padding(top = 8.dp).heightIn(min = 48.dp).testTag("setup.differentServer")) { Text(stringResource(R.string.setup_remove_server)) }
    }
}

/** One kind of source on "Where's your music?: its icon, name and what it is, as a tonal card. */
@Composable
private fun SourceCard(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, body: String, tag: String, onClick: () -> Unit) {
    Surface(onClick = onClick, color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = RoundedCornerShape(24.dp), modifier = Modifier.fillMaxWidth().heightIn(min = 72.dp).testTag(tag)) {
        Row(Modifier.padding(horizontal = 20.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(28.dp))
            Spacer(Modifier.size(16.dp))
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleMedium)
                Text(body, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** A capability as a chip: filled with a check when the server has it, outlined with a cross when not. */
@Composable
private fun CapChip(label: String, ok: Boolean) {
    val state = stringResource(if (ok) R.string.cap_yes else R.string.cap_no)
    Surface(shape = CircleShape, color = if (ok) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent,
        border = if (ok) null else androidx.compose.foundation.BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = "$label, $state" }) {
        Row(Modifier.heightIn(min = 40.dp).padding(start = 10.dp, end = 14.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(if (ok) HocketIcons.Filled.Check else HocketIcons.Filled.Close, null, Modifier.size(18.dp), tint = if (ok) MaterialTheme.colorScheme.onSecondaryContainer else MaterialTheme.colorScheme.onSurfaceVariant)
            Text(label, style = MaterialTheme.typography.labelLarge, color = if (ok) MaterialTheme.colorScheme.onSecondaryContainer else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
fun CapabilitySummary(server: AccountInfo) {
    val caps = server.capabilities
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(R.string.setup_caps_title), style = MaterialTheme.typography.titleMedium)
        Text(stringResource(R.string.setup_caps_version, caps.serverVersion ?: "?"), style = MaterialTheme.typography.bodyMedium,
            color = if (caps.meetsFloor) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.error)
        if (!caps.meetsFloor) {
            Text(stringResource(R.string.setup_too_old, caps.serverVersion ?: "?"), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            CapChip(stringResource(R.string.setup_caps_lyrics), caps.songLyrics)
            CapChip(stringResource(R.string.setup_caps_sonic), caps.sonicSimilarity)
            CapChip(stringResource(R.string.setup_caps_native), caps.nativeApi)
        }
    }
}

/**
 * Whether an error about [accountId] belongs on the setup form: any while it is [attempting] (signing
 * in or adding YouTube Music: the new account's id isn't known yet), else only one about no
 * account or about [formAccount], the account the form is for.
 */
internal fun isSetupError(accountId: String?, attempting: Boolean, formAccount: String?): Boolean =
    attempting || accountId == null || accountId == formAccount

/** What the form shows: [friendly] words (else the core's [message]), and the core's [detail] (a certificate's reason, say) under them. */
internal fun setupErrorText(friendly: String?, message: String, detail: String?): String =
    listOfNotNull(friendly ?: message, detail?.takeIf { it.isNotBlank() }).joinToString("\n")

/**
 * The words the setup form puts on an error of [kind] about [accountId], or null to show the core's
 * own: always on YouTube Music's step ([ytm]), and when signed in to [formAccount] an `auth` error
 * about another account (or none yet) is the core refusing it ("log out first"), not a wrong password.
 */
internal fun setupFriendlyError(kind: app.hocket.core.api.ErrorKind, accountId: String?, formAccount: String?, ytm: Boolean): Int? = when {
    ytm -> null
    kind == app.hocket.core.api.ErrorKind.Auth && formAccount != null && accountId != formAccount -> null
    else -> loginErrorText(kind)
}

/** Friendly text for the sign-in failures people hit most, or null to show the core's own. */
private fun loginErrorText(kind: app.hocket.core.api.ErrorKind): Int? = when (kind) {
    app.hocket.core.api.ErrorKind.Auth -> R.string.setup_error_auth
    app.hocket.core.api.ErrorKind.Network -> R.string.setup_error_unreachable
    app.hocket.core.api.ErrorKind.Protocol -> R.string.setup_error_not_subsonic
    else -> null
}
