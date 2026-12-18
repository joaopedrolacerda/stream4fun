package app.stream4fun.tv

import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type

/**
 * A screen that opens on OK (pressing "Assistir" in a source) receives the release of that same
 * press. Buttons click on release, so without this the button focused on the new screen fired at
 * once and closed the video. Only a release whose press happened here counts.
 */
internal class ConfirmKeyGuard {
    private var pressedHere = false

    /** True when the event must be swallowed. */
    fun shouldIgnore(isConfirm: Boolean, isDown: Boolean): Boolean {
        if (!isConfirm) return false
        if (isDown) {
            pressedHere = true
            return false
        }
        val stray = !pressedHere
        pressedHere = false
        return stray
    }
}

private val CONFIRM_KEYS = setOf(Key.DirectionCenter, Key.Enter, Key.NumPadEnter)

/** Ignores the release of an OK pressed before this element had focus. */
internal fun Modifier.ignoreStrayConfirm(): Modifier = composed {
    val guard = remember { ConfirmKeyGuard() }
    onPreviewKeyEvent { event ->
        val type = event.type
        if (type != KeyEventType.KeyDown && type != KeyEventType.KeyUp) return@onPreviewKeyEvent false
        guard.shouldIgnore(event.key in CONFIRM_KEYS, type == KeyEventType.KeyDown)
    }
}
