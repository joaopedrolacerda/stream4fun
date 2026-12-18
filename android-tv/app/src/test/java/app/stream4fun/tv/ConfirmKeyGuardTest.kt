package app.stream4fun.tv

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConfirmKeyGuardTest {
    @Test
    fun ignoresReleaseOfThePressThatOpenedTheScreen() {
        val guard = ConfirmKeyGuard()
        assertTrue(guard.shouldIgnore(isConfirm = true, isDown = false))
    }

    @Test
    fun letsAPressMadeOnTheScreenThrough() {
        val guard = ConfirmKeyGuard()
        assertFalse(guard.shouldIgnore(isConfirm = true, isDown = true))
        assertFalse(guard.shouldIgnore(isConfirm = true, isDown = false))
        assertTrue(guard.shouldIgnore(isConfirm = true, isDown = false))
    }

    @Test
    fun neverBlocksOtherKeys() {
        val guard = ConfirmKeyGuard()
        assertFalse(guard.shouldIgnore(isConfirm = false, isDown = false))
        assertFalse(guard.shouldIgnore(isConfirm = false, isDown = true))
    }
}
