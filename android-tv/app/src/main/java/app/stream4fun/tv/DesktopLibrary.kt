package app.stream4fun.tv

import android.content.ActivityNotFoundException
import android.net.Uri
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.JsPromptResult
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.MediaItem
import androidx.tv.material3.Button
import androidx.tv.material3.Text
import java.io.IOException
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import org.json.JSONObject

@Composable
internal fun DesktopLibrary(server: Server, onBack: () -> Unit) {
    val session = server.session
    if (session == null) {
        val focus = remember { FocusRequester() }
        Button(onClick = onBack, modifier = Modifier.focusRequester(focus)) { Text("Voltar") }
        LaunchedEffect(Unit) { focus.requestFocus() }
        return
    }

    var selection by remember { mutableStateOf<ValueCallback<Array<Uri>>?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        selection?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data))
        selection = null
    }
    DisposableEffect(Unit) {
        onDispose { selection?.onReceiveValue(null) }
    }

    var browser by remember { mutableStateOf<WebView?>(null) }
    var playback by remember { mutableStateOf<PlaybackRequest?>(null) }
    var fallbackAttempts by remember { mutableStateOf(0) }
    var fallbackNotice by remember { mutableStateOf<String?>(null) }
    fun closePlayback() {
        playback = null
        fallbackAttempts = 0
        fallbackNotice = null
    }
    fun startPlayback(request: PlaybackRequest) {
        fallbackAttempts = 0
        fallbackNotice = null
        playback = request
    }
    fun tryFallbackStream(onNoFallback: () -> Unit) {
        val view = browser
        if (view == null || fallbackAttempts >= 4) {
            onNoFallback()
            return
        }
        view.evaluateJavascript("window.nextTvFallbackStream?.()") { raw ->
            val json = try {
                if (raw == null || raw == "null") null else JSONObject("{\"v\":$raw}").optString("v", "")
            } catch (_: org.json.JSONException) {
                null
            }
            val next = json?.takeIf { it.isNotEmpty() }?.let { PlaybackRequest.parse(it) }
            if (next != null) {
                fallbackAttempts += 1
                fallbackNotice = "A fonte não respondeu. Tentando a próxima…"
                playback = next
            } else {
                onNoFallback()
            }
        }
    }
    BackHandler {
        if (playback != null) {
            closePlayback()
            return@BackHandler
        }
        browser?.evaluateJavascript(HANDLE_BACK) { handled ->
            if (handled != "true") onBack()
        } ?: onBack()
    }
    Box(Modifier.fillMaxSize().background(Color(0xFF101727))) {
        AndroidView(
            factory = { context ->
                WebView(context).apply {
                    val view = this
                    browser = view
                    // Without MATCH_PARENT, Compose defaults WebView to WRAP_CONTENT and Chromium sets 100vh to 0px.
                    layoutParams = ViewGroup.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    settings.mediaPlaybackRequiresUserGesture = false
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    isFocusable = true
                    isFocusableInTouchMode = true
                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                            val url = request.url.toString().toHttpUrlOrNull() ?: return true
                            return !server.owns(url)
                        }

                        override fun onPageFinished(view: WebView, url: String) {
                            val parsed = url.toHttpUrlOrNull() ?: return
                            if (server.owns(parsed) && parsed.encodedPath == "/") {
                                view.evaluateJavascript(REMOTE_CONTROLS, null)
                            }
                        }
                    }
                    webChromeClient = object : WebChromeClient() {
                        override fun onJsPrompt(
                            view: WebView, url: String, message: String, defaultValue: String?,
                            result: JsPromptResult,
                        ): Boolean {
                            val parsed = url.toHttpUrlOrNull() ?: return false
                            if (message != "stream4fun.play" || !server.owns(parsed)) return false
                            val request = defaultValue?.let { PlaybackRequest.parse(it) }
                            if (request != null) startPlayback(request)
                            result.confirm(if (request != null) "ok" else "")
                            return true
                        }

                        override fun onShowFileChooser(
                            webView: WebView,
                            filePathCallback: ValueCallback<Array<Uri>>,
                            fileChooserParams: FileChooserParams,
                        ): Boolean {
                            selection?.onReceiveValue(null)
                            selection = filePathCallback
                            try {
                                picker.launch(fileChooserParams.createIntent())
                            } catch (_: ActivityNotFoundException) {
                                selection = null
                                return false
                            }
                            return true
                        }
                    }
                    CookieManager.getInstance().setCookie(
                        server.address.toString(),
                        "s4f_session=$session; Path=/; HttpOnly; SameSite=Strict",
                    ) { accepted ->
                        if (accepted) view.post {
                            if (view.isAttachedToWindow) view.loadUrl(server.address.toString())
                        }
                    }
                    requestFocus()
                }
            },
            modifier = Modifier.fillMaxSize(),
            update = { view ->
                val targetVisibility = if (playback == null) View.VISIBLE else View.INVISIBLE
                val becameVisible = targetVisibility == View.VISIBLE && view.visibility != View.VISIBLE
                view.visibility = targetVisibility
                if (becameVisible) {
                    view.post {
                        view.requestFocus()
                        view.evaluateJavascript("window.restoreWatchFocus?.()", null)
                    }
                }
            },
            onRelease = { view ->
                browser = null
                view.stopLoading()
                view.destroy()
            },
        )
        playback?.let { request ->
            NativePlayback(server, request, fallbackNotice, browser, ::tryFallbackStream, ::closePlayback)
        }
    }
}

private data class PlaybackRequest(val path: String, val title: String, val id: String, val startMs: Long) {
    companion object {
        fun parse(json: String): PlaybackRequest? {
            val data = try { JSONObject(json) } catch (_: org.json.JSONException) { return null }
            val path = data.optString("path")
            if (!path.startsWith("/api/proxy-stream?url=") &&
                !Regex("/media/[a-zA-Z0-9_-]+").matches(path)) return null
            return PlaybackRequest(path, data.optString("title"), data.optString("id"),
                data.optLong("startMs").coerceAtLeast(0))
        }
    }
}

@Composable
private fun NativePlayback(
    server: Server,
    request: PlaybackRequest,
    statusNotice: String?,
    browser: WebView?,
    tryFallback: (onNoFallback: () -> Unit) -> Unit,
    close: () -> Unit,
) {
    var media by remember(request) { mutableStateOf<MediaItem?>(null) }
    var failureMessage by remember(request) { mutableStateOf<String?>(null) }
    LaunchedEffect(request) {
        val endpoint = server.address.resolve(request.path)
        val rawUrl = endpoint?.queryParameter("url")?.trim()
        try {
            media = when {
                endpoint != null && rawUrl != null &&
                    (rawUrl.startsWith("http://") || rawUrl.startsWith("https://")) ->
                    server.mediaFromProxy(endpoint, rawUrl, request.title)
                endpoint != null && request.path.startsWith("/media/") ->
                    server.mediaFromDownload(endpoint, request.title)
                else -> throw IOException("Endereço de mídia inválido.")
            }
        } catch (cause: IOException) {
            val fallbackError = when (cause) {
                is java.net.SocketTimeoutException -> "A fonte demorou demais para responder. Tente outra."
                else -> cause.message?.takeIf { it.startsWith("A fonte") }
                    ?: "A fonte não respondeu. Tente outra."
            }
            if (request.path.startsWith("/api/proxy-stream?url=")) {
                tryFallback {
                    browser?.evaluateJavascript("window.markTvStreamFailed?.()", null)
                    failureMessage = fallbackError
                }
            } else {
                failureMessage = fallbackError
            }
        }
    }
    val item = media
    if (item == null) {
        val focus = remember { FocusRequester() }
        Column(
            Modifier.fillMaxSize().background(Color.Black).padding(48.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(request.title, color = Color.White, fontSize = 28.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(failureMessage ?: statusNotice ?: "Abrindo vídeo…", color = Color.White)
            Button(onClick = close, modifier = Modifier.focusRequester(focus).ignoreStrayConfirm()) { Text("Voltar") }
        }
        LaunchedEffect(Unit) { focus.requestFocus() }
        return
    }
    var started by remember(item) { mutableStateOf(false) }
    TvPlayer(
        server = server,
        media = item,
        title = request.title,
        onBack = close,
        startMs = request.startMs,
        onReady = {
            started = true
            browser?.evaluateJavascript("recordHistory()", null)
        },
        onProgress = { position, duration ->
            val id = JSONObject.quote(request.id)
            browser?.evaluateJavascript("window.saveTvProgress($id, $position, $duration)", null)
        },
        onFailure = {
            if (!started && request.path.startsWith("/api/proxy-stream?url=")) {
                tryFallback { browser?.evaluateJavascript("window.markTvStreamFailed?.()", null) }
            } else {
                browser?.evaluateJavascript("window.markTvStreamFailed?.()", null)
            }
        },
    )
}

private const val HANDLE_BACK = """
    (() => {
      const activeEl = document.activeElement;
      if (activeEl?.dataset?.tvInput === '1' && !activeEl.readOnly) {
        activeEl.readOnly = true;
        return true;
      }
      const player = document.querySelector('#playerScreen.active');
      if (player) {
        if (!document.getElementById('playerSettings').hidden) {
          togglePlayerSettings(false);
          document.getElementById('playerSettingsBtn')?.focus();
        } else if (isPlayerOpen() || !episodeState.selectedId) {
          goBack();
        } else {
          window.returnToEpisodes();
        }
        return true;
      }
      if (!document.getElementById('themePanel').hidden) {
        toggleThemePanel(false);
        document.getElementById('themeBtn')?.focus();
        return true;
      }
      const header = document.querySelector('body > header');
      if (activeEl && !header.contains(activeEl)) {
        window.scrollTo({ top: 0, behavior: 'instant' });
        document.querySelector('nav.tabs button.active')?.focus({ preventScroll: true });
        return true;
      }
      if (!document.querySelector('#tab-recommendations.active')) {
        switchTab('recommendations');
        window.scrollTo({ top: 0, behavior: 'instant' });
        document.querySelector('nav.tabs button.active')?.focus({ preventScroll: true });
        return true;
      }
      return false;
    })();
"""

private const val REMOTE_CONTROLS = """
    (() => {
      if (window.__s4fTvReady) return;
      window.__s4fTvReady = true;

      const style = document.createElement('style');
      const webPlayback = window.playMedia;
      let watchButton = null;
      window.playMedia = function(path, title, type, id, rawUrl, alt, resumeAt) {
        watchButton = document.activeElement;
        const startMs = Math.round((resumeAt || resumePosition(id, alt) || 0) * 1000);
        if (prompt('stream4fun.play', JSON.stringify({path, title, id, startMs})) !== 'ok') {
          return webPlayback.apply(this, arguments);
        }
      };
      window.markTvStreamFailed = () => {
        if (typeof playingStream !== 'undefined' && playingStream) {
          markStreamFailed(playingStream);
        }
      };
      window.nextTvFallbackStream = () => {
        if (typeof playingStream === 'undefined' || !playingStream) return null;
        const failed = playingStream;
        markStreamFailed(failed);
        const next = rankBySimilarity(currentStreams, failed)[0];
        if (!next) return null;
        playingStream = next;
        const card = document.querySelector('#modalStreams .stream-card[data-index="' + currentStreams.indexOf(next) + '"]');
        watchButton = card?.querySelector('.stream-actions .primary') || watchButton;
        const path = '/api/proxy-stream?url=' + encodeURIComponent(next.url);
        const startMs = Math.round((resumePosition(next.mediaId, next.alternateId) || 0) * 1000);
        return JSON.stringify({ path, title: next.mediaTitle, id: next.mediaId, startMs });
      };
      window.saveTvProgress = (id, position, duration) => {
        if (!id || duration < MIN_EPISODE_SECONDS || position <= MIN_PROGRESS_SECONDS) return;
        lastProgressSave = fetch('/api/progress', {
          method: 'POST', headers: {'Content-Type':'application/json'},
          body: JSON.stringify({media_id: id, position, duration})
        }).then(async response => {
          if (response.ok) {
            watchProgress.set(id, await response.json());
            refreshWatchMarks();
          }
        }).catch(() => {});
      };

      style.textContent = `
        form[action="/logout"] { display: none !important; }
        :focus { outline: 3px solid #fff !important; outline-offset: 2px; box-shadow: 0 0 0 5px var(--accent) !important; }
        [data-tv-input="1"][readonly] { caret-color: transparent; }
        header { background: var(--bg); padding-block: 9px; }
        main { padding-block: 12px; }
        #tab-movies .toolbar { margin-bottom: 8px; gap: 8px; }
        #searchInput { min-width: 170px !important; }
        #genreFilter { max-width: 24vw; }
        #catalogSelect { min-width: 150px !important; max-width: 26vw; }
        .poster-grid { grid-template-columns: repeat(7, minmax(0, 1fr)); gap: 12px; }
        .poster-grid > small, .poster-grid > .empty { grid-column: 1 / -1; }
        .home-hero { min-height: 42vh; margin-top: 0; border-radius: 10px; }
        .home-hero-body { padding: 22px 26px; }
        .home-hero-actions button { scroll-margin-top: 68px; }
        .shelf { scroll-margin-top: 68px; margin-bottom: 22px; }
        .shelf-row { grid-auto-columns: calc((100% - 72px) / 7); gap: 12px; padding: 6px 6px 12px; scroll-snap-type: none; }
        .movie-card { min-width: 0; scroll-margin: 68px 8px 12px; border-radius: 8px; }
        .movie-card:focus { border-color: #fff; }
        .movie-info { padding: 6px; }
        .movie-title { font-size: 0.83rem; display: -webkit-box; -webkit-box-orient: vertical;
          -webkit-line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; }
        .movie-info .badge { font-size: 0.65rem; }
        .save-btn { width: 27px; height: 27px; top: 5px; right: 5px; background: var(--bg); pointer-events: none; }
        .save-btn svg { width: 16px; height: 16px; }
        header, .save-btn, .player-settings, .has-episodes.episode-open .streams-box { backdrop-filter: none; }
        .has-episodes.episode-open .streams-box { background: var(--bg); }
        #tab-movies .toolbar > * { scroll-margin-top: 68px; }
        .movie-card, .save-btn, .episode-card { transform: none !important; transition: none; }
        .episode-card { scroll-margin: 68px 0 12px; }
        .episode-open .episode-detail .episode-thumb, .episode-open .episode-detail p { display: none; }
        .episode-open .streams-box { padding: 12px; }
        .stream-actions button, .episodes-toolbar > * { scroll-margin-block: 68px 12px; }
        .skeleton .poster-box, .skeleton .line { animation: none; }
      `;
      document.head.append(style);

      const header = document.querySelector('body > header');
      const main = document.querySelector('body > main');
      const player = document.getElementById('playerScreen');
      const lobby = document.getElementById('playerLobby');
      const streamsBox = document.getElementById('streamsBox');
      const streams = document.getElementById('modalStreams');
      const episodes = document.getElementById('episodesList');
      const recShelves = document.getElementById('recommendationShelves');
      const back = player.querySelector('.player-topbar .back-btn');
      const streamsBack = document.querySelector('#streamsBox .back-btn');
      const season = document.getElementById('seasonSelect');

      const cardSelector = 'article.movie-card[onclick]';
      const inputSelector = 'input:not([type=checkbox]):not([type=radio]):not([type=range]):not([type=color]):not([type=file]):not([type=button]):not([type=submit]):not([type=hidden]), textarea';
      const focusableSelector = 'button:not(:disabled), a[href], select:not(:disabled), input:not(:disabled), textarea:not(:disabled), summary, article.movie-card[onclick]';
      const actionsSelector = '.stream-card:not([hidden]) .stream-actions .primary';

      function isVisible(el) {
        if (!el || !el.isConnected || el.disabled || el.hidden) return false;
        if (el.closest('[hidden], .tab-panel:not(.active)')) return false;
        if (el.closest('details:not([open])') && !el.closest('summary')) return false;
        if (el.tabIndex < 0 || el.matches('.save-btn')) return false;
        const rects = el.getClientRects();
        if (!rects.length) return false;
        const r = rects[0];
        return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== 'hidden';
      }

      function visibleAll(selector, root = document) {
        return Array.from(root.querySelectorAll(selector)).filter(isVisible);
      }

      function headerHeight() {
        return header ? header.getBoundingClientRect().height : 56;
      }

      function getGridColumns(el) {
        if (!el || !el.clientWidth) return 1;
        const cols = getComputedStyle(el).gridTemplateColumns;
        if (!cols || cols === 'none') return 1;
        return cols.trim().split(/\s+/).length;
      }

      function centerX(el) {
        const r = el.getBoundingClientRect();
        return r.left + r.width / 2;
      }

      function nearestByX(candidates, ref) {
        if (!candidates.length) return null;
        if (!ref) return candidates[0];
        const rx = centerX(ref);
        let best = candidates[0];
        let bestDist = Math.abs(centerX(best) - rx);
        for (let i = 1; i < candidates.length; i++) {
          const d = Math.abs(centerX(candidates[i]) - rx);
          if (d < bestDist) { best = candidates[i]; bestDist = d; }
        }
        return best;
      }

      function scrollIntoSafeView(target) {
        if (!target) return;
        if (streamsBox.contains(target) && lobby.classList.contains('episode-open')) {
          const bounds = target.getBoundingClientRect();
          const box = streamsBox.getBoundingClientRect();
          if (bounds.top < box.top + 16) streamsBox.scrollTop += bounds.top - (box.top + 16);
          else if (bounds.bottom > box.bottom - 16) streamsBox.scrollTop += bounds.bottom - (box.bottom - 16);
          return;
        }
        if (lobby.contains(target)) {
          requestAnimationFrame(() => {
            if (document.activeElement !== target) return;
            const bounds = target.getBoundingClientRect();
            const viewport = lobby.getBoundingClientRect();
            const top = viewport.top + 68;
            const bottom = viewport.bottom - 16;
            if (bounds.top < top) lobby.scrollTop += bounds.top - top;
            else if (bounds.bottom > bottom) lobby.scrollTop += bounds.bottom - bottom;
          });
          return;
        }
        if (player.contains(target)) return;
        if (header.contains(target)) {
          window.scrollTo({ top: 0, behavior: 'instant' });
          return;
        }
        const shelfRow = target.closest('.shelf-row');
        if (shelfRow) {
          const cr = target.getBoundingClientRect();
          const rr = shelfRow.getBoundingClientRect();
          if (cr.left < rr.left + 8) shelfRow.scrollLeft += cr.left - (rr.left + 8);
          else if (cr.right > rr.right - 8) shelfRow.scrollLeft += cr.right - (rr.right - 8);
          const shelf = shelfRow.closest('.shelf');
          const topPad = headerHeight() + 8;
          const sr = (shelf || target).getBoundingClientRect();
          if (sr.top < topPad) window.scrollBy(0, sr.top - topPad);
          else if (cr.bottom > window.innerHeight - 12) window.scrollBy(0, cr.bottom - (window.innerHeight - 12));
          return;
        }
        const bounds = target.getBoundingClientRect();
        const topPad = headerHeight() + 10;
        const bottomPad = window.innerHeight - 14;
        if (bounds.top < topPad) window.scrollBy(0, bounds.top - topPad);
        else if (bounds.bottom > bottomPad) window.scrollBy(0, bounds.bottom - bottomPad);
      }

      function moveFocus(target) {
        if (!isVisible(target)) return false;
        target.focus({ preventScroll: true });
        scrollIntoSafeView(target);
        return true;
      }

      function axisGap(aStart, aEnd, bStart, bEnd) {
        if (aEnd < bStart) return bStart - aEnd;
        if (bEnd < aStart) return aStart - bEnd;
        return 0;
      }

      function moveGeometric(current, dir, root) {
        const cr = current.getBoundingClientRect();
        const cx = cr.left + cr.width / 2;
        const cy = cr.top + cr.height / 2;
        const candidates = visibleAll(focusableSelector, root).filter(el => el !== current);
        let best = null;
        let bestScore = Infinity;
        for (const el of candidates) {
          const r = el.getBoundingClientRect();
          const ex = r.left + r.width / 2;
          const ey = r.top + r.height / 2;
          let primary = 0;
          let secondary = 0;
          let tie = 0;
          if (dir === 'ArrowDown') {
            if (r.top < cr.bottom - 4) continue;
            primary = r.top - cr.bottom;
            secondary = axisGap(cr.left, cr.right, r.left, r.right);
            tie = Math.abs(ex - cx) * 0.15;
          } else if (dir === 'ArrowUp') {
            if (r.bottom > cr.top + 4) continue;
            primary = cr.top - r.bottom;
            secondary = axisGap(cr.left, cr.right, r.left, r.right);
            tie = Math.abs(ex - cx) * 0.15;
          } else if (dir === 'ArrowRight') {
            if (r.left < cr.right - 4) continue;
            primary = r.left - cr.right;
            secondary = axisGap(cr.top, cr.bottom, r.top, r.bottom);
            tie = Math.abs(ey - cy) * 0.15;
          } else if (dir === 'ArrowLeft') {
            if (r.right > cr.left + 4) continue;
            primary = cr.left - r.right;
            secondary = axisGap(cr.top, cr.bottom, r.top, r.bottom);
            tie = Math.abs(ey - cy) * 0.15;
          }
          const score = Math.max(0, primary) + secondary * 2.5 + tie;
          if (score < bestScore) { best = el; bestScore = score; }
        }
        return best;
      }

      // Keep text inputs readOnly while browsing with D-pad so Android TV does not auto-open the soft keyboard.
      function prepareInput(el) {
        if (el.dataset.tvInput === '1') return;
        el.dataset.tvInput = '1';
        el.readOnly = true;
        el.addEventListener('blur', () => { el.readOnly = true; });
      }

      function prepareCard(card) {
        card.tabIndex = 0;
        const save = card.querySelector('.save-btn');
        if (save) save.tabIndex = -1;
        const poster = card.querySelector('.poster-box img');
        if (poster) poster.decoding = 'async';
      }

      function prepareTree(root) {
        if (!root || root.nodeType !== Node.ELEMENT_NODE) return;
        if (root.matches(cardSelector)) prepareCard(root);
        else root.querySelectorAll(cardSelector).forEach(prepareCard);
        if (root.matches(inputSelector)) prepareInput(root);
        else root.querySelectorAll(inputSelector).forEach(prepareInput);
        if (root.matches('.save-btn')) root.tabIndex = -1;
        else root.querySelectorAll('.save-btn').forEach(b => { b.tabIndex = -1; });
      }

      prepareTree(document.body);
      new MutationObserver(records => {
        for (const record of records) {
          for (const node of record.addedNodes) prepareTree(node);
        }
      }).observe(document.body, { childList: true, subtree: true });

      // Remember and restore focus in Para você across loadRecommendations() re-renders.
      let lastRecState = null;
      function snapshotRecFocus(card) {
        const shelf = card?.closest('.shelf');
        if (!shelf || !recShelves.contains(shelf)) return;
        const shelves = Array.from(recShelves.querySelectorAll('.shelf'));
        const row = shelf.querySelector('.shelf-row');
        const cards = row ? Array.from(row.querySelectorAll(cardSelector)) : [];
        let itemId = null;
        try { itemId = JSON.parse(card.dataset.item || '{}').id || null; } catch {}
        lastRecState = {
          id: itemId,
          shelfTitle: shelf.querySelector('h2')?.textContent || '',
          shelfIndex: shelves.indexOf(shelf),
          cardIndex: cards.indexOf(card),
          scrolls: new Map(shelves.map(s => [s.querySelector('h2')?.textContent || '', s.querySelector('.shelf-row')?.scrollLeft || 0])),
        };
      }
      recShelves.addEventListener('focusin', e => {
        const card = e.target.closest?.(cardSelector);
        if (card) snapshotRecFocus(card);
      });

      function restoreRecFocus() {
        if (!document.getElementById('tab-recommendations').classList.contains('active')) return;
        if (player.classList.contains('active')) return;
        const shelves = Array.from(recShelves.querySelectorAll('.shelf'));
        if (!shelves.length) {
          moveFocus(document.querySelector('nav.tabs button[data-tab="recommendations"]'));
          return;
        }
        if (lastRecState?.scrolls) {
          for (const s of shelves) {
            const title = s.querySelector('h2')?.textContent || '';
            const row = s.querySelector('.shelf-row');
            if (row && lastRecState.scrolls.has(title)) row.scrollLeft = lastRecState.scrolls.get(title);
          }
        }
        let target = null;
        if (lastRecState?.id) {
          const preferredShelf = shelves.find(s => (s.querySelector('h2')?.textContent || '') === lastRecState.shelfTitle);
          const findById = root => Array.from(root.querySelectorAll(cardSelector)).find(c => {
            try { return JSON.parse(c.dataset.item || '{}').id === lastRecState.id; } catch { return false; }
          });
          target = (preferredShelf && findById(preferredShelf)) || findById(recShelves);
        }
        if (!target && lastRecState) {
          const shelf = shelves[Math.min(Math.max(lastRecState.shelfIndex, 0), shelves.length - 1)];
          const cards = shelf ? Array.from(shelf.querySelectorAll(cardSelector)) : [];
          target = cards[Math.min(Math.max(lastRecState.cardIndex, 0), cards.length - 1)] || cards[0];
        }
        moveFocus(target || recShelves.querySelector(cardSelector) || document.querySelector('nav.tabs button[data-tab="recommendations"]'));
      }

      new MutationObserver(() => {
        if (player.classList.contains('active')) return;
        if (!document.getElementById('tab-recommendations').classList.contains('active')) return;
        if (!document.activeElement || document.activeElement === document.body) {
          restoreRecFocus();
        }
      }).observe(recShelves, { childList: true });

      // Preserve focus when filter pills, theme options, or addon switches re-render their containers.
      function watchPressedRestore(id) {
        const el = document.getElementById(id);
        if (!el) return;
        let hadFocus = false;
        el.addEventListener('focusin', () => { hadFocus = true; });
        el.addEventListener('focusout', e => { if (!el.contains(e.relatedTarget)) hadFocus = false; });
        new MutationObserver(() => {
          if (hadFocus && (!document.activeElement || document.activeElement === document.body)) {
            moveFocus(el.querySelector('button[aria-pressed="true"]') || el.querySelector('button'));
          }
        }).observe(el, { childList: true });
      }
      ['myListFilters', 'addonFilters', 'streamFilters', 'themeOptions'].forEach(watchPressedRestore);

      let lastAddonSwitchId = null;
      const addonsListEl = document.getElementById('addonsList');
      addonsListEl?.addEventListener('focusin', e => {
        if (e.target.matches?.('input.switch[data-id]')) lastAddonSwitchId = e.target.dataset.id;
      });
      new MutationObserver(() => {
        if (!document.getElementById('tab-addons').classList.contains('active')) return;
        if (lastAddonSwitchId && (!document.activeElement || document.activeElement === document.body)) {
          const sw = addonsListEl.querySelector('input.switch[data-id="' + CSS.escape(lastAddonSwitchId) + '"]');
          if (sw) moveFocus(sw);
        }
      }).observe(addonsListEl, { childList: true });

      let lastMyListSwitchId = null;
      const myListEl = document.getElementById('myList');
      myListEl?.addEventListener('focusin', e => {
        if (e.target.matches?.('input.switch[data-id]')) lastMyListSwitchId = e.target.dataset.id;
      });
      new MutationObserver(() => {
        if (!document.getElementById('tab-downloads').classList.contains('active')) return;
        if (lastMyListSwitchId && (!document.activeElement || document.activeElement === document.body)) {
          const sw = myListEl.querySelector('input.switch[data-id="' + CSS.escape(lastMyListSwitchId) + '"]');
          if (sw) moveFocus(sw);
        }
      }).observe(myListEl, { childList: true });

      // PlayerScreen open/close focus management.
      let previous = null;
      let active = false;
      new MutationObserver(() => {
        const open = player.classList.contains('active');
        if (active === open) return;
        active = open;
        if (open) {
          previous = document.activeElement;
          if (previous?.closest?.('#recommendationShelves')) snapshotRecFocus(previous.closest(cardSelector));
        }
        document.querySelectorAll('body > header, body > main').forEach(el => { el.inert = open; });
        if (open) {
          lobby.scrollTop = 0;
          back?.focus({ preventScroll: true });
        } else if (previous?.isConnected && isVisible(previous)) {
          moveFocus(previous);
        } else if (document.getElementById('tab-recommendations').classList.contains('active')) {
          restoreRecFocus();
        } else {
          moveFocus(document.querySelector('nav.tabs button.active'));
        }
      }).observe(player, { attributes: true, attributeFilter: ['class'] });

      const firstEpisode = () => episodes.querySelector('.episode-card');

      window.restoreWatchFocus = () => {
        if (watchButton?.isConnected && isVisible(watchButton)) moveFocus(watchButton);
        else moveFocus(streams.querySelector(actionsSelector) || streamsBack || back);
      };
      window.returnToEpisodes = () => {
        const selected = episodes.querySelector('.episode-card.active');
        closeEpisode();
        moveFocus(selected || firstEpisode() || season || back);
      };
      streamsBack.onclick = window.returnToEpisodes;

      // Move focus to first stream once streams arrive (for movies or opened episodes).
      new MutationObserver(() => {
        if (!active || isPlayerOpen()) return;
        if (lobby.classList.contains('has-episodes') && !lobby.classList.contains('episode-open')) return;
        if (streams.contains(document.activeElement)) return;
        if (!document.activeElement?.matches?.('.episode-card, .back-btn, #resumeBtn, body')) return;
        const firstAction = streams.querySelector(actionsSelector);
        if (firstAction) moveFocus(firstAction);
      }).observe(streams, { childList: true });

      // Keep D-pad focus when "Baixar" disables itself immediately after click.
      streams.addEventListener('click', event => {
        const btn = event.target.closest?.('.stream-actions button:not(.primary)');
        if (!btn) return;
        const card = btn.closest('.stream-card');
        setTimeout(() => {
          if (!btn.disabled) return;
          const cur = document.activeElement;
          if (!cur || cur === document.body || cur === btn) {
            moveFocus(card?.querySelector('.stream-actions .primary'));
          }
        }, 0);
      });

      document.getElementById('resumeBtn')?.addEventListener('click', () => {
        if (!document.getElementById('resumeBtn').dataset.epId) {
          const firstAction = streams.querySelector(actionsSelector);
          if (firstAction) moveFocus(firstAction);
        }
      });

      // Move focus to resume button or first episode once episodes render for a newly opened series.
      new MutationObserver(() => {
        if (!active || isPlayerOpen() || lobby.classList.contains('episode-open')) return;
        if (document.activeElement === back || document.activeElement === document.body) {
          const resume = document.getElementById('resumeBtn');
          moveFocus((isVisible(resume) && resume) || firstEpisode() || back);
        }
      }).observe(episodes, { childList: true });

      function detailToolbarControls() {
        return visibleAll('.detail-hero .toolbar > *', lobby);
      }

      function episodesToolbarControls() {
        return visibleAll('.episodes-toolbar > *', lobby);
      }

      function playableStreamCards() {
        return Array.from(streams.querySelectorAll('.stream-card:not([hidden])')).filter(c => isVisible(c.querySelector('.stream-actions .primary')));
      }

      function handlePlayerNav(event, current) {
        const key = event.key;
        const down = key === 'ArrowDown';
        const up = key === 'ArrowUp';
        const right = key === 'ArrowRight';
        const left = key === 'ArrowLeft';
        const episodeOpen = lobby.classList.contains('episode-open');
        const hasEpisodes = lobby.classList.contains('has-episodes');
        let next = null;

        if (current === back) {
          if (down) {
            next = detailToolbarControls()[0]
              || (hasEpisodes ? (episodesToolbarControls()[0] || firstEpisode()) : (visibleAll('#streamFilters button')[0] || streams.querySelector(actionsSelector)));
          } else if (right && episodeOpen) {
            next = streams.querySelector(actionsSelector) || streamsBack;
          } else {
            return false;
          }
        } else if (current === streamsBack) {
          if (down) next = visibleAll('#streamFilters button')[0] || streams.querySelector(actionsSelector);
          else if (left) { event.preventDefault(); window.returnToEpisodes(); return true; }
          else return true;
        } else if (current.closest('.detail-hero .toolbar')) {
          const controls = detailToolbarControls();
          const idx = controls.indexOf(current);
          if (left || right) next = controls[idx + (right ? 1 : -1)];
          else if (up) { lobby.scrollTop = 0; next = back; }
          else if (down) {
            next = hasEpisodes
              ? (nearestByX(episodesToolbarControls(), current) || firstEpisode())
              : (visibleAll('#streamFilters button[aria-pressed="true"]')[0] || visibleAll('#streamFilters button')[0] || streams.querySelector(actionsSelector));
          }
        } else if (current.closest('.episodes-toolbar')) {
          const controls = episodesToolbarControls();
          const idx = controls.indexOf(current);
          if (left || right) next = controls[idx + (right ? 1 : -1)];
          else if (up) next = nearestByX(detailToolbarControls(), current) || back;
          else if (down) next = firstEpisode();
        } else if (current.matches('.episode-card')) {
          const cards = Array.from(episodes.querySelectorAll('.episode-card'));
          const index = cards.indexOf(current);
          const cols = Math.max(1, getGridColumns(episodes));
          if (up) {
            next = index < cols ? (nearestByX(episodesToolbarControls(), current) || season) : cards[index - cols];
          } else if (down) {
            const target = index + cols;
            if (target < cards.length) next = cards[target];
            else if (Math.floor(index / cols) < Math.floor((cards.length - 1) / cols)) next = cards[cards.length - 1];
          } else if (right) {
            if (episodeOpen && ((index + 1) % cols === 0 || index === cards.length - 1)) {
              next = streams.querySelector(actionsSelector) || streamsBack;
            } else {
              next = cards[index + 1];
            }
          } else if (left) {
            next = cards[index - 1];
          }
        } else if (current.closest('#streamFilters')) {
          const pills = visibleAll('#streamFilters button');
          const idx = pills.indexOf(current);
          if (left) {
            if (idx > 0) next = pills[idx - 1];
            else if (episodeOpen) { event.preventDefault(); window.returnToEpisodes(); return true; }
          } else if (right) {
            next = pills[idx + 1];
          } else if (up) {
            next = episodeOpen ? streamsBack : (nearestByX(detailToolbarControls(), current) || back);
          } else if (down) {
            next = streams.querySelector(actionsSelector);
          }
        } else if (current.closest('.stream-actions')) {
          const card = current.closest('.stream-card');
          const cards = playableStreamCards();
          const cardIdx = cards.indexOf(card);
          const cols = episodeOpen ? 1 : Math.max(1, getGridColumns(streams));
          const btns = visibleAll('button', current.closest('.stream-actions'));
          const btnIdx = btns.indexOf(current);
          if (up || down) {
            const targetIdx = cardIdx + (down ? cols : -cols);
            if (targetIdx >= 0 && targetIdx < cards.length) {
              const targetBtns = visibleAll('button', cards[targetIdx].querySelector('.stream-actions'));
              next = targetBtns[Math.min(btnIdx, targetBtns.length - 1)] || targetBtns[0];
            } else if (down && Math.floor(cardIdx / cols) < Math.floor((cards.length - 1) / cols)) {
              next = cards[cards.length - 1].querySelector('.stream-actions .primary');
            } else if (up && cardIdx < cols) {
              next = visibleAll('#streamFilters button[aria-pressed="true"]')[0]
                || visibleAll('#streamFilters button')[0]
                || (episodeOpen ? streamsBack : (nearestByX(detailToolbarControls(), current) || back));
            }
          } else if (left) {
            if (btnIdx > 0) next = btns[btnIdx - 1];
            else if (episodeOpen) { event.preventDefault(); window.returnToEpisodes(); return true; }
            else if (cols > 1 && cardIdx % cols > 0) {
              const prevBtns = visibleAll('button', cards[cardIdx - 1].querySelector('.stream-actions'));
              next = prevBtns[prevBtns.length - 1];
            }
          } else if (right) {
            if (btnIdx + 1 < btns.length) next = btns[btnIdx + 1];
            else if (cols > 1 && (cardIdx + 1) % cols !== 0 && cards[cardIdx + 1]) {
              next = cards[cardIdx + 1].querySelector('.stream-actions .primary');
            }
          }
        } else {
          next = moveGeometric(current, key, player);
        }

        event.preventDefault();
        if (next) moveFocus(next);
        return true;
      }

      function headerControls() {
        return visibleAll('nav.tabs button, #themeBtn', header);
      }

      function activeTabPanel() {
        return document.querySelector('.tab-panel.active');
      }

      function toolbarRows(tab) {
        const items = visibleAll('.toolbar > *', tab);
        const rows = [];
        for (const el of items) {
          const top = el.getBoundingClientRect().top;
          const row = rows.find(r => Math.abs(r.top - top) < 12);
          if (row) row.items.push(el);
          else rows.push({ top, items: [el] });
        }
        return rows.map(r => r.items);
      }

      function topControlsOfTab(tab) {
        if (!tab) return [];
        if (tab.id === 'tab-movies') {
          const rows = toolbarRows(tab);
          return rows.length ? rows[0] : visibleAll(cardSelector, document.getElementById('moviesGrid'));
        }
        if (tab.id === 'tab-recommendations') {
          const heroButtons = visibleAll('.home-hero-actions button', tab);
          if (heroButtons.length) return heroButtons;
          const firstRow = visibleAll(cardSelector, recShelves.querySelector('.shelf-row') || recShelves);
          if (firstRow.length) return firstRow;
          return visibleAll('.home-foot button, .home-foot input', tab);
        }
        if (tab.id === 'tab-addons') {
          return visibleAll('#addonUrl, #installBtn', tab);
        }
        if (tab.id === 'tab-downloads') {
          const filters = visibleAll('#myListFilters button', tab);
          if (filters.length) return filters;
          const cards = visibleAll(cardSelector, myListEl);
          if (cards.length) return cards;
          return visibleAll('#runMonitorBtn, #downloadsList button', tab);
        }
        return [];
      }

      function handleMainNav(event, current) {
        const key = event.key;
        const down = key === 'ArrowDown';
        const up = key === 'ArrowUp';
        const right = key === 'ArrowRight';
        const left = key === 'ArrowLeft';
        const tab = activeTabPanel();
        let next = null;

        // 1. Theme panel when open
        const themePanel = document.getElementById('themePanel');
        if (!themePanel.hidden && themePanel.contains(current)) {
          next = moveGeometric(current, key, themePanel);
          if (!next && up) next = document.getElementById('themeBtn');
          event.preventDefault();
          if (next) moveFocus(next);
          return true;
        }

        // 2. Top header bar
        if (header.contains(current)) {
          const controls = headerControls();
          const idx = controls.indexOf(current);
          if (left || right) {
            next = controls[idx + (right ? 1 : -1)];
          } else if (down) {
            if (current.id === 'themeBtn' && !themePanel.hidden) {
              next = visibleAll(focusableSelector, themePanel)[0];
            } else {
              const noticeBtns = visibleAll('#updateNotice a, #updateNotice button');
              next = noticeBtns.length ? nearestByX(noticeBtns, current) : nearestByX(topControlsOfTab(tab), current);
            }
          }
          event.preventDefault();
          if (next) moveFocus(next);
          return true;
        }

        // 3. Tab: Filmes & Busca
        if (tab?.id === 'tab-movies') {
          const grid = document.getElementById('moviesGrid');
          const rows = toolbarRows(tab);
          const rowIdx = rows.findIndex(r => r.includes(current));
          if (rowIdx >= 0) {
            const row = rows[rowIdx];
            const idx = row.indexOf(current);
            if (left || right) next = row[idx + (right ? 1 : -1)];
            else if (up) next = rowIdx > 0 ? nearestByX(rows[rowIdx - 1], current) : nearestByX(headerControls(), current);
            else if (down) {
              if (rowIdx + 1 < rows.length) {
                next = nearestByX(rows[rowIdx + 1], current);
              } else {
                const cols = Math.max(1, getGridColumns(grid));
                const firstRow = visibleAll(cardSelector, grid).slice(0, cols);
                next = nearestByX(firstRow, current);
              }
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
          if (current.matches(cardSelector) && grid.contains(current)) {
            const cards = Array.from(grid.querySelectorAll(cardSelector));
            const index = cards.indexOf(current);
            const cols = Math.max(1, getGridColumns(grid));
            if (left || right) {
              next = cards[index + (right ? 1 : -1)];
            } else if (up) {
              next = index < cols ? nearestByX(rows[rows.length - 1] || [], current) : cards[index - cols];
            } else if (down) {
              const target = index + cols;
              if (target < cards.length) next = cards[target];
              else if (Math.floor(index / cols) < Math.floor((cards.length - 1) / cols)) next = cards[cards.length - 1];
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
        }

        // 4. Tab: Início (destaque, prateleiras e rodapé, de cima para baixo)
        if (tab?.id === 'tab-recommendations') {
          const homeTab = document.querySelector('nav.tabs button[data-tab="recommendations"]');
          const heroButtons = visibleAll('.home-hero-actions button', tab);
          const foot = visibleAll('.home-foot button, .home-foot input', tab);
          const shelves = Array.from(recShelves.querySelectorAll('.shelf')).filter(s => s.querySelector(cardSelector));
          const shelfCards = shelf => Array.from(shelf.querySelectorAll(cardSelector));
          const firstShelfCard = from => shelves.length ? nearestByX(shelfCards(shelves[0]), from) : null;

          if (heroButtons.includes(current)) {
            const idx = heroButtons.indexOf(current);
            if (left || right) next = heroButtons[idx + (right ? 1 : -1)];
            else if (up) next = homeTab || nearestByX(headerControls(), current);
            else if (down) next = firstShelfCard(current) || foot[0];
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
          if (foot.includes(current)) {
            next = moveGeometric(current, key, tab.querySelector('.home-foot'));
            if (!next && up) {
              const lastShelf = shelves[shelves.length - 1];
              next = lastShelf ? nearestByX(shelfCards(lastShelf), current) : heroButtons[0] || homeTab;
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
          if (current.matches(cardSelector) && recShelves.contains(current)) {
            const shelf = current.closest('.shelf');
            const shelfIdx = shelves.indexOf(shelf);
            const rowCards = shelfCards(shelf);
            const cardIdx = rowCards.indexOf(current);
            if (left || right) {
              next = rowCards[cardIdx + (right ? 1 : -1)];
            } else if (down) {
              const nextShelf = shelves[shelfIdx + 1];
              next = nextShelf ? nearestByX(shelfCards(nextShelf), current) : nearestByX(foot, current);
            } else if (up) {
              const prevShelf = shelves[shelfIdx - 1];
              if (prevShelf) next = nearestByX(shelfCards(prevShelf), current);
              else next = nearestByX(heroButtons, current) || homeTab;
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
        }

        // 5. Tab: Minha lista
        if (tab?.id === 'tab-downloads') {
          const filters = visibleAll('#myListFilters button', tab);
          const cards = Array.from(myListEl.querySelectorAll(cardSelector));
          const cols = Math.max(1, getGridColumns(myListEl));
          const runBtn = document.getElementById('runMonitorBtn');
          const dlBtns = visibleAll('#downloadsList button', tab);

          if (filters.includes(current)) {
            const idx = filters.indexOf(current);
            if (left || right) next = filters[idx + (right ? 1 : -1)];
            else if (up) next = document.querySelector('nav.tabs button[data-tab="downloads"]') || nearestByX(headerControls(), current);
            else if (down) next = cards[0] || (isVisible(runBtn) ? runBtn : dlBtns[0]);
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
          if (current.matches(cardSelector) && myListEl.contains(current)) {
            const idx = cards.indexOf(current);
            if (left || right) next = cards[idx + (right ? 1 : -1)];
            else if (up) {
              if (idx < cols) next = visibleAll('#myListFilters button[aria-pressed="true"]')[0] || filters[0] || document.querySelector('nav.tabs button[data-tab="downloads"]');
              else next = cards[idx - cols].querySelector('input.switch') || cards[idx - cols];
            } else if (down) {
              next = current.querySelector('input.switch') || cards[idx + cols] || (isVisible(runBtn) ? runBtn : dlBtns[0]);
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
          if (current.matches('input.switch') && myListEl.contains(current)) {
            const card = current.closest(cardSelector);
            const idx = cards.indexOf(card);
            if (left || right) {
              const sibling = cards[idx + (right ? 1 : -1)];
              next = sibling?.querySelector('input.switch') || sibling;
            } else if (up) {
              next = card;
            } else if (down) {
              const target = idx + cols;
              if (target < cards.length) next = cards[target];
              else if (Math.floor(idx / cols) < Math.floor((cards.length - 1) / cols)) next = cards[cards.length - 1];
              else next = isVisible(runBtn) ? runBtn : dlBtns[0];
            }
            event.preventDefault();
            if (next) moveFocus(next);
            return true;
          }
        }

        // 6. Generic geometric fallback (Addons tab, Downloads section, Update notice, etc.)
        next = moveGeometric(current, key, tab || main);
        if (!next && up) {
          next = nearestByX(headerControls(), current) || document.querySelector('nav.tabs button.active');
        }
        event.preventDefault();
        if (next) moveFocus(next);
        return true;
      }

      document.addEventListener('keydown', event => {
        const current = event.target;
        if (!current || current === document || current === document.body) {
          if (event.key.startsWith('Arrow')) {
            event.preventDefault();
            if (active && !isPlayerOpen()) moveFocus(streams.querySelector(actionsSelector) || firstEpisode() || back);
            else moveFocus(document.querySelector('nav.tabs button.active'));
          }
          return;
        }

        // Text inputs: OK opens the soft keyboard; Enter submits and returns to browsing; Up/Down always leave.
        if (current.dataset?.tvInput === '1') {
          if (current.readOnly) {
            if (event.key === 'Enter') {
              event.preventDefault();
              event.stopPropagation();
              if (!event.repeat) {
                current.readOnly = false;
                current.blur();
                current.focus({ preventScroll: true });
              }
              return;
            }
          } else {
            if (event.key === 'Enter') {
              setTimeout(() => { current.readOnly = true; }, 0);
              return;
            }
            if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
              current.readOnly = true;
            } else {
              return;
            }
          }
        }

        if (event.key === 'Enter' && current.matches(cardSelector)) {
          event.preventDefault();
          if (!event.repeat) current.click();
          return;
        }

        if (event.key === 'Enter' && current.matches('input[type=checkbox]')) {
          event.preventDefault();
          if (!event.repeat) current.click();
          return;
        }

        if (current.matches('input[type=range]') && (event.key === 'ArrowLeft' || event.key === 'ArrowRight')) {
          return;
        }

        if (!event.key.startsWith('Arrow')) return;
        if (active) {
          if (isPlayerOpen()) return;
          handlePlayerNav(event, current);
          return;
        }
        handleMainNav(event, current);
      }, true);

      // Start on the active tab button without scrolling.
      document.querySelector('nav.tabs button.active')?.focus({ preventScroll: true });
    })();
"""
