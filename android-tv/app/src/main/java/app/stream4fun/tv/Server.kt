package app.stream4fun.tv

import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import java.io.IOException
import java.text.Collator
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.Cookie
import okhttp3.FormBody
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import org.json.JSONObject

internal data class Catalog(val addon: String, val type: String, val id: String, val label: String)
internal data class Genre(val id: String, val label: String)
internal data class DownloadMediaTarget(val uri: String, val isHls: Boolean)
internal data class Title(
    val addon: String,
    val type: String,
    val id: String,
    val name: String,
    val description: String?,
)
internal data class Episode(val id: String, val alternateId: String?, val label: String)
internal data class Details(val description: String?, val episodes: List<Episode>)
internal data class Source(val url: String, val label: String)

internal class SessionExpired : IOException("Entre novamente no Stream4Fun.")

internal class Server(val address: HttpUrl, @Volatile var session: String? = null) {
    fun owns(url: HttpUrl): Boolean =
        url.scheme == address.scheme && url.host == address.host && url.port == address.port

    val http = OkHttpClient.Builder()
        .followRedirects(false)
        .connectTimeout(5, TimeUnit.SECONDS)
        .readTimeout(40, TimeUnit.SECONDS)
        .addInterceptor { chain ->
            val request = chain.request()
            val token = session
            chain.proceed(
                if (token != null && owns(request.url)) {
                    request.newBuilder().header("Cookie", "s4f_session=$token").build()
                } else request,
            )
        }
        .build()

    suspend fun signIn(password: String) = withContext(Dispatchers.IO) {
        val endpoint = url("login")
        val form = FormBody.Builder().add("password", password).build()
        http.newCall(Request.Builder().url(endpoint).post(form).build()).execute().use { response ->
            if (response.code == 401) throw IOException("Senha incorreta.")
            if (response.code != 303) throw failure(response.code)
            session = Cookie.parseAll(endpoint, response.headers).firstOrNull { it.name == "s4f_session" }?.value
                ?: throw IOException("O servidor não retornou uma sessão do Stream4Fun.")
        }
    }

    suspend fun catalogs(): List<Catalog> = JSONArray(get(url("api", "catalogs"))).mapObjects {
        Catalog(it.getString("addon_id"), it.getString("media_type"), it.getString("catalog_id"),
            "${it.getString("catalog_name")} · ${it.getString("addon_name")}")
    }

    suspend fun titles(catalog: Catalog): List<Title> =
        JSONObject(get(url("api", "addons", catalog.addon, "catalog", catalog.type, catalog.id)))
            .getJSONArray("metas").mapObjects { it.toTitle(catalog.addon) }

    suspend fun genres(): List<Genre> {
        val items = try {
            JSONArray(get(url("api", "genres"))).mapObjects {
                Genre(it.getString("id"), it.getString("label"))
            }
        } catch (cause: SessionExpired) {
            throw cause
        } catch (_: IOException) {
            return emptyList()
        }
        return sortGenresPtBr(items)
    }

    suspend fun search(query: String = "", mediaType: String = "", genre: String = ""): List<Title> {
        val endpoint = searchUrl(address, query, mediaType, genre)
        return JSONObject(get(endpoint)).getJSONArray("items").mapObjects {
            it.toTitle(it.getString("addon_id"))
        }
    }

    suspend fun details(title: Title): Details {
        val meta = JSONObject(get(url("api", "addons", title.addon, "meta", title.type, title.id)))
            .getJSONObject("meta")
        val episodes = meta.optJSONArray("videos")?.mapObjects {
            val number = it.optInt("episode", -1)
            val season = it.optInt("season", -1)
            val tag = if (season >= 0 && number >= 0) "T$season E$number" else ""
            val id = it.getString("id")
            val label = listOfNotNull(tag.takeIf(String::isNotEmpty), it.optionalText("title"))
                .joinToString(" · ").ifEmpty { id }
            Episode(id, it.optionalText("alternateId"), label)
        }.orEmpty()
        return Details(meta.optionalText("description") ?: title.description, episodes)
    }

    suspend fun sources(type: String, id: String, alternateId: String?): List<Source> {
        val endpoint = url("api", "streams", type, id).newBuilder()
            .apply { alternateId?.let { addQueryParameter("alt", it) } }.build()
        return JSONObject(get(endpoint)).getJSONArray("streams").mapObjects { stream ->
            val raw = stream.optionalText("url")?.toHttpUrlOrNull() ?: return@mapObjects null
            val label = listOfNotNull(
                stream.optionalText("name"),
                stream.optionalText("title"),
                stream.optionalText("addonName"),
            ).distinct().joinToString(" · ").ifEmpty { "Fonte de vídeo" }
            Source(raw.toString(), label)
        }.filterNotNull()
    }

    suspend fun media(source: Source, title: String): MediaItem =
        mediaFromProxy(
            url("api", "proxy-stream").newBuilder().addQueryParameter("url", source.url).build(),
            source.url,
            title,
        )

    suspend fun resolveDownloadTarget(endpoint: HttpUrl): DownloadMediaTarget = withContext(Dispatchers.IO) {
        val playlistEndpoint = endpoint.newBuilder().addPathSegment("index.m3u8").build()
        val probeClient = http.newBuilder()
            .readTimeout(5, TimeUnit.SECONDS)
            .callTimeout(8, TimeUnit.SECONDS)
            .build()
        try {
            probeClient.newCall(Request.Builder().url(playlistEndpoint).head().build()).execute().use { response ->
                if (response.code == 401) throw SessionExpired()
                if (response.isSuccessful) {
                    return@withContext DownloadMediaTarget(playlistEndpoint.toString(), isHls = true)
                }
            }
        } catch (cause: SessionExpired) {
            throw cause
        } catch (_: IOException) {
            // Fall back to direct file playback when playlist probing fails.
        }
        DownloadMediaTarget(endpoint.toString(), isHls = false)
    }

    suspend fun mediaFromDownload(endpoint: HttpUrl, title: String): MediaItem {
        val target = resolveDownloadTarget(endpoint)
        return MediaItem.Builder()
            .setUri(target.uri)
            .setMediaId(title)
            .setMimeType(if (target.isHls) MimeTypes.APPLICATION_M3U8 else null)
            .build()
    }

    suspend fun mediaFromProxy(endpoint: HttpUrl, rawUrl: String, title: String): MediaItem = withContext(Dispatchers.IO) {
        val looksHls = rawUrl.substringBefore('?').endsWith(".m3u8", ignoreCase = true)
        var mimeType: String? = if (looksHls) MimeTypes.APPLICATION_M3U8 else null
        // Probe only a few bytes with a short timeout so dead sources fail fast and allow fallback.
        val probeClient = http.newBuilder()
            .readTimeout(12, TimeUnit.SECONDS)
            .callTimeout(15, TimeUnit.SECONDS)
            .build()
        val probe = Request.Builder().url(endpoint).header("Range", "bytes=0-6").build()
        probeClient.newCall(probe).execute().use { response ->
            if (!response.isSuccessful && response.code != 416) throw failure(response.code)
            if (response.isSuccessful) {
                val type = response.header("Content-Type").orEmpty()
                if (type.startsWith("text/html", ignoreCase = true) ||
                    type.startsWith("application/json", ignoreCase = true)) {
                    throw IOException("A fonte não entregou um vídeo válido.")
                }
                val isMpegUrl = type.contains("mpegurl", ignoreCase = true)
                val prefix = response.body?.source()?.let { source ->
                    if (source.request(7)) source.buffer.copy().readUtf8(7) else ""
                }.orEmpty()
                if (isMpegUrl || prefix.startsWith("#EXTM3U")) {
                    mimeType = MimeTypes.APPLICATION_M3U8
                }
            }
        }
        MediaItem.Builder()
            .setUri(endpoint.toString())
            .setMediaId(title)
            .setMimeType(mimeType)
            .build()
    }

    private suspend fun get(endpoint: HttpUrl): String = withContext(Dispatchers.IO) {
        http.newCall(Request.Builder().url(endpoint).build()).execute().use { response ->
            if (!response.isSuccessful) throw failure(response.code)
            response.body?.string() ?: throw IOException("Resposta vazia do servidor.")
        }
    }

    private fun failure(code: Int) =
        if (code == 401) SessionExpired() else IOException("O servidor respondeu com HTTP $code.")

    private fun url(vararg segments: String) =
        address.newBuilder().apply { segments.forEach { addPathSegment(it) } }.build()

    companion object {
        internal fun sortGenresPtBr(genres: List<Genre>): List<Genre> {
            val collator = Collator.getInstance(Locale("pt", "BR"))
            return genres.sortedWith { a, b -> collator.compare(a.label, b.label) }
        }

        internal fun searchUrl(
            base: HttpUrl,
            query: String = "",
            mediaType: String = "",
            genre: String = "",
        ): HttpUrl = base.newBuilder()
            .addPathSegment("api")
            .addPathSegment("search")
            .apply {
                val trimmedQuery = query.trim()
                val trimmedType = mediaType.trim()
                val trimmedGenre = genre.trim()
                if (trimmedQuery.isNotEmpty()) addQueryParameter("q", trimmedQuery)
                if (trimmedType.isNotEmpty()) addQueryParameter("type", trimmedType)
                if (trimmedGenre.isNotEmpty()) addQueryParameter("genre", trimmedGenre)
            }
            .build()

        fun parseAddress(value: String): HttpUrl? {
            val input = value.trim()
            val address = (if ("://" in input) input else "http://$input").toHttpUrlOrNull()
            return address?.takeIf {
                it.encodedPath == "/" && it.query == null && it.fragment == null &&
                    it.username.isEmpty() && it.password.isEmpty()
            }
        }
    }
}

private fun JSONObject.optionalText(key: String): String? =
    if (isNull(key)) null else optString(key).trim().takeIf(String::isNotEmpty)

private fun JSONObject.toTitle(addon: String) =
    Title(addon, getString("type"), getString("id"), getString("name"), optionalText("description"))

private inline fun <T> JSONArray.mapObjects(transform: (JSONObject) -> T): List<T> =
    List(length()) { transform(getJSONObject(it)) }
