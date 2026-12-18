package app.stream4fun.tv

import android.content.Context
import java.io.File
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

internal object LocalEngine {
    private val mutex = Mutex()
    private val password = UUID.randomUUID().toString() + UUID.randomUUID().toString()
    private var server: Server? = null

    suspend fun connect(context: Context): Server = mutex.withLock {
        val connection = server ?: withContext(Dispatchers.IO) {
            try {
                val directory = File(context.filesDir, "stream4fun")
                if (!directory.isDirectory && !directory.mkdirs()) {
                    throw IOException("Não foi possível criar o armazenamento do Stream4Fun.")
                }
                System.loadLibrary("stream4fun_android")
                val port = startNative(directory.absolutePath, password)
                val endpoint = checkNotNull(Server.parseAddress("http://127.0.0.1:$port"))
                Server(endpoint).also { server = it }
            } catch (cause: UnsatisfiedLinkError) {
                throw IOException("O motor local não está disponível para este modelo de TV.", cause)
            } catch (cause: IllegalStateException) {
                throw IOException("Não foi possível iniciar o Stream4Fun na TV.", cause)
            }
        }
        connection.signIn(password)
        connection
    }

    private external fun startNative(directory: String, password: String): Int
}
