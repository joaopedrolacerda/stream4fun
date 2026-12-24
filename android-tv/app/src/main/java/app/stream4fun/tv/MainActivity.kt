package app.stream4fun.tv

import android.content.SharedPreferences
import android.os.Bundle
import android.util.Log
import android.view.ViewGroup
import android.view.WindowManager
import androidx.annotation.OptIn
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.ui.PlayerView
import androidx.tv.material3.Button
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import androidx.tv.material3.darkColorScheme
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.json.JSONException

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val preferences = getSharedPreferences("connection", MODE_PRIVATE)
        val defaultServerAddress = getString(R.string.default_server_address)
        setContent {
            MaterialTheme(colorScheme = darkColorScheme(primary = Color(0xFFA9C4FF))) {
                Stream4FunTv(preferences, defaultServerAddress)
            }
        }
    }
}

internal enum class MediaTypeFilter(val id: String, val label: String) {
    ALL("", "Todos"),
    MOVIE("movie", "Filmes"),
    SERIES("series", "Séries"),
    ANIME("anime", "Animes");

    fun next(): MediaTypeFilter = entries[(ordinal + 1) % entries.size]
}

internal fun searchHeading(query: String, genreLabel: String?, mediaType: MediaTypeFilter): String {
    val term = query.trim()
    val parts = listOfNotNull(term.takeIf { it.isNotEmpty() }?.let { "“$it”" }, genreLabel)
    val base = parts.joinToString(" em ")
    return when {
        mediaType != MediaTypeFilter.ALL -> "$base · ${mediaType.label}"
        genreLabel == null -> "Busca por $base"
        else -> base
    }
}

private sealed interface Screen {
    data object Connect : Screen
    data class Home(val catalogs: List<Catalog>, val genres: List<Genre>) : Screen
    data class Genres(val genres: List<Genre>) : Screen
    data class Titles(val heading: String, val titles: List<Title>) : Screen
    data class Episodes(val title: Title, val details: Details) : Screen
    data class Sources(val heading: String, val sources: List<Source>) : Screen
    data class Playback(val heading: String, val media: MediaItem) : Screen
    data class Library(val server: Server) : Screen
}

@Composable
private fun Stream4FunTv(preferences: SharedPreferences, defaultServerAddress: String) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current.applicationContext
    var address by remember { mutableStateOf(preferences.getString("address", defaultServerAddress).orEmpty()) }
    var password by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    var mediaType by remember { mutableStateOf(MediaTypeFilter.ALL) }
    var selectedGenre by remember { mutableStateOf<Genre?>(null) }
    var server by remember { mutableStateOf<Server?>(null) }
    var usingLocalEngine by remember { mutableStateOf(false) }
    var stack by remember { mutableStateOf<List<Screen>>(listOf(Screen.Connect)) }
    var inFlight by remember { mutableStateOf<Job?>(null) }
    var loading by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val screen = stack.last()

    fun resetConnection(message: String? = null) {
        preferences.edit().remove("session").apply()
        password = ""
        query = ""
        mediaType = MediaTypeFilter.ALL
        selectedGenre = null
        server = null
        usingLocalEngine = false
        stack = listOf(Screen.Connect)
        error = message
    }

    fun back() {
        inFlight?.cancel()
        error = null
        if (stack.size > 1) stack = stack.dropLast(1)
    }

    fun load(operation: suspend () -> Unit) {
        if (loading) return
        loading = true
        error = null
        inFlight = scope.launch {
            try {
                operation()
            } catch (cause: CancellationException) {
                throw cause
            } catch (cause: SessionExpired) {
                resetConnection(cause.message)
            } catch (cause: IOException) {
                error = when (cause) {
                    is java.net.SocketTimeoutException, is java.net.ConnectException,
                    is java.net.UnknownHostException ->
                        "Sem conexão. Confira o endereço e se o servidor está ligado na mesma rede."
                    else -> cause.message?.takeIf {
                        it.startsWith("O servidor") || it.startsWith("O motor local") ||
                            it.startsWith("Não foi possível iniciar") || it == "Senha incorreta."
                    }
                        ?: "Falha de comunicação com o Stream4Fun."
                }
            } catch (_: JSONException) {
                error = "O endereço respondeu, mas os dados do Stream4Fun não puderam ser lidos."
            } finally {
                loading = false
            }
        }
    }

    suspend fun openHome(connection: Server, local: Boolean = false) {
        val catalogs = connection.catalogs()
        val genres = connection.genres()
        server = connection
        usingLocalEngine = local
        if (!local) {
            preferences.edit().putString("address", connection.address.toString())
                .putString("session", connection.session).apply()
            address = connection.address.toString()
        }
        password = ""
        if (selectedGenre != null && genres.none { it.id == selectedGenre?.id }) {
            selectedGenre = null
        }
        stack = listOf(Screen.Home(catalogs, genres))
    }

    fun runSearch(
        connection: Server,
        genre: Genre? = selectedGenre,
        type: MediaTypeFilter = mediaType,
        replaceTop: Boolean = false,
    ) {
        val term = query.trim()
        if (term.isEmpty() && genre == null) return
        load {
            val results = connection.search(term, type.id, genre?.id.orEmpty())
            val next = Screen.Titles(searchHeading(term, genre?.label, type), results)
            stack = if (replaceTop) stack.dropLast(1) + next else stack + next
        }
    }

    fun connect() {
        val endpoint = Server.parseAddress(address)
        if (endpoint == null) {
            error = "Digite o endereço do servidor, como 192.168.1.20:8765."
            return
        }
        val secret = password
        load {
            val connection = Server(endpoint)
            if (secret.isNotEmpty()) connection.signIn(secret)
            openHome(connection)
        }
    }

    fun openLocal() = load {
        val connection = LocalEngine.connect(context)
        server = connection
        usingLocalEngine = true
        password = ""
        stack = listOf(Screen.Library(connection))
    }

    LaunchedEffect(Unit) { openLocal() }
    BackHandler(stack.size > 1 || loading) { back() }

    if (screen is Screen.Playback) {
        server?.let { TvPlayer(it, screen.media, screen.heading, ::back) }
        return
    }
    if (screen is Screen.Library) {
        DesktopLibrary(screen.server) {
            stack = listOf(Screen.Home(emptyList(), emptyList()))
            load { openHome(screen.server, local = true) }
        }
        return
    }

    key(screen) {
        Column(
            Modifier.fillMaxSize().background(Color(0xFF101727)).padding(horizontal = 48.dp, vertical = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (stack.size > 1) Button(onClick = ::back) { Text("Voltar") }
                if (screen is Screen.Home) {
                    if (usingLocalEngine) server?.let { connection ->
                        Button(onClick = { stack = listOf(Screen.Library(connection)) }, enabled = !loading) {
                            Text("Biblioteca completa")
                        }
                    }
                    Button(onClick = { resetConnection() }, enabled = !loading) {
                        Text(if (usingLocalEngine) "Outro servidor" else "Trocar servidor")
                    }
                }
            }
            if (loading) Text("Carregando…", color = MaterialTheme.colorScheme.primary)
            error?.let { Text(it, color = Color(0xFFFFB9A9)) }
            when (screen) {
                Screen.Connect -> {
                    Text("Stream4Fun", color = Color.White, fontSize = 38.sp)
                    Text("Use a biblioteca da TV ou conecte a outro Stream4Fun.", color = Color.White)
                    Button(onClick = ::openLocal, enabled = !loading) { Text("Usar nesta TV") }
                    val initialFocus = remember { FocusRequester() }
                    TvField("Endereço do servidor", address, { address = it }, Modifier.focusRequester(initialFocus))
                    TvField("Senha do servidor", password, { password = it }, secret = true, submit = ::connect)
                    Button(onClick = ::connect, enabled = !loading) { Text("Conectar") }
                    LaunchedEffect(Unit) { initialFocus.requestFocus() }
                }
                is Screen.Home -> {
                    val connection = server ?: return@Column
                    Text("Stream4Fun", color = Color.White, fontSize = 38.sp)
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        TvField("Buscar filme, série ou anime", query, { query = it }, submit = { runSearch(connection) })
                        Button(
                            onClick = { runSearch(connection) },
                            enabled = !loading && (query.isNotBlank() || selectedGenre != null),
                        ) { Text("Buscar") }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Button(onClick = { mediaType = mediaType.next() }, enabled = !loading) {
                            Text("Tipo: ${mediaType.label}")
                        }
                        if (screen.genres.isNotEmpty()) {
                            Button(onClick = { stack += Screen.Genres(screen.genres) }, enabled = !loading) {
                                Text(selectedGenre?.let { "Gênero: ${it.label}" } ?: "Gênero: Todos")
                            }
                        }
                        if (selectedGenre != null) {
                            Button(onClick = { selectedGenre = null }, enabled = !loading) {
                                Text("Limpar gênero")
                            }
                        }
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text("Catálogos", color = Color.White, fontSize = 23.sp)
                        if (screen.catalogs.isEmpty()) {
                            Button(onClick = { load { openHome(connection, usingLocalEngine) } }, enabled = !loading) {
                                Text("Atualizar")
                            }
                        }
                    }
                    ChoiceList(screen.catalogs, !loading, "Adicione um catálogo no Stream4Fun do PC.", Catalog::label) { catalog ->
                        load { stack += Screen.Titles(catalog.label, connection.titles(catalog)) }
                    }
                }
                is Screen.Genres -> {
                    val connection = server ?: return@Column
                    Text("Escolha um gênero", color = Color.White, fontSize = 30.sp)
                    val activeHint = listOfNotNull(
                        query.trim().takeIf { it.isNotEmpty() }?.let { "Busca: “$it”" },
                        mediaType.takeIf { it != MediaTypeFilter.ALL }?.let { "Tipo: ${it.label}" },
                    ).joinToString(" · ")
                    if (activeHint.isNotEmpty()) {
                        Text(activeHint, color = Color(0xFFE0E5EF), fontSize = 15.sp)
                    }
                    val options = listOf<Genre?>(null) + screen.genres
                    ChoiceList(options, !loading, "Nenhum gênero disponível.", { it?.label ?: "Todos os gêneros" }) { chosen ->
                        if (chosen == null) {
                            selectedGenre = null
                            back()
                        } else {
                            selectedGenre = chosen
                            runSearch(connection, genre = chosen, replaceTop = true)
                        }
                    }
                }
                is Screen.Titles -> {
                    val connection = server ?: return@Column
                    Text(screen.heading, color = Color.White, fontSize = 30.sp)
                    ChoiceList(screen.titles, !loading, "Nenhum título encontrado.", Title::name) { title ->
                        load {
                            if (title.type == "movie") {
                                stack += Screen.Sources(title.name, connection.sources(title.type, title.id, null))
                            } else {
                                stack += Screen.Episodes(title, connection.details(title))
                            }
                        }
                    }
                }
                is Screen.Episodes -> {
                    val connection = server ?: return@Column
                    Text(screen.title.name, color = Color.White, fontSize = 30.sp)
                    screen.details.description?.let {
                        Text(it, color = Color(0xFFE0E5EF), maxLines = 3, overflow = TextOverflow.Ellipsis)
                    }
                    ChoiceList(screen.details.episodes, !loading, "Nenhum episódio disponível.", Episode::label) { episode ->
                        load {
                            val sources = connection.sources(screen.title.type, episode.id, episode.alternateId)
                            stack += Screen.Sources("${screen.title.name} · ${episode.label}", sources)
                        }
                    }
                }
                is Screen.Sources -> {
                    val connection = server ?: return@Column
                    Text(screen.heading, color = Color.White, fontSize = 30.sp)
                    Text("Escolha uma fonte para assistir", color = Color.White)
                    ChoiceList(screen.sources, !loading, "Nenhuma fonte de vídeo direto disponível.", Source::label) { source ->
                        load { stack += Screen.Playback(screen.heading, connection.media(source, screen.heading)) }
                    }
                }
                is Screen.Playback -> Unit
                is Screen.Library -> Unit
            }
        }
    }
}

@Composable
private fun TvField(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    secret: Boolean = false,
    submit: (() -> Unit)? = null,
) {
    var focused by remember { mutableStateOf(false) }
    val keyboard = LocalSoftwareKeyboardController.current
    Column(Modifier.widthIn(max = 420.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Text(label, color = Color(0xFFE0E5EF), fontSize = 15.sp)
        BasicTextField(
            value = value,
            onValueChange = onChange,
            modifier = modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }
                .background(Color(0xFF1D2740))
                .border(if (focused) 2.dp else 1.dp, if (focused) Color(0xFFA9C4FF) else Color(0xFF55637C))
                .padding(12.dp),
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyLarge.copy(color = Color.White),
            cursorBrush = SolidColor(Color.White),
            visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = KeyboardOptions(
                keyboardType = when {
                    secret -> KeyboardType.Password
                    submit == null -> KeyboardType.Uri
                    else -> KeyboardType.Text
                },
                imeAction = if (submit == null) ImeAction.Next else ImeAction.Done,
            ),
            keyboardActions = KeyboardActions(onDone = {
                keyboard?.hide()
                submit?.invoke()
            }),
        )
    }
}

@Composable
private fun <T> ChoiceList(
    entries: List<T>,
    enabled: Boolean,
    emptyMessage: String,
    label: (T) -> String,
    onClick: (T) -> Unit,
) {
    if (entries.isEmpty()) {
        Text(emptyMessage, color = Color(0xFFE0E5EF))
        return
    }
    val initial = remember { FocusRequester() }
    var requestedInitialFocus by remember { mutableStateOf(false) }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(9.dp), modifier = Modifier.fillMaxWidth()) {
        itemsIndexed(entries) { index, entry ->
            Button(
                onClick = { if (enabled) onClick(entry) },
                modifier = Modifier.fillMaxWidth().then(if (index == 0) Modifier.focusRequester(initial) else Modifier),
            ) {
                Text(label(entry), maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            if (index == 0) {
                LaunchedEffect(Unit) {
                    if (!requestedInitialFocus) {
                        requestedInitialFocus = true
                        initial.requestFocus()
                    }
                }
            }
        }
    }
}

@OptIn(UnstableApi::class)
@Composable
internal fun TvPlayer(
    server: Server, media: MediaItem, title: String, onBack: () -> Unit,
    startMs: Long = 0, onReady: () -> Unit = {}, onProgress: (Double, Double) -> Unit = { _, _ -> },
    onFailure: () -> Unit = {},
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var playbackFailed by remember(media) { mutableStateOf(false) }
    var loading by remember(media) { mutableStateOf(true) }
    var errorDetail by remember(media) { mutableStateOf<String?>(null) }
    val player = remember(server, media) {
        val factory = DefaultMediaSourceFactory(OkHttpDataSource.Factory(server.http))
        ExoPlayer.Builder(context).setMediaSourceFactory(factory).build()
    }
    DisposableEffect(player, lifecycle) {
        var retriedAsHls = false
        fun savePosition() {
            if (player.duration > 0) onProgress(player.currentPosition / 1000.0, player.duration / 1000.0)
        }
        val listener = object : Player.Listener {
            private var started = false
            override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_READY) {
                    loading = false
                    if (!started) {
                        started = true
                        onReady()
                    }
                } else if (state == Player.STATE_BUFFERING && !started) {
                    loading = true
                }
                if (state == Player.STATE_ENDED) savePosition()
            }
            override fun onPlayerError(error: PlaybackException) {
                Log.w("Stream4FunTv", "Playback failed (${error.errorCodeName}): ${error.message}", error)
                val canRetryAsHls = !retriedAsHls &&
                    media.localConfiguration?.mimeType != MimeTypes.APPLICATION_M3U8 &&
                    (error.errorCode == PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED ||
                        error.errorCode == PlaybackException.ERROR_CODE_PARSING_CONTAINER_MALFORMED)
                if (canRetryAsHls) {
                    retriedAsHls = true
                    val hlsMedia = media.buildUpon().setMimeType(MimeTypes.APPLICATION_M3U8).build()
                    if (startMs > 0) player.setMediaItem(hlsMedia, startMs) else player.setMediaItem(hlsMedia)
                    player.prepare()
                    player.play()
                    return
                }
                loading = false
                playbackFailed = true
                errorDetail = when (error.errorCode) {
                    PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT,
                    PlaybackException.ERROR_CODE_IO_READ_POSITION_OUT_OF_RANGE,
                    PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED,
                    PlaybackException.ERROR_CODE_IO_BAD_HTTP_STATUS ->
                        "A fonte demorou ou falhou ao responder. Tente outra fonte."
                    PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
                    PlaybackException.ERROR_CODE_DECODING_FAILED,
                    PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED ->
                        "Esta TV não conseguiu reproduzir o formato deste vídeo. Tente outra fonte."
                    else -> "Não foi possível reproduzir. Tente outra fonte."
                }
                onFailure()
            }
        }
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                player.pause()
                savePosition()
            }
        }
        lifecycle.addObserver(observer)
        player.addListener(listener)
        if (startMs > 0) player.setMediaItem(media, startMs) else player.setMediaItem(media)
        player.prepare()
        player.play()
        onDispose {
            savePosition()
            lifecycle.removeObserver(observer)
            player.removeListener(listener)
            player.release()
        }
    }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView(
            factory = { viewContext ->
                PlayerView(viewContext).apply {
                    layoutParams = ViewGroup.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    this.player = player
                    keepScreenOn = true
                    setShowBuffering(PlayerView.SHOW_BUFFERING_ALWAYS)
                    isFocusable = true
                    isFocusableInTouchMode = true
                    post {
                        requestFocus()
                        showController()
                    }
                }
            },
            modifier = Modifier.fillMaxSize(),
        )
        if (loading && !playbackFailed) {
            Column(
                Modifier.fillMaxSize().background(Color(0xAA000000)).padding(48.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(title, color = Color.White, fontSize = 28.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text("Carregando vídeo…", color = MaterialTheme.colorScheme.primary, fontSize = 18.sp)
            }
        }
        if (playbackFailed) {
            val focus = remember { FocusRequester() }
            Column(Modifier.fillMaxSize().background(Color(0xEE101727)).padding(48.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(title, color = Color.White, fontSize = 30.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(errorDetail ?: "Não foi possível reproduzir. Tente outra fonte.", color = Color.White)
                Button(onClick = onBack, modifier = Modifier.focusRequester(focus).ignoreStrayConfirm()) { Text("Voltar às fontes") }
            }
            LaunchedEffect(Unit) { focus.requestFocus() }
        }
    }
}
