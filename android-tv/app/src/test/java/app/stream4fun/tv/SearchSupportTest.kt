package app.stream4fun.tv

import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.net.SocketException
import java.nio.charset.StandardCharsets
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.runBlocking
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SearchSupportTest {
    @Test
    fun buildsSearchUrlWithOnlyNonBlankParameters() {
        val base = "http://127.0.0.1:8765/".toHttpUrl()

        val queryOnly = Server.searchUrl(base, query = "  Matrix  ")
        assertEquals("Matrix", queryOnly.queryParameter("q"))
        assertNull(queryOnly.queryParameter("type"))
        assertNull(queryOnly.queryParameter("genre"))

        val genreOnly = Server.searchUrl(base, query = "   ", genre = "Action")
        assertNull(genreOnly.queryParameter("q"))
        assertNull(genreOnly.queryParameter("type"))
        assertEquals("Action", genreOnly.queryParameter("genre"))

        val combined = Server.searchUrl(base, query = "One Piece", mediaType = "anime", genre = "Adventure")
        assertEquals("/api/search", combined.encodedPath)
        assertEquals("One Piece", combined.queryParameter("q"))
        assertEquals("anime", combined.queryParameter("type"))
        assertEquals("Adventure", combined.queryParameter("genre"))
    }

    @Test
    fun cyclesMediaTypeFiltersInOrder() {
        assertEquals(MediaTypeFilter.MOVIE, MediaTypeFilter.ALL.next())
        assertEquals(MediaTypeFilter.SERIES, MediaTypeFilter.MOVIE.next())
        assertEquals(MediaTypeFilter.ANIME, MediaTypeFilter.SERIES.next())
        assertEquals(MediaTypeFilter.ALL, MediaTypeFilter.ANIME.next())
    }

    @Test
    fun formatsSearchHeadingsForAllCombinations() {
        assertEquals("Busca por “Matrix”", searchHeading("  Matrix ", null, MediaTypeFilter.ALL))
        assertEquals("“Matrix” · Filmes", searchHeading("Matrix", null, MediaTypeFilter.MOVIE))
        assertEquals("Ação", searchHeading("", "Ação", MediaTypeFilter.ALL))
        assertEquals("Ação · Séries", searchHeading("", "Ação", MediaTypeFilter.SERIES))
        assertEquals("“Matrix” em Ação", searchHeading("Matrix", "Ação", MediaTypeFilter.ALL))
        assertEquals("“Matrix” em Ação · Animes", searchHeading("Matrix", "Ação", MediaTypeFilter.ANIME))
    }

    @Test
    fun genresSortsInPtBrAndHandles404And401() = runBlocking {
        val sorted = Server.sortGenresPtBr(
            listOf(
                Genre("Sci-Fi", "Ficção científica"),
                Genre("Drama", "Drama"),
                Genre("Action", "Ação"),
            ),
        )
        assertEquals(listOf("Ação", "Drama", "Ficção científica"), sorted.map(Genre::label))

        withMockServer(handler = { _, _, _ -> MockResponse(404) }) { baseUrl ->
            assertEquals(emptyList<Genre>(), Server(baseUrl).genres())
        }

        withMockServer(handler = { _, _, _ -> MockResponse(401) }) { baseUrl ->
            try {
                Server(baseUrl).genres()
                throw AssertionError("Expected SessionExpired on HTTP 401")
            } catch (_: SessionExpired) {
                // expected
            }
        }
    }

    @Test
    fun searchSendsQueryTypeGenreAndSessionCookie() = runBlocking {
        var receivedTarget: String? = null
        var receivedCookie: String? = null
        withMockServer(handler = { _, target, headers ->
            receivedTarget = target
            receivedCookie = headers["cookie"]
            MockResponse(401)
        }) { baseUrl ->
            try {
                Server(baseUrl, session = "tok123").search(
                    query = "exemplo",
                    mediaType = "series",
                    genre = "Action",
                )
                throw AssertionError("Expected SessionExpired on HTTP 401")
            } catch (_: SessionExpired) {
                // expected
            }
            assertEquals("/api/search?q=exemplo&type=series&genre=Action", receivedTarget)
            assertEquals("s4f_session=tok123", receivedCookie)
        }
    }

    @Test
    fun resolveDownloadTargetDetectsHlsFallbackAndAuthErrors() = runBlocking {
        withMockServer(handler = { method, target, _ ->
            when (target) {
                "/media/hls-1/index.m3u8" -> {
                    assertEquals("HEAD", method)
                    MockResponse(200)
                }
                "/media/mp4-1/index.m3u8" -> MockResponse(404)
                "/media/sec-1/index.m3u8" -> MockResponse(401)
                else -> MockResponse(404)
            }
        }) { baseUrl ->
            val client = Server(baseUrl)
            val hls = client.resolveDownloadTarget(baseUrl.resolve("/media/hls-1")!!)
            assertTrue(hls.isHls)
            assertEquals(baseUrl.resolve("/media/hls-1/index.m3u8").toString(), hls.uri)

            val mp4 = client.resolveDownloadTarget(baseUrl.resolve("/media/mp4-1")!!)
            assertFalse(mp4.isHls)
            assertEquals(baseUrl.resolve("/media/mp4-1").toString(), mp4.uri)

            try {
                client.resolveDownloadTarget(baseUrl.resolve("/media/sec-1")!!)
                throw AssertionError("Expected SessionExpired on HTTP 401")
            } catch (_: SessionExpired) {
                // expected
            }
        }
    }

    private data class MockResponse(
        val code: Int,
        val body: String = "",
        val contentType: String = "text/plain",
    )

    private inline fun withMockServer(
        noinline handler: (method: String, target: String, headers: Map<String, String>) -> MockResponse,
        block: (HttpUrl) -> Unit,
    ) {
        val running = AtomicBoolean(true)
        val socket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
        val worker = Thread {
            while (running.get()) {
                val client = try {
                    socket.accept()
                } catch (_: SocketException) {
                    break
                }
                client.use { conn ->
                    val reader = BufferedReader(InputStreamReader(conn.getInputStream(), StandardCharsets.US_ASCII))
                    val requestLine = reader.readLine() ?: return@use
                    val headers = mutableMapOf<String, String>()
                    while (true) {
                        val header = reader.readLine()
                        if (header.isNullOrEmpty()) break
                        val colon = header.indexOf(':')
                        if (colon > 0) {
                            headers[header.substring(0, colon).trim().lowercase()] = header.substring(colon + 1).trim()
                        }
                    }
                    val parts = requestLine.split(' ')
                    val method = parts.getOrElse(0) { "" }
                    val target = parts.getOrElse(1) { "" }
                    val response = handler(method, target, headers)
                    val bodyBytes = response.body.toByteArray(StandardCharsets.UTF_8)
                    val out = conn.getOutputStream()
                    val head = buildString {
                        append("HTTP/1.1 ${response.code} Test\r\n")
                        append("Content-Type: ${response.contentType}\r\n")
                        append("Content-Length: ${bodyBytes.size}\r\n")
                        append("Connection: close\r\n\r\n")
                    }.toByteArray(StandardCharsets.US_ASCII)
                    out.write(head)
                    if (method != "HEAD" && bodyBytes.isNotEmpty()) {
                        out.write(bodyBytes)
                    }
                    out.flush()
                }
            }
        }.apply {
            isDaemon = true
            start()
        }
        try {
            block("http://127.0.0.1:${socket.localPort}/".toHttpUrl())
        } finally {
            running.set(false)
            socket.close()
            worker.join(2000)
        }
    }
}
