package app.vector

import org.json.JSONObject
import java.io.File

class CoreStore(path: String) : AutoCloseable {
    private var handle: Long = 0L

    init {
        File(path).parentFile?.mkdirs()
        handle = Native.open(path)
        if (handle == 0L) {
            val detail = Native.openError().ifBlank { "Could not open the Vector database." }
            throw StoreException(detail)
        }
    }

    @Synchronized
    fun snapshot(): Snapshot {
        checkOpen()
        return parseSnapshot(Native.snapshot(handle))
    }

    @Synchronized
    fun command(body: JSONObject): Snapshot {
        checkOpen()
        return parseSnapshot(Native.command(handle, body.toString()))
    }

    @Synchronized
    override fun close() {
        val current = handle
        if (current == 0L) return
        handle = 0L
        Native.close(current)
    }

    private fun checkOpen() {
        if (handle == 0L) {
            throw StoreException("The Vector database is closed.")
        }
    }
}
