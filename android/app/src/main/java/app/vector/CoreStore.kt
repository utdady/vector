package app.vector

import org.json.JSONObject
import java.io.File

class CoreStore(path: String) : AutoCloseable {
    private val handle: Long

    init {
        File(path).parentFile?.mkdirs()
        handle = Native.open(path)
        if (handle == 0L) {
            throw StoreException("Could not open the Vector database.")
        }
    }

    @Synchronized
    fun snapshot(): Snapshot = parseSnapshot(Native.snapshot(handle))

    @Synchronized
    fun command(body: JSONObject): Snapshot = parseSnapshot(Native.command(handle, body.toString()))

    override fun close() {
        Native.close(handle)
    }
}
