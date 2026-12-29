package app.vector

object Native {
    init {
        System.loadLibrary("vector_jni")
    }

    external fun open(path: String): Long
    external fun openError(): String
    external fun close(handle: Long)
    external fun snapshot(handle: Long): String
    external fun command(handle: Long, command: String): String
}
